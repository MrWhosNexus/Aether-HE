//! The board registry (port of `boards.py` + the registry views of `app_web`):
//! `data/board_registry.json` -> profiles, detection by VID:PID and USB
//! product string, and the `get_board` / `list_boards` shapes.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const WIN60_SLUG: &str = "aula-win60-he";
/// On-screen keyboard drawings (keyboard.jsx `LAYOUTS`), registry `uiLayout`.
const UI_LAYOUTS: [&str; 5] = ["60", "68", "69-iso", "75", "75-tri"];

#[derive(Debug, Clone)]
pub struct Profile {
    pub slug: String,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub form_factor: String,
    pub usage_page: Option<u16>,
    /// Absolute path of the board's layout JSON.
    pub keymap: PathBuf,
    pub protocol: Option<String>,
    pub capabilities: Value,
    pub status: String,
    pub issues: Value,
    pub product_strings: Vec<String>,
    pub lighting: Option<Value>,
    pub actuation: Option<Value>,
    pub offer_in_ui: Option<bool>,
    /// Declared on-screen drawing; `None` = inferred from the key codes.
    pub ui_layout: Option<&'static str>,
    /// The registry's raw `frameLen` (vendor HID frame size in bytes; MINI 60 family).
    pub frame_len: Option<usize>,
}

fn parse_id(v: &Value) -> Option<u16> {
    match v {
        Value::Number(n) => n.as_u64().and_then(|x| u16::try_from(x).ok()),
        Value::String(s) => {
            let t = s.trim();
            let (digits, radix) = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                Some(h) => (h, 16),
                None => (t, 10),
            };
            u16::from_str_radix(digits, radix).ok()
        }
        _ => None,
    }
}

fn norm_product(s: &str) -> String {
    s.trim().to_lowercase()
}

/// The registry block without the `_note`-style commentary keys.
fn public_block(v: Option<&Value>) -> Option<Value> {
    let v = v?;
    match v {
        Value::Object(m) => Some(Value::Object(
            m.iter().filter(|(k, _)| !k.starts_with('_')).map(|(k, v)| (k.clone(), v.clone())).collect(),
        )),
        Value::Null => None,
        other => Some(other.clone()),
    }
}

impl Profile {
    fn from_json(b: &Value, root: &Path) -> Result<Self, String> {
        let slug = b["slug"].as_str().ok_or("board missing string 'slug'")?.to_string();
        let keymap = b["keymap"].as_str().ok_or(format!("board {slug:?} missing 'keymap' path"))?;
        let vid = parse_id(&b["vid"]).ok_or(format!("{slug}.vid is not a USB id"))?;
        let pid = parse_id(&b["pid"]).ok_or(format!("{slug}.pid is not a USB id"))?;
        let usage_page = match &b["usage_page"] {
            Value::Null => None,
            Value::String(s) if s.is_empty() => None,
            v => Some(parse_id(v).ok_or(format!("{slug}.usage_page is not a usage page"))?),
        };
        let product_strings = match &b["productString"] {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) => a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect(),
            _ => vec![],
        };
        let ui_layout = match &b["uiLayout"] {
            Value::Null => None,
            v => Some(
                UI_LAYOUTS
                    .into_iter()
                    .find(|l| v.as_str() == Some(l))
                    .ok_or(format!("{slug}.uiLayout must be one of {UI_LAYOUTS:?}, got {v}"))?,
            ),
        };
        let kp = Path::new(keymap);
        Ok(Self {
            name: b["name"].as_str().unwrap_or(&slug).to_string(),
            vid,
            pid,
            form_factor: b["formFactor"].as_str().unwrap_or("?").to_string(),
            usage_page,
            keymap: if kp.is_absolute() { kp.to_path_buf() } else { root.join(kp) },
            protocol: b["protocol"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
            capabilities: public_block(b.get("capabilities")).unwrap_or(json!({})),
            status: b["status"].as_str().unwrap_or("planned").to_string(),
            issues: b.get("issues").cloned().filter(Value::is_array).unwrap_or(json!([])),
            product_strings,
            lighting: public_block(b.get("lighting")),
            actuation: public_block(b.get("actuation")),
            offer_in_ui: b["offerInUi"].as_bool(),
            ui_layout,
            frame_len: b["frameLen"].as_u64().filter(|n| *n > 0).map(|n| n as usize),
            slug,
        })
    }

