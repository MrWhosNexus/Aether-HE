//! Debounced "which profile should be active" decisions (port of `GameSwitcher`).
//! Pure: the caller passes the clock, so tests drive it directly.
//!
//! `step(now, running, fg, mapping, auto, active_profile, names)` is called once per
//! poll with the running KNOWN games, the foreground one, `{game id: profile id}` for
//! mapped games, the auto-switch flag and the profile the app shows. It returns a
//! [`Switch`] when the app should switch, else None.
//!
//! * Wanted game: the foreground one if it is a running mapped game; else the one
//!   already applied while it still runs (alt-tab to a browser does not switch back);
//!   else the most recently started.
//! * A change must hold for `debounce_s` before it commits.
//! * The first game of a session remembers the active profile; when the last mapped
//!   game exits the app reverts to it.
//! * A manual switch during a session (`note_active`) cancels that revert, and the game
//!   is not re-applied until it exits or another game takes over.
//! * Auto-switch off: nothing is emitted (status still tracks the game).

use std::collections::{BTreeSet, HashMap};

use serde_json::{json, Value};

pub const DEBOUNCE_S: f64 = 5.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Switch {
    pub seq: u64,
    pub profile_id: String,
    pub reason: &'static str, // "game" | "revert"
    pub game_id: Option<String>,
    pub game_name: Option<String>,
}

impl Switch {
    /// `{"seq","profileId","reason","gameId","gameName"}`
    pub fn to_value(&self) -> Value {
        json!({"seq": self.seq, "profileId": self.profile_id, "reason": self.reason,
               "gameId": self.game_id, "gameName": self.game_name})
    }
}

pub struct GameSwitcher {
    pub debounce_s: f64,
    pub seq: u64,
    pub last: Option<Switch>,
    pub current: Option<String>,
    pub current_profile: Option<String>,
    pub session: bool,
    pub prev_profile: Option<String>,
    pub overridden: bool,
    cand: Option<(Option<String>, Option<String>)>,
    cand_since: f64,
    first_seen: HashMap<String, f64>,
}

impl Default for GameSwitcher {
    fn default() -> Self {
        GameSwitcher::new(DEBOUNCE_S)
    }
}

impl GameSwitcher {
    pub fn new(debounce_s: f64) -> GameSwitcher {
        GameSwitcher {
            debounce_s,
            seq: 0,
            last: None,
            current: None,
            current_profile: None,
            session: false,
            prev_profile: None,
            overridden: false,
            cand: None,
            cand_since: 0.0,
            first_seen: HashMap::new(),
        }
    }

    /// Forget the session (auto-switch toggled): the next poll re-decides from
    /// scratch, through the debounce, without a revert. `seq` and `last` survive.
    pub fn reset(&mut self) {
        self.current = None;
        self.current_profile = None;
        self.session = false;
        self.prev_profile = None;
        self.overridden = false;
        self.cand = None;
        self.cand_since = 0.0;
        self.first_seen.clear();
    }

    fn pick(&self, running: &BTreeSet<String>, fg: Option<&str>) -> Option<String> {
        if let Some(f) = fg {
            if running.contains(f) {
                return Some(f.to_string());
            }
        }
        if let Some(c) = &self.current {
            if running.contains(c) {
                return Some(c.clone());
            }
        }
        // max(running, key=(first_seen, id))
        let mut best: Option<(&String, f64)> = None;
        for g in running {
            let t = self.first_seen.get(g).copied().unwrap_or(0.0);
            best = match best {
                None => Some((g, t)),
                Some((bg, bt)) => {
                    if t > bt || (t == bt && g > bg) {
                        Some((g, t))
                    } else {
                        Some((bg, bt))
                    }
                }
            };
        }
        best.map(|(g, _)| g.clone())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        now: f64,
        running: &BTreeSet<String>,
        fg: Option<&str>,
        mapping: &HashMap<String, String>,
        auto: bool,
        active_profile: Option<&str>,
        names: &HashMap<String, Option<String>>,
    ) -> Option<Switch> {
        let mapped = |g: &str| mapping.get(g).filter(|p| !p.is_empty());
        let running: BTreeSet<String> = running.iter().filter(|g| mapped(g).is_some()).cloned().collect();
        self.first_seen.retain(|g, _| running.contains(g));
        for g in &running {
            self.first_seen.entry(g.clone()).or_insert(now);
        }
        let want = self.pick(&running, fg);
        let target = (want.clone(), want.as_deref().and_then(|w| mapped(w)).cloned());
        if target == (self.current.clone(), self.current_profile.clone()) {
            self.cand = None;
            return None;
        }
        if self.cand.as_ref() != Some(&target) {
            self.cand = Some(target);
            self.cand_since = now;
            return None;
        }
        if now - self.cand_since < self.debounce_s {
            return None;
        }
        self.cand = None;
        let (game, profile) = target;
        self.current = game.clone();
        self.current_profile = profile.clone();
        if !auto {
            return None;
        }
        if let Some(g) = game {
            if !self.session {
                self.session = true;
                self.prev_profile = active_profile.map(str::to_string);
                self.overridden = false;
            } else if self.overridden {
                self.overridden = false; // a new game takes over
            }
            let name = names.get(&g).cloned().flatten();
            return Some(self.emit(profile.unwrap_or_default(), "game", Some(g), name));
        }
        let was = self.session;
        let prev = self.prev_profile.take();
        let overridden = self.overridden;
        self.session = false;
        self.overridden = false;
        if was && !overridden {
            if let Some(p) = prev.filter(|p| !p.is_empty()) {
                return Some(self.emit(p, "revert", None, None));
            }
        }
        None
    }

    fn emit(&mut self, profile: String, reason: &'static str, game: Option<String>, name: Option<String>) -> Switch {
        self.seq += 1;
        let sw = Switch { seq: self.seq, profile_id: profile, reason, game_id: game, game_name: name };
        self.last = Some(sw.clone());
        sw
    }

    /// The app reports its active profile and the newest switch it has handled. Once it
    /// has handled our last switch, a different active profile means the user switched
    /// by hand: no revert, no re-apply.
    pub fn note_active(&mut self, active_profile: Option<&str>, handled_seq: i64) {
        if let (true, Some(last), Some(active)) = (self.session, &self.last, active_profile) {
            if !active.is_empty() && handled_seq >= self.seq as i64 && active != last.profile_id {
                self.overridden = true;
                self.prev_profile = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(v: &[&str]) -> BTreeSet<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn debounce_switch_and_revert() {
        let mut sw = GameSwitcher::new(5.0);
        let map: HashMap<String, String> = [("1".to_string(), "fps".to_string())].into();
        let names = HashMap::new();
        assert!(sw.step(0.0, &set(&["1"]), Some("1"), &map, true, Some("main"), &names).is_none());
        assert!(sw.step(4.9, &set(&["1"]), Some("1"), &map, true, Some("main"), &names).is_none());
        let s = sw.step(5.0, &set(&["1"]), Some("1"), &map, true, Some("main"), &names).unwrap();
        assert_eq!((s.seq, s.profile_id.as_str(), s.reason), (1, "fps", "game"));
        assert!(sw.step(6.0, &set(&[]), None, &map, true, Some("fps"), &names).is_none());
        let r = sw.step(11.0, &set(&[]), None, &map, true, Some("fps"), &names).unwrap();
        assert_eq!((r.profile_id.as_str(), r.reason), ("main", "revert"));
    }
}
