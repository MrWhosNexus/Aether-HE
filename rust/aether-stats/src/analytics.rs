//! Typing analytics + actuation auto-tune (port of analytics.py, roadmap Phase 4).
//!
//! Pure functions over telemetry aggregates: nothing here touches the disk, the HID
//! device or a clock (the two bridge calls at the bottom load buckets from a
//! [`Telemetry`] and pass them in).
//!
//! PRIVACY: inputs and outputs are per-key counters only; no key sequences, text or
//! per-keystroke timestamps exist anywhere here.
//!
//! Auto-tune makes SUGGESTIONS ONLY. Applying one is a separate, explicit user click
//! that goes through the normal Actuation Apply path in the UI.
//!
//! Rules:
//!   * Only presses recorded at the key's CURRENT read-back actuation count (bucket
//!     `(idx, act)`), over the last [`TUNE_WINDOW_DAYS`] days.
//!   * At least [`MIN_PRESSES`] registered presses (per key, or summed per group).
//!   * shallow / (presses + shallow) > 5 % -> shallower: the 10th-percentile peak minus
//!     0.10 mm, and at least one 0.05 mm step below the current point, rounded DOWN to
//!     0.05 mm, never below 0.30 mm.
//!   * barely / presses > 15 % on letter keys (not WASD) -> deeper by 0.10 mm, or
//!     0.20 mm when above 25 %, never above 3.40 mm (nor below 0.30 mm).
//!   * Both at once -> no suggestion (a "mixed" note).

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Map, Value};

use crate::pyfmt::{py_round, py_round_int};
use crate::telemetry::{
    clamp_stats_days, clean_game, merge_by_idx, peak_percentile, stats_unavailable, Agg, Buckets, Telemetry,
};

pub const DAILY_DAYS: usize = 14;
pub const TUNE_WINDOW_DAYS: i64 = 14;
pub const MIN_PRESSES: i64 = 200;
pub const SHALLOW_RATE: f64 = 0.05;
pub const BARELY_RATE: f64 = 0.15;
pub const BARELY_STRONG_RATE: f64 = 0.25;
pub const P_QUANTILE: f64 = 0.10;
pub const MARGIN_RAW: i64 = 10; // "p10 minus 0.1 mm"
pub const STEP_RAW: i64 = 5; // shallower suggestions sit on a 0.05 mm grid
pub const FLOOR_RAW: i64 = 30; // never suggest anything below 0.30 mm
pub const MIN_RAW: i64 = 8;
pub const MAX_RAW: i64 = 340;
pub const DEEPER_RAW: i64 = 10;
pub const DEEPER_STRONG_RAW: i64 = 20;

const LETTERS: &str = "QWERTYUIOPASDFGHJKLZXCVBNM";
const WASD: [&str; 4] = ["W", "A", "S", "D"];
const MODS: [&str; 9] = ["LShift", "RShift", "LCtrl", "RCtrl", "LAlt", "RAlt", "LWin", "Menu", "Fn"];

pub struct Group {
    pub id: &'static str,
    pub label: &'static str,
    pub codes: Vec<String>,
    pub deeper_ok: bool,
}

/// (group id, label, design codes, deeper rule allowed). The groups are disjoint. The
/// WIN60 has no arrow keys: its arrows are Fn+W/A/S/D on the same physical keys, which
/// is all the travel stream can see, so "arrows" is the WASD group.
pub fn groups() -> Vec<Group> {
    let s = |v: &[&str]| v.iter().map(|c| c.to_string()).collect::<Vec<_>>();
    let letters: Vec<String> =
        LETTERS.chars().map(|c| c.to_string()).filter(|c| !WASD.contains(&c.as_str())).collect();
    vec![
        Group { id: "wasd", label: "WASD / Fn arrows", codes: s(&WASD), deeper_ok: false },
        Group { id: "letters", label: "Letters", codes: letters, deeper_ok: true },
        Group { id: "mods", label: "Modifiers", codes: s(&MODS), deeper_ok: false },
        Group { id: "space", label: "Space", codes: s(&["Space"]), deeper_ok: false },
    ]
}