    pub fn vid_pid(&self) -> String {
        format!("{:04X}:{:04X}", self.vid, self.pid)
    }

    /// Capability value: true | false | "wip" (default false).
    pub fn cap(&self, name: &str) -> &Value {
        self.capabilities.get(name).unwrap_or(&Value::Bool(false))
    }

    pub fn cap_on(&self, name: &str) -> bool {
        self.cap(name) == &Value::Bool(true)
    }

    pub fn drivable(&self) -> bool {
        self.protocol.is_some()
    }

    pub fn offered(&self) -> bool {
        self.offer_in_ui.unwrap_or_else(|| self.drivable())
    }

    pub fn matches_product(&self, product: Option<&str>) -> bool {
        let Some(p) = product.map(norm_product).filter(|p| !p.is_empty()) else { return false };
        self.product_strings.iter().any(|s| norm_product(s) == p)
    }

    /// `actuation.<key>` as `(min, max)` when declared.
    pub fn range(&self, key: &str) -> Option<(f64, f64)> {
        let r = self.actuation.as_ref()?.get(key)?.as_array()?;
        Some((r.first()?.as_f64()?, r.get(1)?.as_f64()?))
    }

    pub fn lighting_i64(&self, key: &str, default: i64) -> i64 {
        self.lighting.as_ref().and_then(|l| l.get(key)).and_then(Value::as_i64).unwrap_or(default)
    }

    /// `lighting.hostEngineMaxFps`, the measured sustainable stream rate.
    pub fn host_engine_max_fps(&self) -> Option<f64> {
        self.lighting.as_ref()?.get("hostEngineMaxFps")?.as_f64().filter(|f| *f > 0.0)
    }

    fn roster_entry(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("slug".into(), json!(self.slug));
        m.insert("name".into(), json!(self.name));
        m.insert("vidPid".into(), json!(self.vid_pid()));
        m.insert("formFactor".into(), json!(self.form_factor));
        m.insert("status".into(), json!(self.status));
        m.insert("capabilities".into(), self.capabilities.clone());
        m.insert("drivable".into(), json!(self.drivable()));
        m
    }

    /// The `active` object of `get_board` / `select_board`.
    pub fn active_json(&self, ui_layout: Option<&str>) -> Value {
        let mut m = self.roster_entry();
        m.insert("lighting".into(), self.lighting.clone().unwrap_or(Value::Null));
        m.insert("actuation".into(), self.actuation.clone().unwrap_or(Value::Null));
        if let Some(l) = ui_layout {
            m.insert("uiLayout".into(), json!(l));
        }
        Value::Object(m)
    }
}

pub struct Registry {
    pub profiles: Vec<Profile>,
    pub default_slug: String,
    /// (vid, pid) -> profiles in registry order.
    groups: BTreeMap<(u16, u16), Vec<usize>>,
}

/// One attached HID device as enumeration reports it.
#[derive(Debug, Clone)]
pub struct Seen {
    pub vid: u16,
    pub pid: u16,
    pub product: Option<String>,
}

impl Registry {
    pub fn load(root: &Path) -> Result<Self, String> {
        let p = root.join("data").join("board_registry.json");
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        Self::parse(&text, root)
    }