/// Letters the deeper rule applies to: the "letters" group (not WASD).
fn deeper_code(code: &str) -> bool {
    code.len() == 1 && LETTERS.contains(code) && !WASD.contains(&code)
}

pub fn key_label(code: &str) -> String {
    match code {
        "Escape" => "Esc",
        "Minus" => "-",
        "Equal" => "=",
        "Lbr" => "[",
        "Rbr" => "]",
        "Bsl" => "\\",
        "Caps" => "Caps Lock",
        "Semi" => ";",
        "Quot" => "'",
        "Comma" => ",",
        "Dot" => ".",
        "Slash" => "/",
        "LShift" => "Left Shift",
        "RShift" => "Right Shift",
        "LCtrl" => "Left Ctrl",
        "RCtrl" => "Right Ctrl",
        "LAlt" => "Left Alt",
        "RAlt" => "Right Alt",
        "LWin" => "Win",
        other => other,
    }
    .to_string()
}

/// `[{bucket: agg}, ...]` -> `{idx: agg}`, every bucket of a key merged.
pub fn merge_days<'a>(days: impl IntoIterator<Item = &'a Buckets>) -> BTreeMap<u32, Agg> {
    merge_by_idx(days)
}

/// `[{bucket: agg}, ...]` -> `{idx: agg}` of ONLY the buckets recorded at the key's
/// current actuation (`act_by_idx`: idx -> 0.01 mm).
pub fn rated_at<'a>(
    days: impl IntoIterator<Item = &'a Buckets>,
    act_by_idx: &HashMap<u32, u32>,
) -> BTreeMap<u32, Agg> {
    let mut out: BTreeMap<u32, Agg> = BTreeMap::new();
    for day in days {
        for (b, a) in day {
            if let Some(act) = b.act {
                if act_by_idx.get(&b.idx) == Some(&act) {
                    out.entry(b.idx).or_default().merge(a);
                }
            }
        }
    }
    out
}

fn pct(n: u64, d: u64) -> Value {
    if d > 0 {
        json!(py_round(100.0 * n as f64 / d as f64, 1))
    } else {
        Value::Null
    }
}

/// Mean peak depth from the 0.1 mm histogram (bin midpoints).
pub fn avg_peak_mm(hist: &[u64]) -> Option<f64> {
    let n: u64 = hist.iter().sum();
    if n == 0 {
        return None;
    }
    let mut s = 0.0f64;
    for (i, &c) in hist.iter().enumerate() {
        s += (i as f64 + 0.5) * c as f64;
    }
    Some(py_round(s * 0.1 / n as f64, 2))
}

/// One aggregate -> the numbers the Analytics views show.
pub fn key_summary(agg: &Agg) -> Map<String, Value> {
    let (presses, shallow) = (agg.presses, agg.shallow);
    let rated = presses.saturating_sub(agg.unrated);
    let attempts = presses + shallow;
    let mut m = Map::new();
    m.insert("presses".into(), json!(presses));
    m.insert("shallow".into(), json!(shallow));
    m.insert("barely".into(), json!(agg.barely));
    m.insert("bottom".into(), json!(agg.bottom));
    m.insert("unrated".into(), json!(agg.unrated));
    m.insert("attempts".into(), json!(attempts));
    m.insert("bottom_pct".into(), pct(agg.bottom, attempts));
    m.insert("shallow_pct".into(), pct(shallow, rated + shallow));
    m.insert("barely_pct".into(), pct(agg.barely, rated));
    m.insert("avg_peak_mm".into(), json!(avg_peak_mm(&agg.hist)));
    m.insert(
        "avg_ttp_ms".into(),
        if presses > 0 { json!(py_round_int(agg.ttp_ms as f64 / presses as f64)) } else { Value::Null },
    );
    m
}