    pub fn parse(text: &str, root: &Path) -> Result<Self, String> {
        let raw: Value = serde_json::from_str(text).map_err(|e| format!("board registry: {e}"))?;
        let boards = raw["boards"].as_array().ok_or("board registry has no boards")?;
        let profiles: Vec<Profile> =
            boards.iter().map(|b| Profile::from_json(b, root)).collect::<Result<_, _>>()?;
        let mut groups: BTreeMap<(u16, u16), Vec<usize>> = BTreeMap::new();
        for (i, p) in profiles.iter().enumerate() {
            groups.entry((p.vid, p.pid)).or_default().push(i);
        }
        for (key, g) in &groups {
            let undisc = g.iter().filter(|&&i| profiles[i].product_strings.is_empty()).count();
            if g.len() > 1 && undisc > 1 {
                return Err(format!(
                    "duplicate VID:PID {:04X}:{:04X}: more than one entry without a productString \
                     discriminator", key.0, key.1));
            }
        }
        let default_slug = raw["default"].as_str().unwrap_or(WIN60_SLUG).to_string();
        if !profiles.iter().any(|p| p.slug == default_slug) {
            return Err(format!("default board {default_slug:?} not in registry"));
        }
        Ok(Self { profiles, default_slug, groups })
    }

    pub fn by_slug(&self, slug: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.slug == slug)
    }

    pub fn default(&self) -> &Profile {
        self.by_slug(&self.default_slug).expect("checked at load")
    }

    /// Profile for a VID:PID; an exact product-string match wins, else the
    /// pair's undiscriminated entry (or the first in registry order).
    pub fn by_ids(&self, vid: u16, pid: u16, product: Option<&str>) -> Option<&Profile> {
        let g = self.groups.get(&(vid, pid))?;
        if let Some(&i) = g.iter().find(|&&i| self.profiles[i].matches_product(product)) {
            return Some(&self.profiles[i]);
        }
        let i = g.iter().copied().find(|&i| self.profiles[i].product_strings.is_empty()).unwrap_or(g[0]);
        Some(&self.profiles[i])
    }

    /// Product strings other entries with `p`'s VID:PID claim.
    pub fn sibling_strings(&self, p: &Profile) -> Vec<String> {
        self.profiles
            .iter()
            .filter(|o| o.vid == p.vid && o.pid == p.pid && o.slug != p.slug)
            .flat_map(|o| o.product_strings.iter().cloned())
            .collect()
    }

    /// Attached registered boards: drivable first, registry order within groups
    /// (`drivers.connected_profiles`).
    pub fn connected(&self, seen: &[Seen]) -> Vec<&Profile> {
        let mut slugs = std::collections::BTreeSet::new();
        for d in seen {
            if let Some(p) = self.by_ids(d.vid, d.pid, d.product.as_deref()) {
                slugs.insert(p.slug.clone());
            }
        }
        let mut hits: Vec<&Profile> = self.profiles.iter().filter(|p| slugs.contains(&p.slug)).collect();
        hits.sort_by_key(|p| if p.drivable() { 0 } else { 1 });
        hits
    }

    /// `Api.get_board()`.
    pub fn get_board(&self, active: Option<&Profile>, ui_layout: &str) -> Value {
        let roster: Vec<Value> = self
            .profiles
            .iter()
            .map(|p| {
                let mut m = p.roster_entry();
                m.insert("issues".into(), p.issues.clone());
                Value::Object(m)
            })
            .collect();
        json!({"active": active.map(|p| p.active_json(Some(ui_layout))), "boards": roster})
    }

    /// `Api.list_boards()`.
    pub fn list_boards(&self, active: Option<&str>, attached: &[&str]) -> Value {
        let boards: Vec<Value> = self
            .profiles
            .iter()
            .map(|p| {
                let mut m = p.roster_entry();
                m.insert("offered".into(), json!(p.offered()));
                m.insert("connected".into(), json!(attached.contains(&p.slug.as_str())));
                m.insert("active".into(), json!(Some(p.slug.as_str()) == active));
                Value::Object(m)
            })
            .collect();
        json!({"ok": true, "boards": boards, "active": active})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
    }

    fn reg() -> Registry {
        Registry::load(&root()).unwrap()
    }

    #[test]
    fn win60_profile_and_ranges() {
        let r = reg();
        let b = r.by_slug(WIN60_SLUG).unwrap();
        assert_eq!(b.vid_pid(), "2E3C:C365");
        assert_eq!(b.range("travelRange"), Some((0.1, 3.4)));
        assert_eq!(r.default().slug, WIN60_SLUG);
        assert!(b.keymap.ends_with("ui/keymap.json"));
        assert!(b.lighting.as_ref().unwrap().get("_note").is_none());
    }

    #[test]
    fn shared_vid_pid_is_split_by_product_string_with_the_win60_as_fallback() {
        let r = reg();
        assert_eq!(r.by_ids(0x2E3C, 0xC365, Some("WIN 68 HE")).unwrap().slug, "aula-win68-he");
        assert_eq!(r.by_ids(0x2E3C, 0xC365, Some("WIN 60 HE")).unwrap().slug, WIN60_SLUG);
        assert_eq!(r.by_ids(0x2E3C, 0xC365, None).unwrap().slug, WIN60_SLUG);
        assert!(r.by_ids(0x1234, 0x5678, None).is_none());
    }

    #[test]
    fn the_shared_dongle_pid_is_split_between_the_mini_and_the_f75() {
        let r = reg();
        let slug = |p: Option<&str>| r.by_ids(0x0C45, 0xFEFE, p).unwrap().slug.clone();
        assert_eq!(slug(Some("AULA F75 HE Dongle")), "aula-f75-he-24g");
        assert_eq!(slug(Some("aula f75 he dongle ")), "aula-f75-he-24g");
        assert_eq!(slug(Some("MINI 60 HE PRO Dongle")), "aula-mini60he-pro-24g");
        // An unknown or missing string keeps the old fallback.
        assert_eq!(slug(None), "aula-mini60he-pro-24g");
        assert_eq!(slug(Some("something else")), "aula-mini60he-pro-24g");
        // With both links attached the cable entry comes first.
        let seen = [Seen { vid: 0x0C45, pid: 0xFEFE, product: Some("AULA F75 HE Dongle".into()) },
                    Seen { vid: 0x38A6, pid: 0x2729, product: Some("AULA F75 HE".into()) }];
        let found: Vec<&str> = r.connected(&seen).into_iter().map(|p| p.slug.as_str()).collect();
        assert_eq!(found, ["aula-f75-he", "aula-f75-he-24g"]);
    }

    #[test]
    fn get_board_always_has_an_active_key() {
        let r = reg();
        let g = r.get_board(r.by_slug(WIN60_SLUG), "60");
        assert_eq!(g["active"]["uiLayout"], "60");
        assert!(g["boards"].as_array().unwrap().len() > 1);
        assert!(r.get_board(None, "60")["active"].is_null());
    }

    #[test]
    fn ui_layout_is_read_from_the_registry_and_validated() {
        let r = reg();
        assert_eq!(r.by_slug("aula-kp-te153").unwrap().ui_layout, Some("69-iso"));
        assert_eq!(r.by_slug("aula-f75-tri-mode").unwrap().ui_layout, Some("75-tri"));
        assert!(r.profiles.iter().all(|p| p.ui_layout.is_some()));
        let one = |extra: &str| {
            Registry::parse(
                &format!(r#"{{"default":"a","boards":[{{"slug":"a","vid":"0x1","pid":"0x2","keymap":"k"{extra}}}]}}"#),
                &root(),
            )
        };
        assert_eq!(one("").unwrap().profiles[0].ui_layout, None);
        assert!(one(r#","uiLayout":"96""#).err().unwrap().contains("uiLayout"));
    }

    #[test]
    fn list_boards_marks_connected_and_active() {
        let r = reg();
        let l = r.list_boards(Some(WIN60_SLUG), &[WIN60_SLUG]);
        let w = l["boards"].as_array().unwrap().iter().find(|b| b["slug"] == WIN60_SLUG).unwrap();
        assert_eq!((w["connected"].as_bool(), w["active"].as_bool(), w["offered"].as_bool()),
                   (Some(true), Some(true), Some(true)));
    }
}