/// `day_buckets`: `[(date, {bucket: agg})]` newest first, at least max(days, 14) long.
/// Returns `{"keys", "totals", "daily"}`: per design code summaries (+ `heat` 0..1 =
/// presses / busiest key's) over the first `days` days, and DAILY_DAYS
/// `{date, presses, shallow, bottom}` rows, oldest first.
pub fn summarize(
    day_buckets: &[(String, Buckets)],
    code_of: &dyn Fn(u32) -> Option<String>,
    days: usize,
) -> Value {
    let window = merge_days(day_buckets.iter().take(days).map(|(_, d)| d));
    let mut keys: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    let mut total = Agg::new();
    for (idx, a) in &window {
        if a.is_empty() {
            continue;
        }
        let code = code_of(*idx).filter(|c| !c.is_empty()).unwrap_or_else(|| format!("idx{idx}"));
        keys.insert(code, key_summary(a));
        total.merge(a);
    }
    let top = keys.values().map(|k| k["presses"].as_u64().unwrap_or(0)).max().unwrap_or(0);
    for k in keys.values_mut() {
        let p = k["presses"].as_u64().unwrap_or(0);
        let heat = if top > 0 { py_round(p as f64 / top as f64, 3) } else { 0.0 };
        k.insert("heat".into(), json!(heat));
    }
    let mut daily = Vec::new();
    for (date, d) in day_buckets.iter().take(DAILY_DAYS).rev() {
        let m = merge_days([d]);
        daily.push(json!({
            "date": date,
            "presses": m.values().map(|a| a.presses).sum::<u64>(),
            "shallow": m.values().map(|a| a.shallow).sum::<u64>(),
            "bottom": m.values().map(|a| a.bottom).sum::<u64>(),
        }));
    }
    let keys: Map<String, Value> = keys.into_iter().map(|(k, v)| (k, Value::Object(v))).collect();
    json!({"keys": keys, "totals": key_summary(&total), "daily": daily})
}

/// Read-back trigger setting: (mode, rt press mm, rt release mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trig {
    pub mode: i64,
    pub rt_press_mm: Option<f64>,
    pub rt_release_mm: Option<f64>,
}

/// The part of a trigger an actuation write must keep; None when unknown. Fixed mode
/// ignores RT.
pub fn trig_norm(t: Option<&Trig>) -> Option<Trig> {
    let t = t?;
    if t.mode == 0 {
        Some(Trig { mode: 0, rt_press_mm: None, rt_release_mm: None })
    } else {
        Some(*t)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Shallower,
    Deeper,
    Floor,
    Mixed,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Shallower => "shallower",
            Kind::Deeper => "deeper",
            Kind::Floor => "floor",
            Kind::Mixed => "mixed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Verdict {
    pub kind: Kind,
    pub target_raw: Option<i64>,
    pub current_raw: i64,
    pub presses: i64,
    pub attempts: i64,
    pub shallow: i64,
    pub barely: i64,
    pub shallow_pct: f64,
    pub barely_pct: f64,
    pub p10_mm: Option<f64>,
}

impl Verdict {
    pub fn to_value(&self) -> Value {
        let mut m = json!({
            "current_raw": self.current_raw, "presses": self.presses, "attempts": self.attempts,
            "shallow": self.shallow, "barely": self.barely, "shallow_pct": self.shallow_pct,
            "barely_pct": self.barely_pct, "p10_mm": self.p10_mm, "kind": self.kind.as_str(),
        });
        if let Some(t) = self.target_raw {
            m["target_raw"] = json!(t);
        }
        m
    }
}

/// Verdict for one aggregate recorded at `act_raw` (0.01 mm), or None when there is too
/// little data or nothing to suggest.
pub fn evaluate(agg: &Agg, act_raw: i64, deeper_ok: bool) -> Option<Verdict> {
    let rated = agg.presses as i64 - agg.unrated as i64;
    if rated < MIN_PRESSES {
        return None;
    }
    let shallow = agg.shallow as i64;
    let barely = agg.barely as i64;
    let attempts = rated + shallow;
    let s_rate = shallow as f64 / attempts as f64;
    let b_rate = barely as f64 / rated as f64;
    let mut v = Verdict {
        kind: Kind::Mixed,
        target_raw: None,
        current_raw: act_raw,
        presses: rated,
        attempts,
        shallow,
        barely,
        shallow_pct: py_round(100.0 * s_rate, 1),
        barely_pct: py_round(100.0 * b_rate, 1),
        p10_mm: peak_percentile(&agg.hist, P_QUANTILE),
    };
    let want_shallow = s_rate > SHALLOW_RATE;
    let want_deeper = deeper_ok && b_rate > BARELY_RATE;
    if want_shallow && want_deeper {
        return Some(v);
    }
    if want_shallow {
        let mut cand = act_raw - STEP_RAW;
        if let Some(p10) = v.p10_mm {
            cand = cand.min(py_round_int(p10 * 100.0) - MARGIN_RAW);
        }
        cand = cand.div_euclid(STEP_RAW) * STEP_RAW;
        cand = FLOOR_RAW.max(MIN_RAW).max(MAX_RAW.min(cand));
        if cand >= act_raw {
            v.kind = Kind::Floor;
            return Some(v);
        }
        v.kind = Kind::Shallower;
        v.target_raw = Some(cand);
        return Some(v);
    }
    if want_deeper {
        let step = if b_rate > BARELY_STRONG_RATE { DEEPER_STRONG_RAW } else { DEEPER_RAW };
        let cand = FLOOR_RAW.max(MAX_RAW.min(act_raw + step));
        if cand <= act_raw {
            return None;
        }
        v.kind = Kind::Deeper;
        v.target_raw = Some(cand);
        return Some(v);
    }
    None
}

fn mm(raw: i64) -> f64 {
    py_round(raw as f64 / 100.0, 2)
}

fn suggestion(scope: &str, sid: &str, label: &str, codes: &[String], v: &Verdict, trig: &Trig) -> Value {
    let cur = mm(v.current_raw);
    let new = mm(v.target_raw.unwrap_or(v.current_raw));
    let these = if codes.len() > 1 { "these keys" } else { "this key" };
    let (title, detail, score) = if v.kind == Kind::Shallower {
        let p10 = v.p10_mm.map(|p| format!("{p:.2}")).unwrap_or_else(|| "n/a".into());
        (
            format!("{label}: actuate earlier, {cur:.2} \u{2192} {new:.2} mm"),
            format!(
                "{:.1}% of your presses on {these} stopped before {cur:.2} mm and did not type. 9 in 10 of your presses reach {p10} mm or deeper, so {new:.2} mm should catch most of the missed ones.",
                v.shallow_pct
            ),
            v.shallow,
        )
    } else {
        (
            format!("{label}: actuate later, {cur:.2} \u{2192} {new:.2} mm"),
            format!(
                "{:.1}% of the presses that typed on {these} went less than 0.10 mm past {cur:.2} mm. Presses that light are often a resting or brushing finger, so {new:.2} mm leaves a little more room before a key types.",
                v.barely_pct
            ),
            v.barely,
        )
    };
    json!({
        "id": format!("{scope}:{sid}"), "scope": scope,
        "group": if scope == "group" { json!(sid) } else { Value::Null },
        "label": label, "codes": codes, "direction": v.kind.as_str(),
        "current_mm": cur, "suggested_mm": new,
        "mode": trig.mode, "rt_press_mm": trig.rt_press_mm, "rt_release_mm": trig.rt_release_mm,
        "presses": v.presses, "attempts": v.attempts, "shallow": v.shallow, "barely": v.barely,
        "shallow_pct": v.shallow_pct, "barely_pct": v.barely_pct, "p10_mm": v.p10_mm,
        "score": score, "title": title, "detail": detail,
    })
}

fn note(kind: &str, gid: &str, label: &str, v: Option<&Verdict>, presses: i64) -> Value {
    let text = match (kind, v) {
        ("data", _) => format!(
            "{label}: {presses} of {MIN_PRESSES} presses recorded at the current actuation. Suggestions start at {MIN_PRESSES}."
        ),
        ("floor", Some(v)) => format!(
            "{label}: {:.1}% of presses stopped short, but {:.2} mm is already at the 0.30 mm minimum Aether suggests, so there is nothing shallower to offer.",
            v.shallow_pct,
            mm(v.current_raw)
        ),
        (_, Some(v)) => format!(
            "{label}: presses bunch up right at {:.2} mm ({:.1}% stopped short, {:.1}% only just typed). Moving the point either way would make one of those worse, so no change is suggested.",
            mm(v.current_raw),
            v.shallow_pct,
            v.barely_pct
        ),
        _ => String::new(),
    };
    json!({"id": format!("note:{gid}"), "kind": kind, "group": gid, "label": label, "text": text})
}

/// Auto-tune suggestions.
///
/// * `rated`: idx -> agg recorded at the key's current actuation ([`rated_at`])
/// * `act_by_idx`: idx -> current read-back actuation, 0.01 mm
/// * `trig_by_idx`: idx -> read-back trigger
/// * `index_of_code`: design code -> idx
///
/// A key is "ready" only with both a read-back actuation and trigger mode. A group is
/// judged on its summed counters when every member is ready and they all share one
/// actuation and one trigger setting; a group suggestion covers its members, so no key
/// ever gets two (or opposite) suggestions. Every key not covered is then judged on its
/// own counters. Returns `{"suggestions": [...] most-affected-presses first, "notes"}`.
pub fn suggest(
    rated: &BTreeMap<u32, Agg>,
    act_by_idx: &HashMap<u32, u32>,
    trig_by_idx: &HashMap<u32, Trig>,
    index_of_code: &HashMap<String, u32>,
) -> Value {
    let code_of: BTreeMap<u32, String> = index_of_code.iter().map(|(c, i)| (*i, c.clone())).collect();
    let mut suggestions: Vec<(i64, String, Value)> = Vec::new();
    let mut notes: Vec<Value> = Vec::new();
    let mut covered: Vec<u32> = Vec::new();
    let ready = |i: u32| act_by_idx.contains_key(&i) && trig_norm(trig_by_idx.get(&i)).is_some();

    for g in groups() {
        let members: Vec<u32> = g.codes.iter().filter_map(|c| index_of_code.get(c).copied()).collect();
        if members.is_empty() || !members.iter().all(|&i| ready(i)) {
            continue;
        }
        let acts: Vec<u32> = {
            let mut a: Vec<u32> = members.iter().map(|i| act_by_idx[i]).collect();
            a.sort_unstable();
            a.dedup();
            a
        };
        let mut trigs: Vec<Trig> = Vec::new();
        for i in &members {
            let t = trig_norm(trig_by_idx.get(i)).unwrap();
            if !trigs.contains(&t) {
                trigs.push(t);
            }
        }
        if acts.len() != 1 || trigs.len() != 1 {
            continue;
        }
        let mut agg = Agg::new();
        for i in &members {
            if let Some(r) = rated.get(i) {
                agg.merge(r);
            }
        }
        match evaluate(&agg, acts[0] as i64, g.deeper_ok) {
            None => {
                let n = agg.presses as i64 - agg.unrated as i64;
                if n < MIN_PRESSES {
                    notes.push(note("data", g.id, g.label, None, n));
                }
            }
            Some(v) if matches!(v.kind, Kind::Shallower | Kind::Deeper) => {
                let codes: Vec<String> = members.iter().map(|i| code_of[i].clone()).collect();
                let s = suggestion("group", g.id, g.label, &codes, &v, &trigs[0]);
                let score = if v.kind == Kind::Shallower { v.shallow } else { v.barely };
                suggestions.push((score, format!("group:{}", g.id), s));
                covered.extend(members.iter().copied());
            }
            Some(v) => notes.push(note(v.kind.as_str(), g.id, g.label, Some(&v), 0)),
        }
    }
    for (&idx, code) in &code_of {
        if covered.contains(&idx) || !ready(idx) || !rated.contains_key(&idx) {
            continue;
        }
        if let Some(v) = evaluate(&rated[&idx], act_by_idx[&idx] as i64, deeper_code(code)) {
            if matches!(v.kind, Kind::Shallower | Kind::Deeper) {
                let trig = trig_norm(trig_by_idx.get(&idx)).unwrap();
                let s = suggestion("key", code, &key_label(code), &[code.clone()], &v, &trig);
                let score = if v.kind == Kind::Shallower { v.shallow } else { v.barely };
                suggestions.push((score, format!("key:{code}"), s));
            }
        }
    }
    suggestions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let suggestions: Vec<Value> = suggestions.into_iter().map(|(_, _, s)| s).collect();
    json!({"suggestions": suggestions, "notes": notes})
}

// ---------------------------------------------------------------- bridge

/// `Api.get_analytics(days, game)`. `days`/`game` are the raw bridge arguments (`game`:
/// a string or null). `supported` = `Api._stats_supported()`; `code_of` = `KeyMap.code_of`.
pub fn get_analytics(
    tel: &Telemetry,
    days: &Value,
    game: Option<&str>,
    supported: bool,
    code_of: &dyn Fn(u32) -> Option<String>,
) -> Value {
    let days = clamp_stats_days(days);
    let game = game.filter(|g| !g.is_empty()).and_then(clean_game);
    let buckets = tel.recent_buckets(days.max(DAILY_DAYS as i64), game.as_deref());
    let mut out = summarize(&buckets, code_of, days as usize);
    let games: Vec<Value> =
        tel.games_seen(days).into_iter().map(|(n, p)| json!({"name": n, "presses": p})).collect();
    let o = out.as_object_mut().expect("summarize returns an object");
    o.insert("ok".into(), json!(true));
    o.insert("enabled".into(), json!(tel.enabled()));
    o.insert("supported".into(), json!(supported));
    o.insert("board".into(), json!(tel.board()));
    o.insert("days".into(), json!(days));
    o.insert("game".into(), json!(game));
    o.insert("games".into(), Value::Array(games));
    o.insert("currentGame".into(), json!(tel.game()));
    out
}

/// `Api.get_tune_suggestions()`. `trig` = the bridge's `_trig_mode` map (idx -> read-back
/// trigger); `index_of_code` = `KeyMap.index_of_code`, or None when no key map is loaded
/// (-> the "unavailable" reply, like Python's `km is None`). Never writes anything.
pub fn get_tune_suggestions(
    tel: &Telemetry,
    supported: bool,
    trig: &HashMap<u32, Trig>,
    index_of_code: Option<&HashMap<String, u32>>,
) -> Value {
    let index_of_code = match index_of_code {
        Some(m) => m,
        None => return stats_unavailable(),
    };
    let mut out = json!({
        "ok": true, "enabled": tel.enabled(), "supported": supported,
        "min_presses": MIN_PRESSES, "window_days": TUNE_WINDOW_DAYS,
        "read_back": false, "suggestions": [], "notes": [],
    });
    if !supported {
        return out;
    }
    let act = tel.actuation();
    out["read_back"] = json!(!act.is_empty() && !trig.is_empty());
    let days: Vec<Buckets> = tel.recent_buckets(TUNE_WINDOW_DAYS, None).into_iter().map(|(_, d)| d).collect();
    let r = suggest(&rated_at(days.iter(), &act), &act, trig, index_of_code);
    let o = out.as_object_mut().expect("object");
    for (k, v) in r.as_object().expect("object") {
        o.insert(k.clone(), v.clone());
    }
    out
}
