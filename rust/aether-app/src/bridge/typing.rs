//! Writing mode inside the app (the typing assist): the one switch, the durable restore records and the board while
//! it is on.
//!
//! The assist itself (a keyboard hook that suggests and fixes words in every program) is `aether-typing`; this file
//! is what the app owes the board around it:
//! - Settings: `typing.enabled` (off by default: installing a keyboard hook is opt-in; THE one on/off state: the page
//!   switch, the tray item and the shortcut all flip it), `typing.mode` (`ghost` or `tab`: the suggestion choice,
//!   used on every start, after a game and after off/on; absent is ghost; a patch `mode: "off"` means
//!   `enabled: false`), `typing.fn` (the durable record of the Fn-layer patch) and `typing.options`
//!   (`lights.suggestions` / `lights.guard` / `lights.flash`, `guard`, `fnKeys`). Only the options somebody set are
//!   stored; an absent one has its default (key hints off, colour flash off, Enter guard and its light on, Fn keys
//!   on) and a stored value is always respected. A value of the wrong type counts as the default with a warning in
//!   the status. `writing.restore` is the board's own snapshot from the earlier in-app Writing tab; its name and
//!   format stay, so a restore owed by that build is still honoured. `writing.actuationMm` (set by `typing_set`, 0.5
//!   to 3.4 mm, default 2.0) and `rapidTrigger` (hand-edited only) are the typing mode's own actuation.
//! - The options and the suggestion choice can be set with writing mode off: they are stored and handed to the
//!   typing thread when it is switched on (and at start, and on every change). Nothing here depends on the page:
//!   the hook goes in and out only for the saved switch, a game and quitting, never because a window opened, closed,
//!   hid or polled.
//! - Writing mode on with a keyboard connected: snapshot every key (saved BEFORE the first write), write the typing
//!   actuation, make every key a calm steady white, or dark while the likely letters light up, with only the typing
//!   colours on top (the overlay layer owns the frame, so no effect shows through; lighting the user switched off
//!   stays off). Off, a running game, a
//!   disconnect or quitting: put everything back. The record is deleted only after every write was read back, and
//!   kept if it belongs to another board.
//! - The Fn keys: the first time the user turns writing mode on (and `fnKeys` is not switched off), Fn+B (Fn+Space
//!   where the firmware allows) sends F13 and Fn+Y F14, which the typing thread reads as the toggle and the stats
//!   line. The patch has its own record, saved before the first write, and STAYS while writing mode is off so the
//!   shortcut can turn it back on; only switching `fnKeys` off, or the original-state restore, undoes it, and the
//!   record is deleted only after a verified undo. A user who never turned writing mode on never has the Fn layer
//!   written.
//! - The shortcut is armed (`TypingHost::set_shortcut`) while the feature is supported, `fnKeys` is on, a Fn record
//!   exists, no game runs and the app is not quitting: the hook takes the key while it is in, a hotkey while it is out.
//! - The hook is in only while writing mode is on and no game runs. Quitting takes it out first.
//!
//! The thread that owns the hook is behind [`TypingHost`]; every test uses a fake one. Nothing here sees typed text.
use super::*;
use aether_device::driver::{Paint, TriggerDetail};
use aether_device::{FnPatchError, FnPatchRecord, TypingKeys};
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Duration;

pub(crate) const METHODS: &[&str] = &["typing_status", "typing_set"];

/// How often the pump looks whether a game that paused the assist is gone.
const GAME_RECHECK: Duration = Duration::from_secs(2);

/// The suggestion choice, independent of the platform (`aether-typing` is for Windows and macOS). Whether writing mode is on is
/// `enabled`, not a mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypingMode {
    /// Suggestions appear as I type (ghost text).
    Ghost,
    /// A suggestion waits until I press Tab.
    TabOnly,
}

impl TypingMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Ghost => "ghost",
            Self::TabOnly => "tab",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Ghost => "Suggest automatically",
            Self::TabOnly => "Suggest when I press Tab",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        [Self::Ghost, Self::TabOnly].into_iter().find(|m| m.id() == id)
    }
}

/// The typing assist's switches, independent of the platform (a mirror of `aether_typing::TypingOptions`; that crate is
/// for Windows and macOS). The defaults are Aether's: key hints and the colour flash off, the Enter guard and its light on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypingOptions {
    /// The likeliest-letter lights and the cyan Tab light (the page's "Light up likely next keys").
    pub light_suggestions: bool,
    /// The red Enter light while a message is held.
    pub light_guard: bool,
    /// The 600 ms flash after a mode change.
    pub light_flash: bool,
    /// The Enter guard.
    pub guard: bool,
}

impl Default for TypingOptions {
    fn default() -> Self {
        Self { light_suggestions: false, light_guard: true, light_flash: false, guard: true }
    }
}

/// The thread that owns the keyboard hook and the typist. The real one (`aether-typing`'s `TypingThread`) is built
/// only in `main`; tests use a fake.
pub trait TypingHost: Send + Sync {
    /// Put the hook in or take it out. Returns once done (a game never starts with it in).
    fn set_active(&self, on: bool);
    /// Whether the hook is in: false after `set_active(true)` means the system refused it.
    fn is_active(&self) -> bool;
    /// Choose the suggestion mode (with the 600 ms flash when the user turned it on).
    fn set_mode(&self, mode: TypingMode);
    /// Switch the lights and the Enter guard on or off; takes effect at once and the lights it changes are announced.
    fn set_options(&self, options: TypingOptions);
    /// Arm or disarm the shortcut (F13): with the hook in the hook takes the key, with it out a hotkey does, and a
    /// press is [`TypingEvent::Toggle`]. Returns once in place, so a game never starts with the key registered.
    fn set_shortcut(&self, armed: bool);
    /// Why the hook cannot go in, and what the user can do about it, if the host knows.
    fn refusal(&self) -> Option<String> {
        None
    }
    /// Have the system ask the user for the permission the hook needs, if it needs one (macOS). Called only when the
    /// user has just turned writing mode on; `set_active` itself never asks. Must not wait for the answer.
    fn ask_permission(&self) {}
}

/// The keys the typist colours, by design code.
pub type TypingLights = Vec<(&'static str, [u8; 3])>;

/// What the typing side tells the bridge. Sent from threads that must not block, handled by [`Bridge::typing_event`].
#[derive(Debug)]
pub enum TypingEvent {
    /// The typist's colours changed.
    Lights(TypingLights),
    /// A game started or ended.
    Game,
    /// A change asked for from the tray: the same patch `typing_set` takes.
    Set(Value),
    /// One press of the shortcut: writing mode flips (nothing happens while a game runs).
    Toggle,
    /// The hook came out without being asked (macOS: the user withdrew the permission).
    HookLost,
    /// The timer: a game that paused things may be over.
    Tick,
}

/// What the tray shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypingTray {
    pub supported: bool,
    pub enabled: bool,
    /// The saved suggestion choice (shown whether or not writing mode is on).
    pub mode: TypingMode,
    /// Enabled, but the hook is out because a game runs.
    pub paused: bool,
}

type Listener = Arc<dyn Fn(TypingTray) + Send + Sync>;

/// What one press of the shortcut did, for the on-screen message: writing mode is on or off now, or why it could not
/// change. Never any typed text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypingNotice {
    pub enabled: bool,
    pub error: Option<String>,
}

type NoticeListener = Arc<dyn Fn(TypingNotice) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FnState {
    /// Not applied on this connection (yet).
    Pending,
    Applied,
    Unsupported,
    Failed,
}

struct Inner {
    host: Option<Arc<dyn TypingHost>>,
    enabled: bool,
    /// The user turned it off in this run: honoured even if the saved flag could not be written, so a failed save
    /// never lets the hook come back.
    user_off: bool,
    /// The saved suggestion choice.
    mode: TypingMode,
    plan: TypingLights,
    /// A game runs (looked at while writing mode is on or the shortcut exists).
    game: bool,
    /// The Fn record and `fnKeys` say a shortcut exists: a game's end is worth looking for even with writing mode off.
    shortcut_wanted: bool,
    /// What the typing thread was last told about the shortcut (`None`: not yet, in this run).
    armed: Option<bool>,
    stopping: bool,
    /// The saved snapshot has the paint tables (so the lights may stream over firmware lighting).
    paint_saved: bool,
    /// The options last handed to the typing thread (`None`: not yet, in this run).
    options: Option<TypingOptions>,
    fn_state: FnState,
    toggle: Option<String>,
    error: Option<String>,
    fn_error: Option<String>,
    listener: Option<Listener>,
    notice: Option<NoticeListener>,
    told: Option<TypingTray>,
}

pub(crate) struct TypingRt {
    inner: Mutex<Inner>,
    /// A user operation put the board back while the mode was on: look again after it.
    reassert: AtomicBool,
    /// Held while the hook goes in and while quitting takes it out, so a sync that was already running cannot put the
    /// hook back after `typing_shutdown` (which does not take the session lock).
    gate: Mutex<()>,
}

impl Default for TypingRt {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                host: None,
                enabled: false,
                user_off: false,
                mode: TypingMode::Ghost,
                plan: Vec::new(),
                game: false,
                shortcut_wanted: false,
                armed: None,
                stopping: false,
                paint_saved: false,
                options: None,
                fn_state: FnState::Pending,
                toggle: None,
                error: None,
                fn_error: None,
                listener: None,
                notice: None,
                told: None,
            }),
            reassert: AtomicBool::new(false),
            gate: Mutex::new(()),
        }
    }
}

type Keys = BTreeMap<usize, (u8, f64, f64, f64)>;

#[derive(Deserialize, Serialize)]
struct SavedPaint {
    active: u8,
    slot0: Vec<u8>,
    slot1: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
struct Restore {
    board: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    serial: Option<String>,
    keys: Keys,
    paint: Option<SavedPaint>,
}

/// The typing mode's own actuation (`writing.actuationMm`, `writing.rapidTrigger`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Prefs {
    actuation_mm: f64,
    rapid_trigger: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { actuation_mm: 2.0, rapid_trigger: false }
    }
}

impl Prefs {
    /// Each preference on its own: one of the wrong type keeps its default and leaves the other as stored. The flag
    /// says one was wrong.
    fn parse(block: &Value) -> (Self, bool) {
        let mut prefs = Self::default();
        let mut bad = !block.is_object();
        if let Some(v) = block.get("actuationMm") {
            match v.as_f64() {
                Some(mm) => prefs.actuation_mm = mm,
                None => bad = true,
            }
        }
        if let Some(v) = block.get("rapidTrigger") {
            match v.as_bool() {
                Some(on) => prefs.rapid_trigger = on,
                None => bad = true,
            }
        }
        (prefs, bad)
    }
}

/// `settings.json` `writing`: the actuation preferences and the board's restore record.
#[derive(Default, Serialize)]
struct Writing {
    #[serde(flatten)]
    prefs: Prefs,
    #[serde(skip_serializing_if = "Option::is_none")]
    restore: Option<Restore>,
    #[serde(skip)]
    warning: Option<&'static str>,
}

/// The Fn-layer patch record on disk: which board, which key is the toggle, and what to undo.
#[derive(Clone, Deserialize, Serialize)]
struct FnFile {
    board: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    serial: Option<String>,
    /// Design code of the toggle key ("B", "Space").
    toggle: String,
    record: FnPatchRecord,
}

/// The smallest and largest typing actuation `typing_set` accepts, in mm.
const ACTUATION_MIN_MM: f64 = 0.5;
const ACTUATION_MAX_MM: f64 = 3.4;

/// `settings.json` `typing.options`: the lights, the Enter guard and whether the Fn keys are patched. All on is the
/// default (and upstream's behaviour).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Opts {
    typing: TypingOptions,
    fn_keys: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self { typing: TypingOptions::default(), fn_keys: true }
    }
}


impl Opts {
    /// What a stored block says; an absent value is its default, and so is one that is not true or false. The flag
    /// says one was wrong.
    fn parse(block: &Value) -> (Self, bool) {
        fn flag(v: Option<&Value>, to: &mut bool, bad: &mut bool) {
            match v {
                None | Some(Value::Null) => {}
                Some(Value::Bool(b)) => *to = *b,
                Some(_) => *bad = true,
            }
        }
        let mut o = Self::default();
        let mut bad = false;
        if !block.is_object() {
            return (o, true);
        }
        match block.get("lights") {
            None | Some(Value::Null) => {}
            Some(l) if l.is_object() => {
                flag(l.get("suggestions"), &mut o.typing.light_suggestions, &mut bad);
                flag(l.get("guard"), &mut o.typing.light_guard, &mut bad);
                flag(l.get("flash"), &mut o.typing.light_flash, &mut bad);
            }
            Some(_) => bad = true,
        }
        flag(block.get("guard"), &mut o.typing.guard, &mut bad);
        flag(block.get("fnKeys"), &mut o.fn_keys, &mut bad);
        (o, bad)
    }
}

/// The settings part of a `typing_set` patch, checked as a whole before anything is applied.
#[derive(Default)]
struct OptionsPatch {
    suggestions: Option<bool>,
    light_guard: Option<bool>,
    flash: Option<bool>,
    guard: Option<bool>,
    fn_keys: Option<bool>,
    actuation_mm: Option<f64>,
}

impl OptionsPatch {
    fn parse(patch: &Map<String, Value>) -> Result<Self, String> {
        fn flag(v: Option<&Value>, what: &str) -> Result<Option<bool>, String> {
            match v {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Bool(b)) => Ok(Some(*b)),
                Some(_) => Err(format!("{what} must be true or false")),
            }
        }
        let mut out = Self::default();
        match patch.get("lights") {
            None | Some(Value::Null) => {}
            Some(Value::Object(l)) => {
                if let Some(k) = l.keys().find(|k| !["suggestions", "guard", "flash"].contains(&k.as_str())) {
                    return Err(format!("unknown light setting '{k}' (use suggestions, guard or flash)"));
                }
                out.suggestions = flag(l.get("suggestions"), "lights.suggestions")?;
                out.light_guard = flag(l.get("guard"), "lights.guard")?;
                out.flash = flag(l.get("flash"), "lights.flash")?;
            }
            Some(_) => return Err("lights must be an object with suggestions, guard and flash".into()),
        }
        out.guard = flag(patch.get("guard"), "guard")?;
        out.fn_keys = flag(patch.get("fnKeys"), "fnKeys")?;
        out.actuation_mm = match patch.get("actuationMm") {
            None | Some(Value::Null) => None,
            Some(Value::Number(n)) => match n.as_f64() {
                Some(mm) if mm.is_finite() && (ACTUATION_MIN_MM..=ACTUATION_MAX_MM).contains(&mm) => Some(mm),
                _ => return Err(format!("actuationMm must be between {ACTUATION_MIN_MM} and {ACTUATION_MAX_MM} mm")),
            },
            Some(_) => {
                return Err(format!("actuationMm must be a number from {ACTUATION_MIN_MM} to {ACTUATION_MAX_MM} (mm)"))
            }
        };
        Ok(out)
    }

    /// Whether anything stored in `typing.options` is in it.
    fn has_options(&self) -> bool {
        self.suggestions.is_some()
            || self.light_guard.is_some()
            || self.flash.is_some()
            || self.guard.is_some()
            || self.fn_keys.is_some()
    }

    fn is_empty(&self) -> bool {
        !self.has_options() && self.actuation_mm.is_none()
    }

    /// The block to store after this patch: every valid value stored before, plus what the patch sets. Nothing else
    /// is written, so an option nobody chose keeps following the defaults.
    fn merge_into(&self, stored: Option<&Value>) -> Value {
        let mut lights = Map::new();
        let mut block = Map::new();
        if let Some(Value::Object(old)) = stored {
            if let Some(Value::Object(l)) = old.get("lights") {
                for k in ["suggestions", "guard", "flash"] {
                    if let Some(Value::Bool(b)) = l.get(k) {
                        lights.insert(k.into(), json!(b));
                    }
                }
            }
            for k in ["guard", "fnKeys"] {
                if let Some(Value::Bool(b)) = old.get(k) {
                    block.insert(k.into(), json!(b));
                }
            }
        }
        for (k, v) in [("suggestions", self.suggestions), ("guard", self.light_guard), ("flash", self.flash)] {
            if let Some(b) = v {
                lights.insert(k.into(), json!(b));
            }
        }
        for (k, v) in [("guard", self.guard), ("fnKeys", self.fn_keys)] {
            if let Some(b) = v {
                block.insert(k.into(), json!(b));
            }
        }
        if !lights.is_empty() {
            block.insert("lights".into(), Value::Object(lights));
        }
        Value::Object(block)
    }

    fn apply_to(&self, o: Opts) -> Opts {
        let mut o = o;
        o.typing.light_suggestions = self.suggestions.unwrap_or(o.typing.light_suggestions);
        o.typing.light_guard = self.light_guard.unwrap_or(o.typing.light_guard);
        o.typing.light_flash = self.flash.unwrap_or(o.typing.light_flash);
        o.typing.guard = self.guard.unwrap_or(o.typing.guard);
        o.fn_keys = self.fn_keys.unwrap_or(o.fn_keys);
        o
    }
}

/// `settings.json` `typing`. A record that does not parse is kept as it is (it may still be owed), and so is an
/// `options` block as long as no `typing_set` sets one.
#[derive(Default)]
struct Typing {
    enabled: bool,
    /// The saved suggestion choice (`None`: never chosen, so ghost).
    mode: Option<TypingMode>,
    fn_rec: Option<Value>,
    opts: Opts,
    /// `typing.options` as stored (written back unchanged until an option is set).
    opts_raw: Option<Value>,
    warning: Option<&'static str>,
}

impl Typing {
    fn to_value(&self) -> Value {
        let mut v = json!({"enabled": self.enabled});
        if let Some(mode) = self.mode {
            v["mode"] = json!(mode.id());
        }
        if let Some(rec) = &self.fn_rec {
            v["fn"] = rec.clone();
        }
        if let Some(raw) = &self.opts_raw {
            v["options"] = raw.clone();
        }
        v
    }

    /// The suggestion choice in force.
    fn mode(&self) -> TypingMode {
        self.mode.unwrap_or(TypingMode::Ghost)
    }

    /// An option was set: `raw` is the block to store from now on, and `opts` what it says.
    fn set_opts(&mut self, opts: Opts, raw: Value) {
        self.opts = opts;
        self.opts_raw = Some(raw);
    }

    fn fn_file(&self) -> Result<Option<FnFile>, String> {
        match &self.fn_rec {
            None => Ok(None),
            Some(v) => serde_json::from_value(v.clone())
                .map(Some)
                .map_err(|e| format!("the saved Fn-key record cannot be read ({e}); it was left as it is")),
        }
    }
}

/// The trigger modes `aether_protocol` writes (it refuses any other, so a key saved in another mode could not be
/// put back).
fn restorable_mode(mode: u8) -> bool {
    matches!(mode, 0 | 12 | 13)
}

fn key_values(t: &TriggerDetail) -> (u8, f64, f64, f64) {
    (t.mode, t.travel_mm, t.rt_press_mm, t.rt_release_mm)
}

fn key_details(keys: Keys) -> BTreeMap<usize, TriggerDetail> {
    keys.into_iter()
        .map(|(i, (mode, travel_mm, rt_press_mm, rt_release_mm))| {
            (i, TriggerDetail { mode, travel_mm, rt_press_mm, rt_release_mm })
        })
        .collect()
}

impl Bridge {
    fn tin(&self) -> MutexGuard<'_, Inner> {
        self.typing.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---- wiring (main) ----

    /// The thread that owns the hook. `main` builds the real one (Windows and macOS); nothing else ever does.
    pub fn set_typing_host(&self, host: Arc<dyn TypingHost>) {
        self.tin().host = Some(host);
    }

    /// Told whenever what the tray shows changes. Called from whichever thread changed it, with no lock held; it must
    /// not block.
    pub fn set_typing_listener(&self, listener: Listener) {
        self.tin().listener = Some(listener);
    }

    /// Who shows the message after a press of the shortcut (the page's switch and the tray show their own state).
    pub fn set_typing_notice(&self, listener: Arc<dyn Fn(TypingNotice) + Send + Sync>) {
        self.tin().notice = Some(listener);
    }

    fn typing_say(&self, enabled: bool, error: Option<String>) {
        let listener = self.tin().notice.clone();
        if let Some(listener) = listener {
            listener(TypingNotice { enabled, error });
        }
    }

    /// Run the events from the typing side on their own thread (the bridge's lock is taken there, never in the thread
    /// that owns the hook).
    pub fn typing_pump(self: &Arc<Self>, events: mpsc::Receiver<TypingEvent>)
        -> std::io::Result<std::thread::JoinHandle<()>> {
        let me = Arc::downgrade(self);
        std::thread::Builder::new().name("aether-typing-events".into()).spawn(move || loop {
            let wait = me
                .upgrade()
                .and_then(|b| b.typing_deadline())
                .unwrap_or(Duration::from_secs(3600));
            let event = match events.recv_timeout(wait) {
                Ok(event) => event,
                Err(mpsc::RecvTimeoutError::Timeout) => TypingEvent::Tick,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            match me.upgrade() {
                Some(b) => b.typing_event(event),
                None => return,
            }
        })
    }

    /// At start: with the feature on, the hook goes in unless a game is already running. Games are looked at once
    /// first, so the hook is not in for the seconds before the poll thread's first look.
    pub fn typing_start(&self) {
        if let Some(g) = self.game_service() {
            g.tick();
        }
        let mut s = self.sess();
        self.typing_sync_locked(&mut s);
    }

    /// Quitting: the hook and the hotkey come out before anything else (then the caller restores the board as it
    /// always does). The Fn patch stays, with its record.
    pub fn typing_shutdown(&self) {
        let _gate = self.typing.gate.lock().unwrap_or_else(|e| e.into_inner());
        let host = {
            let mut g = self.tin();
            g.stopping = true;
            g.armed = Some(false);
            g.host.take()
        };
        if let Some(host) = host {
            host.set_active(false);
            host.set_shortcut(false);
        }
    }

    /// When the pump should look even if nothing arrives: while a game has the hook (or the shortcut) out, every few
    /// seconds (nothing announces that the game's process is gone: the profile switch announces it only after its own
    /// revert debounce).
    pub(crate) fn typing_deadline(&self) -> Option<Duration> {
        let g = self.tin();
        (g.game && (g.enabled || g.shortcut_wanted) && !g.stopping).then_some(GAME_RECHECK)
    }

    /// What the tray shows now.
    pub fn typing_tray(&self) -> TypingTray {
        Self::tray_of(&self.tin())
    }

    fn tray_of(g: &Inner) -> TypingTray {
        TypingTray {
            supported: g.host.is_some(),
            enabled: g.enabled,
            mode: g.mode,
            paused: g.enabled && g.game,
        }
    }

    /// Tell the listener if what the tray shows changed.
    fn typing_notify(&self) {
        let (listener, now) = {
            let mut g = self.tin();
            let now = Self::tray_of(&g);
            if g.told == Some(now) {
                return;
            }
            g.told = Some(now);
            (g.listener.clone(), now)
        };
        if let Some(listener) = listener {
            listener(now);
        }
    }

    // ---- settings ----

    /// Whether the feature is on: the saved flag, unless the user turned it off in this run.
    /// `Err` when the settings file cannot be read: nothing may then be decided from it.
    fn typing_enabled(&self) -> Result<bool, Value> {
        let saved = self.load_typing()?.enabled;
        Ok(saved && !self.tin().user_off)
    }

    /// What the settings file says about the typing assist. A file that exists but cannot be read or parsed is an
    /// error, never "defaults": the callers decide about a restore, the Fn undo record and the saved flag from this,
    /// and defaults would silently drop them. A missing file is a normal first run.
    fn load_typing(&self) -> Result<Typing, Value> {
        let settings = self
            .settings
            .load()
            .map_err(|e| fail(format!("could not read the settings file: {e}")))?;
        let Some(block) = settings.and_then(|v| v.get("typing").cloned()).filter(|v| !v.is_null()) else {
            return Ok(Typing::default());
        };
        const INVALID: &str = "invalid typing settings; defaults used for invalid values";
        let (enabled, mut warning) = match block.get("enabled") {
            None | Some(Value::Null) => (false, None),
            Some(Value::Bool(b)) => (*b, None),
            Some(_) => (false, Some(INVALID)),
        };
        // The suggestion choice. "off" is not one (writing mode is `enabled`): it counts as no choice.
        let mode = match block.get("mode") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) if id == "off" => None,
            Some(Value::String(id)) => match TypingMode::from_id(id) {
                Some(mode) => Some(mode),
                None => {
                    warning = Some(INVALID);
                    None
                }
            },
            Some(_) => {
                warning = Some(INVALID);
                None
            }
        };
        let opts_raw = block.get("options").filter(|v| !v.is_null()).cloned();
        let opts = match &opts_raw {
            None => Opts::default(),
            Some(raw) => {
                let (opts, bad) = Opts::parse(raw);
                if bad {
                    warning = Some(INVALID);
                }
                opts
            }
        };
        Ok(Typing { enabled, mode, fn_rec: block.get("fn").filter(|v| !v.is_null()).cloned(), opts, opts_raw, warning })
    }

    /// For the status the page shows only: an unreadable file shows as defaults with a warning.
    fn typing_for_display(&self) -> Typing {
        self.load_typing()
            .unwrap_or_else(|_| Typing { warning: Some("could not read typing settings; defaults used"), ..Typing::default() })
    }

    fn writing_for_display(&self) -> Writing {
        self.load_writing()
            .unwrap_or_else(|_| Writing { warning: Some("could not read writing settings; defaults used"), ..Writing::default() })
    }

    fn err_text(e: &Value) -> String {
        e["error"].as_str().unwrap_or("not saved").to_string()
    }

    fn save_typing(&self, typing: &Typing) -> Result<(), Value> {
        self.save_patch(Map::from_iter([("typing".into(), typing.to_value())]))
            .map_err(|e| fail(format!("could not save typing settings: {e}")))
    }

    /// As `load_typing`: unreadable is an error, not defaults (an owed restore must not vanish).
    fn load_writing(&self) -> Result<Writing, Value> {
        let settings = self
            .settings
            .load()
            .map_err(|e| fail(format!("could not read the settings file: {e}")))?;
        let Some(block) = settings
            .and_then(|v| v.get("writing").cloned())
            .filter(|v| !v.is_null())
        else {
            return Ok(Writing::default());
        };
        // A bad preference cannot make us forget an otherwise valid restore.
        let restore = serde_json::from_value::<Option<Restore>>(block["restore"].clone());
        let (prefs, bad_prefs) = Prefs::parse(&block);
        let warning = if bad_prefs || restore.is_err() {
            Some("invalid writing settings; defaults used for invalid values")
        } else {
            None
        };
        Ok(Writing {
            prefs,
            restore: restore.unwrap_or_default(),
            warning,
        })
    }

    fn save_writing(&self, writing: &Writing) -> Result<(), Value> {
        self.save_patch(Map::from_iter([("writing".into(), json!(writing))]))
            .map_err(|e| fail(format!("could not save writing settings: {e}")))
    }

    // ---- the bridge methods ----

    pub(crate) fn call_typing(&self, method: &str, args: &[Value]) -> Option<Value> {
        Some(match method {
            "typing_status" => {
                let s = self.sess();
                self.typing_status_value(&s)
            }
            "typing_set" => self.typing_set(arg(args, 0)),
            _ => return None,
        })
    }

    fn typing_status_value(&self, s: &Session) -> Value {
        let typing = self.typing_for_display();
        let writing = self.writing_for_display();
        let (supported, active, game, fn_state, toggle, error, fn_error) = {
            let g = self.tin();
            (
                g.host.clone(),
                g.host.as_ref().is_some_and(|h| h.is_active()),
                g.game,
                g.fn_state,
                g.toggle.clone(),
                g.error.clone(),
                g.fn_error.clone(),
            )
        };
        let mode = typing.mode();
        let enabled = typing.enabled && !self.tin().user_off;
        // The Fn patch outlives writing mode being off: it is "off" only for a user who never had it written.
        let fn_keys = match (enabled || typing.fn_rec.is_some(), fn_state) {
            (false, _) => "off",
            (true, _) if !typing.opts.fn_keys => "disabled",
            (true, FnState::Applied) if s.drv.is_some() => "applied",
            (true, FnState::Unsupported) if s.drv.is_some() => "unsupported",
            (true, FnState::Failed) if s.drv.is_some() => "error",
            (true, _) => "pending",
        };
        let actuation = if !s.typing_on {
            "off"
        } else if writing.restore.as_ref().is_some_and(|r| !r.keys.is_empty()) {
            "applied"
        } else {
            "unavailable"
        };
        let lights = if self.typing_lights_supported(s) { "ok" } else { "unsupported" };
        // What the connected board can do in writing mode, whether the mode is on or not (null: no board).
        let available = s.drv.as_ref().map(|d| {
            json!({
                "actuation": Self::typing_actuation_supported(s, d.as_ref()),
                "fnKeys": Self::typing_fn_supported(s, d.as_ref()),
                "lights": self.ov_supported(s, s.km.is_some()),
            })
        });
        let error = error
            .or(fn_error.filter(|_| enabled))
            .or(typing.warning.or(writing.warning).map(str::to_string));
        json!({
            "ok": true,
            "supported": supported.is_some(),
            "enabled": enabled,
            "mode": mode.id(),
            "modeLabel": mode.label(),
            "toggleKey": if fn_keys == "applied" { json!(toggle) } else { Value::Null },
            "hookActive": active,
            "gamePaused": enabled && game,
            "fnKeys": fn_keys,
            "actuation": actuation,
            "lights": lights,
            "available": available,
            "options": {
                "lights": {
                    "suggestions": typing.opts.typing.light_suggestions,
                    "guard": typing.opts.typing.light_guard,
                    "flash": typing.opts.typing.light_flash,
                },
                "guard": typing.opts.typing.guard,
                "fnKeys": typing.opts.fn_keys,
                "actuationMm": s.clamp("travelRange", writing.prefs.actuation_mm),
            },
            "actuationRange": {"min": ACTUATION_MIN_MM, "max": ACTUATION_MAX_MM},
            "error": error,
        })
    }

    /// `typing_set({enabled?, mode?, lights?: {suggestions?, guard?, flash?}, guard?, fnKeys?, actuationMm?})`.
    /// Returns the status (and `ok: false` + `error` when something was refused).
    ///
    /// `enabled` is the one on/off state. `mode` is the suggestion choice, `ghost` or `tab`: it is saved and works with
    /// writing mode off too; `mode: "off"` is `enabled: false`. The whole patch is checked first: a value of the wrong
    /// type, an unknown key in `lights`, an actuation outside 0.5 to 3.4 mm, or `mode: "off"` together with
    /// `enabled: true` refuses all of it, and nothing is applied or saved. The options (`lights`, `guard`, `fnKeys`,
    /// `actuationMm`) and the choice can be set with writing mode off (they are stored and apply once it is on). They
    /// are applied before `enabled`; if one cannot be (the settings cannot be read or saved, the Fn keys cannot be
    /// put back), the answer is `ok: false` with the reason, and the rest of the patch is not applied. `fnKeys: false`
    /// undoes the Fn patch now; `actuationMm` puts the board back and re-enters the mode with the new value. If the
    /// undo fails the option stays on, with one exception: a patched key the user changed since makes the undo refuse
    /// for good, so the option is stored off all the same, nothing is written, the record is kept and the answer is
    /// `ok: false` saying so.
    fn typing_set(&self, patch: &Value) -> Value {
        let Some(patch) = patch.as_object() else {
            return fail("writing mode settings must be an object");
        };
        let mut enabled = match patch.get("enabled") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => return fail("enabled must be true or false"),
        };
        let choice = match patch.get("mode") {
            None | Some(Value::Null) => None,
            // The old third mode: writing mode off.
            Some(Value::String(id)) if id == "off" => {
                if enabled == Some(true) {
                    return fail("mode off and enabled true disagree");
                }
                enabled = Some(false);
                None
            }
            Some(Value::String(id)) => match TypingMode::from_id(id) {
                Some(mode) => Some(mode),
                None => return fail(format!("unknown suggestion mode '{id}'")),
            },
            Some(_) => return fail("mode must be ghost or tab"),
        };
        let options = match OptionsPatch::parse(patch) {
            Ok(options) => options,
            Err(e) => return fail(e),
        };
        let Some(host) = self.tin().host.clone() else {
            return fail("writing mode is not available in this build of Aether");
        };
        let mut s = self.sess();
        let mut error = None;
        // Applied, but with something to tell (keys left as the user changed them).
        let mut notice = None;
        if !options.is_empty() {
            match self.typing_apply_options(&mut s, &options, &host) {
                Ok(kept) => notice = kept,
                Err(e) => {
                    let mut out = self.typing_status_value(&s);
                    out["ok"] = json!(false);
                    out["error"] = e["error"].clone();
                    return out;
                }
            }
            // The board was put back for a new actuation, or the Fn keys are wanted again: look again now, so the
            // answer below is the state after it. (Not when this very patch turns writing mode off.)
            let reassert = self.typing.reassert.swap(false, Ordering::SeqCst);
            if enabled != Some(false) && (reassert || options.fn_keys.is_some()) {
                self.typing_sync_locked(&mut s);
            }
        }
        // The choice is saved first, so that turning writing mode on in the same patch starts with it.
        if let Some(choice) = choice {
            if let Err(e) = self.typing_choose(&mut s, &host, choice) {
                error = Some(e["error"].clone());
            }
        }
        if let (Some(on), None) = (enabled, &error) {
            let done = if on { self.typing_enable(&mut s) } else { self.typing_disable(&mut s) };
            if let Err(e) = done {
                error = Some(e["error"].clone());
            }
        }
        self.typing_arm();
        let mut out = self.typing_status_value(&s);
        if let Some(e) = error.or(notice.map(|n| json!(n))) {
            out["ok"] = json!(false);
            out["error"] = e;
        }
        out
    }

    /// Save the suggestion choice and hand it to the typing thread; with writing mode on, look again.
    fn typing_choose(&self, s: &mut Session, host: &Arc<dyn TypingHost>, choice: TypingMode) -> Result<(), Value> {
        let mut typing = self.load_typing()?;
        if typing.mode != Some(choice) {
            typing.mode = Some(choice);
            self.save_typing(&typing)?;
        }
        self.tin().mode = choice;
        host.set_mode(choice);
        if typing.enabled && !self.tin().user_off {
            self.typing_sync_locked(s);
        }
        self.typing_notify();
        Ok(())
    }

    /// Store the options of a `typing_set` patch and make them true. The options come first so that a refusal leaves
    /// everything as it was; `actuationMm` is saved last (and the options are put back if that fails).
    fn typing_apply_options(
        &self,
        s: &mut Session,
        patch: &OptionsPatch,
        host: &Arc<dyn TypingHost>,
    ) -> Result<Option<&'static str>, Value> {
        const KEYS_KEPT: &str = "Fn keys are off. You changed one of them since Aether set it up, so the keys you \
                                 changed were left as they are and nothing was written to the Fn layer.";
        let mut notice = None;
        let before = self.load_typing()?;
        let enabled = before.enabled && !self.tin().user_off;
        let next = patch.apply_to(before.opts);
        let raw = patch.merge_into(before.opts_raw.as_ref());
        let actuation = match patch.actuation_mm {
            Some(mm) => {
                // Unreadable settings are an error here, before anything is done.
                let writing = self.load_writing()?;
                Some((mm, (writing.prefs.actuation_mm - mm).abs() > 1e-9))
            }
            None => None,
        };
        // Fn keys off while they are patched (the patch outlives writing mode being off): undo now, the option only
        // changes once the board did.
        if before.opts.fn_keys && !next.fn_keys && s.drv.is_some() {
            match self.typing_fn_undo(s) {
                Ok(()) => {}
                // Retrying cannot succeed while the key stays as the user made it: the switch goes off, the record
                // stays.
                Err(FnUndo { changed: true, .. }) => notice = Some(KEYS_KEPT),
                Err(e) => return Err(fail(e.message)),
            }
        }
        if patch.has_options() {
            // Read again: the undo above saved the block without its record.
            let mut typing = self.load_typing()?;
            typing.set_opts(next, raw);
            self.save_typing(&typing)?;
            if enabled && !before.opts.fn_keys && next.fn_keys {
                self.tin().fn_state = FnState::Pending;
            }
            self.typing_push_options(host, next.typing, false);
            self.typing_calm_refresh(s);
        }
        if let Some((mm, changed)) = actuation {
            let saved = (|| {
                if changed {
                    // The user's values go back first; the mode looks again after (`typing_after_call`).
                    self.typing_leave_locked(s)?;
                }
                self.save_actuation(mm)
            })();
            if let Err(e) = saved {
                if patch.has_options() {
                    if let Ok(mut typing) = self.load_typing() {
                        typing.opts = before.opts;
                        typing.opts_raw = before.opts_raw.clone();
                        let _ = self.save_typing(&typing);
                        self.typing_push_options(host, before.opts.typing, false);
                        self.typing_calm_refresh(s);
                    }
                }
                return Err(e);
            }
        }
        Ok(notice)
    }

    /// `writing.actuationMm`, with the rest of the `writing` block (the restore record, `rapidTrigger`, anything
    /// else) left exactly as it is.
    fn save_actuation(&self, mm: f64) -> Result<(), Value> {
        let settings = self
            .settings
            .load()
            .map_err(|e| fail(format!("could not read the settings file: {e}")))?;
        let mut block = match settings.and_then(|v| v.get("writing").cloned()) {
            None | Some(Value::Null) => json!({}),
            Some(v) if v.is_object() => v,
            Some(_) => return Err(fail("the saved writing settings cannot be read; left as they are")),
        };
        block["actuationMm"] = json!(mm);
        self.save_patch(Map::from_iter([("writing".into(), block)]))
            .map_err(|e| fail(format!("could not save writing settings: {e}")))
    }

    /// Hand the options to the typing thread (when they differ from what it was last given, or `force`).
    fn typing_push_options(&self, host: &Arc<dyn TypingHost>, options: TypingOptions, force: bool) {
        {
            let mut g = self.tin();
            if !force && g.options == Some(options) {
                return;
            }
            g.options = Some(options);
        }
        host.set_options(options);
    }

    fn typing_enable(&self, s: &mut Session) -> Result<(), Value> {
        let mut typing = self.load_typing()?;
        if !typing.enabled {
            typing.enabled = true;
            self.save_typing(&typing)?;
        }
        {
            let mut g = self.tin();
            g.enabled = true;
            g.user_off = false;
            // The saved suggestion choice, not ghost text: it survives off and on.
            g.mode = typing.mode();
            g.error = None;
            g.fn_error = None;
            g.fn_state = FnState::Pending;
        }
        let host = self.tin().host.clone();
        if let Some(host) = host {
            // The thread has the saved options and choice before the hook goes in.
            self.typing_push_options(&host, typing.opts.typing, true);
            host.set_mode(typing.mode());
        }
        self.typing_sync_locked(s);
        let (hook_in, game) = {
            let g = self.tin();
            (g.host.as_ref().is_some_and(|h| h.is_active()), g.game)
        };
        if !hook_in && !game {
            // The system refused the hook: leave the feature off, as the user sees it.
            let reason = self.tin().error.clone().unwrap_or_else(|| "the keyboard hook could not be installed".into());
            typing.enabled = false;
            let _ = self.save_typing(&typing);
            let host = {
                let mut g = self.tin();
                g.enabled = false;
                g.host.clone()
            };
            // The user is here and has just asked for this: the one time the system's own question is welcome.
            if let Some(host) = host {
                host.ask_permission();
            }
            self.typing_notify();
            return Err(fail(reason));
        }
        Ok(())
    }

    /// For the original-state restore: writing mode leaves first, exactly as when the owner turns it off, and then the
    /// Fn patch is undone as well (the restore puts the keyboard back as it was, shortcut included). It stays off until
    /// the owner turns it on again, which writes the Fn keys again.
    pub(crate) fn typing_off_for_restore(&self, s: &mut Session) -> Result<(), Value> {
        let off = self.typing_disable(s);
        let fn_keys = self.typing_fn_restore(s);
        self.typing_arm();
        match (off, fn_keys) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(e), Ok(())) => Err(e),
            (Ok(()), Err(m)) => Err(fail(m)),
            (Err(e), Err(m)) => Err(fail(format!("{}; {m}", Self::err_text(&e)))),
        }
    }

    /// Hook out first (before anything can fail), then the board, then the saved flag. The Fn patch stays (so the
    /// shortcut can turn writing mode back on); only `fnKeys: false` and the original-state restore undo it. Runs
    /// again for an already-off feature (it retries a restore that failed before). Every failure is reported, none
    /// stops the steps after it, and a flag that could not be saved cannot bring the hook back in this run
    /// (`user_off`).
    fn typing_disable(&self, s: &mut Session) -> Result<(), Value> {
        let host = {
            let mut g = self.tin();
            g.enabled = false;
            g.user_off = true;
            g.error = None;
            g.host.clone()
        };
        self.typing_hook_out(host.as_deref());
        let board = self.typing_restore_board(s);
        let saved = match self.load_typing() {
            Ok(mut typing) if typing.enabled => {
                typing.enabled = false;
                self.save_typing(&typing)
            }
            Ok(_) => Ok(()),
            // The hook is out and the board restored (or reported) above: only the saved flag is in doubt.
            Err(e) => Err(e),
        };
        let mut problems = Vec::new();
        for r in [board, saved] {
            if let Err(e) = r {
                problems.push(e["error"].as_str().unwrap_or("failed").to_string());
            }
        }
        let result = if problems.is_empty() { Ok(()) } else { Err(problems.join("; ")) };
        if let Err(e) = &result {
            self.tin().error = Some(e.clone());
        }
        self.typing_notify();
        result.map_err(fail)
    }

    /// The hook comes out (no typed text is watched, no suggestion made). The suggestion choice stays: it is where
    /// writing mode starts the next time.
    fn typing_hook_out(&self, host: Option<&dyn TypingHost>) {
        if let Some(host) = host {
            if host.is_active() {
                host.set_active(false);
            }
        }
        self.tin().plan.clear();
    }

    fn hook_refusal(host: &dyn TypingHost) -> String {
        let system = if cfg!(target_os = "macos") { "macOS" } else { "Windows" };
        host.refusal().unwrap_or_else(|| format!("{system} did not allow the keyboard hook"))
    }

    /// Tell the typing thread whether the shortcut is armed: supported, `fnKeys` on, a Fn record exists, no game and
    /// not quitting. Told again only when that changes. An unreadable settings file decides nothing.
    fn typing_arm(&self) {
        let (host, stopping) = {
            let g = self.tin();
            (g.host.clone(), g.stopping)
        };
        let Some(host) = host else { return };
        let wants = match self.load_typing() {
            Ok(t) => t.opts.fn_keys && t.fn_rec.is_some(),
            Err(_) => return,
        };
        let armed = wants && !stopping && !self.typing_game_running();
        {
            let mut g = self.tin();
            g.shortcut_wanted = wants;
            if g.armed == Some(armed) {
                return;
            }
            g.armed = Some(armed);
        }
        host.set_shortcut(armed);
    }

    /// A game is running when a detected game process is: not while the profile switch merely still holds the game
    /// (`active` stays set through its revert debounce after the process is gone).
    fn typing_game_running(&self) -> bool {
        let game = self.call_games("games_status", &[]).unwrap_or_default();
        game["detected"].as_array().is_some_and(|g| !g.is_empty())
    }

    // ---- events from the typing side ----

    /// One thing the typing side or the shell tells the app. Takes the session lock.
    pub(crate) fn typing_event(&self, event: TypingEvent) {
        match event {
            TypingEvent::Set(patch) => {
                // A tray command has nobody to tell: a refusal is kept where the page's status shows it.
                let answer = self.call("typing_set", &[patch]);
                if answer["ok"] == json!(false) {
                    self.tin().error = answer["error"].as_str().map(str::to_string);
                }
            }
            TypingEvent::Toggle => {
                // One press of the shortcut. Nothing toggles while a game runs or the app quits (the shortcut is not
                // armed then either; this covers a press that was already on its way).
                if self.tin().stopping || self.typing_game_running() {
                    return;
                }
                let on = match self.typing_enabled() {
                    Ok(on) => on,
                    // Unreadable settings never stop the off switch: what is running says which way the press goes.
                    Err(_) if self.tin().enabled => true,
                    Err(e) => {
                        let why = Self::err_text(&e);
                        self.tin().error = Some(why.clone());
                        self.typing_say(false, Some(why));
                        return;
                    }
                };
                let answer = self.call("typing_set", &[json!({"enabled": !on})]);
                let error = (answer["ok"] == json!(false))
                    .then(|| answer["error"].as_str().unwrap_or("that did not work").to_string());
                if error.is_some() {
                    self.tin().error = error.clone();
                }
                self.typing_say(answer["enabled"] == json!(true), error);
            }
            TypingEvent::Game => {
                // A game that just started: the hook and the hotkey come out before anything else, without waiting
                // for the session lock (a game never starts with the hook in).
                self.typing_game_hook_out();
                let mut s = self.sess();
                self.typing_sync_locked(&mut s);
            }
            TypingEvent::Lights(plan) => {
                let mut s = self.sess();
                self.tin().plan = plan;
                self.typing_lights_apply(&mut s);
            }
            TypingEvent::HookLost => {
                // Writing mode goes off as if the user had switched it off, and says why. (Not if they were quicker,
                // or a game has the hook out anyway.)
                let mut s = self.sess();
                let host = {
                    let g = self.tin();
                    g.host.clone().filter(|h| g.enabled && !g.game && !g.stopping && !h.is_active())
                };
                let Some(host) = host else { return };
                let _ = self.typing_disable(&mut s);
                self.tin().error = Some(Self::hook_refusal(&*host));
                self.typing_arm();
            }
            TypingEvent::Tick => {
                let paused = {
                    let g = self.tin();
                    g.game && (g.enabled || g.shortcut_wanted)
                };
                // Paused for a game: is it gone? Only then is the session lock worth taking.
                if paused && self.typing_game_running() {
                    return;
                }
                if paused {
                    let mut s = self.sess();
                    self.typing_sync_locked(&mut s);
                }
            }
        }
    }

    /// If a game runs, take the hook and the hotkey out now (needs no session lock).
    fn typing_game_hook_out(&self) {
        let (host, armed) = {
            let g = self.tin();
            (g.host.clone(), g.armed == Some(true))
        };
        let Some(host) = host else { return };
        if (host.is_active() || armed) && self.typing_game_running() {
            if host.is_active() {
                host.set_active(false);
            }
            if armed {
                self.tin().armed = Some(false);
                host.set_shortcut(false);
            }
        }
    }

    /// After a user operation that put the board back (`typing_leave_locked`): look again once it is done.
    pub(crate) fn typing_after_call(&self) {
        if self.typing.reassert.swap(false, Ordering::SeqCst) {
            let mut s = self.sess();
            self.typing_sync_locked(&mut s);
        }
    }

    /// A calibration ended (session lock held): the mode that stood aside for it looks again after the call.
    pub(crate) fn typing_after_calibration(&self) {
        self.typing.reassert.store(true, Ordering::SeqCst);
    }

    /// The connection came up (session lock held): Fn keys, then the mode.
    pub(crate) fn typing_on_connect(&self, s: &mut Session) {
        self.tin().fn_state = FnState::Pending;
        // The patch stays while writing mode is off; only the Fn keys being switched off owes an undo.
        let owed = self.load_typing().map(|t| !t.opts.fn_keys);
        if matches!(owed, Ok(true)) {
            if let Err(e) = self.typing_fn_restore(s) {
                self.tin().fn_error = Some(e);
            }
        }
        self.typing_sync_locked(s);
    }

    /// The connection is gone (session lock held).
    pub(crate) fn typing_link_gone(&self) {
        {
            let mut g = self.tin();
            g.fn_state = FnState::Pending;
            g.toggle = None;
        }
        self.set_typing_layer(None);
    }

    // ---- reconcile ----

    /// What should be true now, made true: the hook (feature on, no game), the shortcut, the Fn keys and the board.
    /// Called after every event that can change it, never per key.
    pub(crate) fn typing_sync_locked(&self, s: &mut Session) {
        let (host, stopping) = {
            let g = self.tin();
            (g.host.clone(), g.stopping)
        };
        let Some(host) = host else { return };
        if stopping {
            return;
        }
        let typing = match self.load_typing() {
            Ok(typing) => typing,
            Err(e) => {
                // Unreadable settings: nothing is decided from them, the board is left as it is.
                self.tin().error = Some(e["error"].as_str().unwrap_or("could not read the settings").to_string());
                self.typing_notify();
                return;
            }
        };
        let enabled = typing.enabled && !self.tin().user_off;
        if enabled {
            self.typing_push_options(&host, typing.opts.typing, false);
        }
        // A game matters while writing mode is on, and while the shortcut exists (it is not armed during one).
        let wants_shortcut = typing.opts.fn_keys && typing.fn_rec.is_some();
        let running = (enabled || wants_shortcut) && self.typing_game_running();
        let game = enabled && running;
        {
            let mut g = self.tin();
            g.enabled = enabled;
            g.game = running;
            g.mode = typing.mode();
            g.shortcut_wanted = wants_shortcut;
        }
        if !enabled || game {
            self.typing_hook_out(Some(&*host));
            match self.typing_restore_board(s) {
                // A restore that was owed and now held: whatever it reported before is over (not while the saved flag
                // still says on, which a failed save left in doubt).
                Ok(()) if !typing.enabled || game => self.tin().error = None,
                Ok(()) => {}
                Err(e) => {
                    self.tin().error =
                        Some(e["error"].as_str().unwrap_or("could not restore the keyboard").to_string());
                }
            }
            // The patch stays in place; look at it once per connection so the status can name the shortcut.
            if wants_shortcut && s.drv.is_some() && self.tin().fn_state == FnState::Pending {
                self.typing_fn_apply(s);
            }
            self.typing_arm();
            self.typing_notify();
            return;
        }
        if !host.is_active() {
            {
                // Quitting may have started since this sync did: the hook does not go in then.
                let _gate = self.typing.gate.lock().unwrap_or_else(|e| e.into_inner());
                if self.tin().stopping {
                    return;
                }
                // The suggestion choice first, then the hook.
                host.set_mode(typing.mode());
                host.set_active(true);
            }
            if !host.is_active() {
                self.tin().error = Some(Self::hook_refusal(&*host));
                // The hotkey still works without the hook: a press must be able to switch writing mode off.
                self.typing_arm();
                self.typing_notify();
                return;
            }
            self.tin().error = None;
        }
        if s.drv.is_some() && !self.tin().stopping {
            if typing.opts.fn_keys && self.tin().fn_state == FnState::Pending {
                self.typing_fn_apply(s);
            }
            if !s.typing_on && !s.calibrating {
                match self.typing_enter(s) {
                    Ok(None) => self.tin().error = None,
                    Ok(Some(reason)) => self.tin().error = Some(reason.into()),
                    Err(e) => {
                        self.tin().error = Some(e["error"].as_str().unwrap_or("could not apply the typing mode").to_string());
                    }
                }
            }
        }
        self.typing_lights_apply(s);
        self.typing_arm();
        self.typing_notify();
    }

    // ---- lights ----

    fn typing_lights_supported(&self, s: &Session) -> bool {
        self.ov_supported(s, s.km.is_some())
            && (!s.drv.as_ref().is_some_and(|d| d.supports("paint_readback"))
                || self.tin().paint_saved
                || self.fx_lock().as_ref().is_some_and(|e| e.is_running()))
    }

    /// How much of the calm white the typing mode shows: none while the likely letters light up (only they are to be
    /// seen, on a dark board, as upstream leaves the letters around them dark). Else the user's brightness, nothing
    /// where they switched their lighting off. Their last `set_light` / `set_custom_colors` says; a host effect they started (which does not
    /// say) counts as on. Lighting nobody has set yet is dark rather than a guess.
    fn typing_calm_level(&self, s: &Session) -> f64 {
        use super::session::LastLight;
        if self.tin().options.is_some_and(|o| o.light_suggestions) {
            return 0.0;
        }
        let max = s.board.lighting_i64("brightnessMax", 4).max(1) as f64;
        let scale = |b: i64| (b as f64 / max).clamp(0.0, 1.0);
        let effect = !s.carrier_on && self.fx_lock().as_ref().is_some_and(|e| e.is_running());
        match (&s.light_src, effect) {
            (Some(LastLight::Light(l)), _) if l.power_on => scale(l.brightness),
            (Some(LastLight::Light(_)), false) => 0.0,
            (Some(LastLight::Custom { brightness, .. }), _) => scale(*brightness),
            (_, true) => 1.0,
            (_, false) => 0.0,
        }
    }

    /// The user's lighting or effect changed while writing mode may be on: the calm white follows their brightness.
    pub(crate) fn typing_calm_refresh(&self, s: &Session) {
        self.set_typing_calm(self.typing_calm_level(s));
    }

    /// Hand the typist's colours to the overlay layer (and keep the carrier up while there is a layer).
    fn typing_lights_apply(&self, s: &mut Session) {
        let (show, plan) = {
            let g = self.tin();
            (g.enabled && !g.game, g.plan.clone())
        };
        let km = s.km.clone();
        let show = show && s.typing_on && s.drv.is_some() && self.typing_lights_supported(s);
        match (show, km) {
            (true, Some(km)) => {
                let keys = aether_effects::overlays::typing_keys(
                    |code| km.index_of_code.get(code).copied(),
                    plan.iter().map(|(code, rgb)| (*code, *rgb)),
                );
                self.typing_calm_refresh(s);
                self.set_typing_layer(Some(keys));
                self.overlay_sync(s);
            }
            _ => {
                if self.typing_layer().is_some() {
                    self.set_typing_layer(None);
                    self.overlay_sync(s);
                }
            }
        }
    }

    // ---- the board's actuation while the mode is on ----

    /// Writing mode changes the keyboard's Fn layer and every key's actuation only on the board those writes were
    /// run on: the WIN 60 HE, recognised by one of its own USB product strings. Other boards on the same driver (the
    /// WIN 68 HE, an unknown keyboard on the WIN 60 HE's ids such as the M4G MAG75 PRO) keep their keys as they are;
    /// suggestions still work there.
    fn typing_keyboard_writes(s: &Session) -> bool {
        s.board.slug == crate::boards::WIN60_SLUG && s.own_product
    }

    fn typing_actuation_supported(s: &Session, driver: &dyn Driver) -> bool {
        Self::typing_keyboard_writes(s)
            && s.km.is_some()
            && driver.supports("actuation_readback")
            && driver.supports("paint_readback")
    }

    fn typing_fn_supported(s: &Session, driver: &dyn Driver) -> bool {
        Self::typing_keyboard_writes(s) && driver.supports("typing_keys")
    }

    fn typing_enter(&self, s: &mut Session) -> Result<Option<&'static str>, Value> {
        if s.calibrating {
            return Err(fail("Calibration in progress - finish it first"));
        }
        let Some(driver) = s.drv.clone() else {
            return Ok(None);
        };
        if s.typing_on {
            return Ok(None);
        }
        self.typing_recover(s)?;
        let mut writing = self.load_writing()?;
        if writing.restore.is_some() {
            return Ok(Some("a restore is pending for another board"));
        }
        writing.prefs.actuation_mm = s.clamp("travelRange", writing.prefs.actuation_mm);
        let keys = match s.km.clone() {
            Some(km) if Self::typing_actuation_supported(s, driver.as_ref()) => {
                let current = driver
                    .read_trigger_detail(&km)
                    .map_err(|e| self.op_fail(s, e))?;
                let indices = km.indices();
                if indices.iter().all(|i| current.contains_key(i)) {
                    // A key in a mode the protocol cannot write back is left out: it is never overwritten.
                    indices
                        .into_iter()
                        .map(|i| (i, key_values(&current[&i])))
                        .filter(|(_, (mode, ..))| restorable_mode(*mode))
                        .collect()
                } else {
                    Keys::new()
                }
            }
            _ => Keys::new(),
        };
        let running = self.fx_lock().as_ref().is_some_and(|e| e.is_running());
        let paint = if driver.supports("paint_readback") && !running {
            let Paint { active, slot0, slot1 } = driver.read_paint().map_err(|e| self.op_fail(s, e))?;
            Some(SavedPaint { active, slot0, slot1 })
        } else {
            None
        };
        self.tin().paint_saved = paint.is_some();
        writing.restore = Some(Restore {
            board: s.board.slug.clone(),
            serial: s.serial.clone(),
            keys,
            paint,
        });
        // The record is on disk before the first write; if it cannot be saved nothing is written.
        self.save_writing(&writing)?;
        self.apply_typing_actuation(s, &writing, &writing.restore.as_ref().unwrap().keys)?;
        s.typing_on = true;
        s.typing_paint_dirty = false;
        Ok(None)
    }

    fn apply_typing_actuation(&self, s: &mut Session, writing: &Writing, current: &Keys) -> Result<(), Value> {
        let mode = if writing.prefs.rapid_trigger { 12 } else { 0 };
        let travel = (writing.prefs.actuation_mm * 100.0).round_ties_even() / 100.0;
        let rt = s.clamp("rtRange", 0.30);
        let idxs: Vec<_> = current
            .iter()
            .filter_map(|(&i, &(m, t, p, r))| {
                (m != mode || t != travel || (mode != 0 && (p != rt || r != rt))).then_some(i)
            })
            .collect();
        let intervals = (mode != 0).then_some(rt);
        self.write_typing_keys(s, &idxs, mode, travel, intervals, intervals)
    }

    fn typing_read_keys(&self, s: &mut Session, saved: &Keys) -> Result<Keys, Value> {
        let driver = self.need_drv(s)?;
        let km = s.km.clone().ok_or_else(|| fail("no keymap"))?;
        let current = driver
            .read_trigger_detail(&km)
            .map_err(|e| self.op_fail(s, e))?;
        saved
            .keys()
            .map(|i| {
                current
                    .get(i)
                    .map(|t| (*i, key_values(t)))
                    .ok_or_else(|| fail("could not read every key for the typing mode"))
            })
            .collect()
    }

    fn write_typing_keys(
        &self,
        s: &mut Session,
        indices: &[usize],
        mode: u8,
        travel: f64,
        press: Option<f64>,
        release: Option<f64>,
    ) -> Result<(), Value> {
        if indices.is_empty() {
            return Ok(());
        }
        self.need_drv(s)?
            .set_actuation(indices, mode, travel, press, release)
            .map_err(|e| self.op_fail(s, e))?;
        self.note_trigger_write(
            s,
            indices,
            mode.into(),
            travel,
            press.unwrap_or_default(),
            release.unwrap_or_default(),
        );
        Ok(())
    }

    /// A user operation (trigger write, profile apply, calibration, board change, disconnect) needs the board as the
    /// user left it: put it back first. The typing mode looks again after the operation (`typing_after_call`).
    pub(crate) fn typing_leave_locked(&self, s: &mut Session) -> Result<(), Value> {
        let was_on = s.typing_on;
        let result = self.typing_restore_board(s);
        if was_on && result.is_ok() {
            self.typing.reassert.store(true, Ordering::SeqCst);
        }
        result
    }

    /// Put the board back from the record, if one is owed to it.
    pub(crate) fn typing_restore_board(&self, s: &mut Session) -> Result<(), Value> {
        if s.drv.is_none() {
            s.typing_on = false;
            self.set_typing_layer(None);
            return Ok(());
        }
        self.typing_recover(s).map(|_| ())
    }

    pub(crate) fn typing_recover(&self, s: &mut Session) -> Result<Option<&'static str>, Value> {
        let mut writing = self.load_writing()?;
        let Some(saved) = writing.restore.as_ref().filter(|r| {
            r.board == s.board.slug
                && r.serial
                    .as_ref()
                    .is_none_or(|serial| s.serial.as_ref() == Some(serial))
        }) else {
            return Ok(writing.warning);
        };
        let driver = self.need_drv(s)?;
        if !saved.keys.is_empty() {
            let current = self.typing_read_keys(s, &saved.keys)?;
            let mut groups: Vec<(_, Vec<usize>)> = vec![];
            for (&index, &config) in &saved.keys {
                if current[&index] == config {
                    continue;
                }
                match groups.iter_mut().find(|(c, _)| c == &config) {
                    Some((_, indices)) => indices.push(index),
                    None => groups.push((config, vec![index])),
                }
            }
            let wrote_keys = !groups.is_empty();
            for ((mode, travel, press, release), indices) in groups {
                let pair = mode != 0 || (press != 0.0 && release != 0.0);
                self.write_typing_keys(
                    s,
                    &indices,
                    mode,
                    travel,
                    pair.then_some(press),
                    pair.then_some(release),
                )?;
                // Match the Win60 driver's pacing between writes, including
                // the gap before asking the board to read the values back.
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if wrote_keys
                && driver.supports("actuation_readback")
                && self.typing_read_keys(s, &saved.keys)? != saved.keys
            {
                return Err(fail("the keyboard did not retain the restored actuation"));
            }
            self.note_read_back(s, &key_details(saved.keys.clone()));
        }
        let restore_carrier_light = self.park_typing_carrier(s, saved.paint.is_some());
        s.typing_on = false;
        if let Some(paint) = &saved.paint {
            let paint = Paint {
                active: paint.active,
                slot0: paint.slot0.clone(),
                slot1: paint.slot1.clone(),
            };
            if !driver.supports("paint_readback")
                || driver.read_paint().map_err(|e| self.op_fail(s, e))? != paint
            {
                driver.write_paint(&paint).map_err(|e| self.op_fail(s, e))?;
            }
        }
        let had_paint = saved.paint.is_some();
        self.sync_after_typing(s, restore_carrier_light || had_paint, had_paint)?;
        // Colours painted while the mode was on live only in `light_src`: the saved paint is the older table.
        if std::mem::take(&mut s.typing_paint_dirty) && had_paint {
            let running = self.fx_lock().as_ref().is_some_and(|e| e.is_running());
            if let (Some(crate::bridge::session::LastLight::Custom { colors, brightness, speed }), false) =
                (s.light_src.clone(), running || self.overlay_active(s))
            {
                driver.set_per_key_rgb(&colors, brightness, speed).map_err(|e| self.op_fail(s, e))?;
            }
        }
        writing.restore = None;
        self.save_writing(&writing)?;
        self.tin().paint_saved = false;
        Ok(writing.warning)
    }

    /// The user's own values while the mode holds the board's (the page shows these).
    pub(crate) fn typing_saved_keys(&self) -> BTreeMap<usize, TriggerDetail> {
        key_details(self.writing_for_display().restore.map(|r| r.keys).unwrap_or_default())
    }

    // ---- the Fn keys ----

    fn fn_matches(s: &Session, file: &FnFile) -> bool {
        file.board == s.board.slug
            && file.serial.as_ref().is_none_or(|serial| s.serial.as_ref() == Some(serial))
    }

    /// Put F13 / F14 on the Fn layer. The record is saved by the driver's `persist` step, after every read and check
    /// and before the first write; a refusal before that writes nothing and the next candidate key is tried.
    fn typing_fn_apply(&self, s: &mut Session) {
        let result = self.typing_fn_apply_inner(s);
        let mut g = self.tin();
        match result {
            Ok(Some(label)) => {
                g.fn_state = FnState::Applied;
                g.toggle = Some(label);
                g.fn_error = None;
            }
            Ok(None) => {
                g.fn_state = FnState::Unsupported;
                g.toggle = None;
                g.fn_error = None;
            }
            Err(e) => {
                g.fn_state = FnState::Failed;
                g.toggle = None;
                g.fn_error = Some(e);
            }
        }
    }

    fn typing_fn_apply_inner(&self, s: &mut Session) -> Result<Option<String>, String> {
        let Some(driver) = s.drv.clone() else { return Ok(None) };
        if !Self::typing_fn_supported(s, driver.as_ref()) {
            return Ok(None);
        }
        let (Some(km), Some(ctx)) = (s.km.clone(), self.keymap_ctx(s)) else {
            return Ok(None);
        };
        let typing = self.load_typing().map_err(|e| Self::err_text(&e))?;
        let previous = match typing.fn_file()? {
            Some(file) if Self::fn_matches(s, &file) => Some(file),
            Some(_) => return Err("a restore of the Fn keys is pending for another keyboard".into()),
            None => None,
        };
        let (board, serial) = (s.board.slug.clone(), s.serial.clone());
        // A key that already carries the patch goes first, so its record is the one that gets replaced.
        let prior_toggle = previous.as_ref().and_then(|f| f.record.entries.first().map(|e| e.index));
        let mut candidates = TypingKeys::candidates(&km);
        candidates.sort_by_key(|c| Some(c.toggle.index) != prior_toggle);
        let mut refusal = None;
        for keys in candidates {
            let code = km.code_of(keys.toggle.index).unwrap_or_default().to_string();
            let mut persist = |record: &FnPatchRecord| -> Result<(), String> {
                let file = FnFile {
                    board: board.clone(),
                    serial: serial.clone(),
                    toggle: code.clone(),
                    record: record.clone(),
                };
                let mut typing = self.load_typing().map_err(|e| Self::err_text(&e))?;
                typing.fn_rec = Some(json!(file));
                self.save_typing(&typing).map_err(|e| Self::err_text(&e))
            };
            match driver.apply_typing_keys(&keys, previous.as_ref().map(|f| &f.record), &ctx, &mut persist) {
                Ok((_, layer)) => {
                    s.fn_layer = Some(layer);
                    return Ok(Some(format!("Fn+{code}")));
                }
                Err(e) if !e.wrote() => refusal = Some(e.to_string()),
                Err(e) => {
                    // Something may have been written: the record stays and the next connect looks again.
                    if let FnPatchError::Write(DriverError::Io(_)) = &e {
                        self.link_lost(s, "HID I/O failed");
                    }
                    return Err(e.to_string());
                }
            }
        }
        Err(refusal.unwrap_or_else(|| "this keyboard has no free key for the typing toggle".into()))
    }

    /// Undo the Fn patch from its record, if one is owed to this keyboard. The record is deleted only after the
    /// board verified the undo; a key the user changed since is left alone and reported.
    fn typing_fn_restore(&self, s: &mut Session) -> Result<(), String> {
        self.typing_fn_undo(s).map_err(|e| e.message)
    }

    /// `typing_fn_restore`, saying whether it was refused because the user changed a patched key.
    fn typing_fn_undo(&self, s: &mut Session) -> Result<(), FnUndo> {
        let typing = self.load_typing().map_err(|e| Self::err_text(&e))?;
        let file = typing.fn_file()?;
        let Some(file) = file else {
            let mut g = self.tin();
            g.fn_state = FnState::Pending;
            g.toggle = None;
            g.fn_error = None;
            return Ok(());
        };
        // Offline, or another keyboard's record: it waits, as it is, for the keyboard it belongs to.
        let Some(driver) = s.drv.clone().filter(|_| Self::fn_matches(s, &file)) else {
            return Ok(());
        };
        let Some(ctx) = self.keymap_ctx(s) else { return Err("no keymap".to_string().into()) };
        match driver.restore_typing_keys(&file.record, &ctx) {
            Ok(layer) => {
                s.fn_layer = Some(layer);
                let mut typing = self.load_typing().map_err(|e| Self::err_text(&e))?;
                typing.fn_rec = None;
                self.save_typing(&typing).map_err(|e| Self::err_text(&e))?;
                let mut g = self.tin();
                g.fn_state = FnState::Pending;
                g.toggle = None;
                g.fn_error = None;
                Ok(())
            }
            Err(e) => {
                if let FnPatchError::Write(DriverError::Io(_)) = &e {
                    self.link_lost(s, "HID I/O failed");
                }
                Err(FnUndo { changed: matches!(e, FnPatchError::Changed { .. }), message: e.to_string() })
            }
        }
    }
}

/// Why the Fn patch was not undone. `changed`: a patched key holds something else now, so nothing was written.
struct FnUndo {
    changed: bool,
    message: String,
}

impl From<String> for FnUndo {
    fn from(message: String) -> Self {
        Self { changed: false, message }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{testkit::*, *};
    use super::{FnPatchError, FnPatchRecord};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use aether_device::driver::{DResult, Paint, TriggerDetail};
    use aether_device::{KeymapCtx, LightRange, MockLink, Win60};
    use std::sync::atomic::AtomicUsize;

    type Table = BTreeMap<usize, TriggerDetail>;

    #[derive(Debug, PartialEq)]
    enum Write {
        Trigger(Vec<usize>, u8, f64, Option<f64>, Option<f64>, Value),
        Paint(Paint),
        StreamStart,
        StreamStop,
        Light([i64; 3]),
        PerKey(BTreeMap<i64, [i64; 3]>),
    }

    /// The firmware's own Fn keys as the WIN 60 HE capture answered them: it owns Space, not Y or B.
    const CAPTURED_FN_STATE: [u8; 22] = [
        0x02, 0x22, 0x0e, 0x0a, 0x02, 0x02, 0x22, 0x12, 0x1e, 0x3e, 0x0e, 0x2e, 0x3e, 0x20, 0x20, 0x20, 0, 0, 0, 0,
        0, 0,
    ];

    /// The scripted keymap memory behind the Fn-layer tests.
    #[derive(Clone)]
    struct FnMem {
        base: Vec<u8>,
        fn_layer: Vec<u8>,
        /// The firmware takes Fn-layer writes but keeps its old table.
        ignore_fn_writes: bool,
    }

    type SharedMem = Arc<Mutex<FnMem>>;
    /// `typing.fn` as it was on disk at each keymap write (base or Fn layer).
    type FnWrites = Arc<Mutex<Vec<Value>>>;

    struct Board {
        keys: Mutex<Table>,
        paint: Mutex<Paint>,
        writes: Mutex<Vec<Write>>,
        missing: AtomicBool,
        unplugged: AtomicBool,
        discard_trigger_write: AtomicBool,
        reads: AtomicUsize,
        readback: bool,
        host_effects: AtomicBool,
        travel_stream: AtomicBool,
        frame: Mutex<BTreeMap<i64, [i64; 3]>>,
        settings: PathBuf,
        /// A real Win60 over a scripted link: the Fn-layer calls go to it.
        fn_drv: Option<Win60>,
    }

    fn detail(mode: u8, travel_mm: f64, rt_press_mm: f64, rt_release_mm: f64) -> TriggerDetail {
        TriggerDetail {
            mode,
            travel_mm,
            rt_press_mm,
            rt_release_mm,
        }
    }

    fn settings(path: &std::path::Path) -> Value {
        match std::fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(e) => panic!("settings read: {e}"),
        }
    }

    impl Board {
        fn present(&self) -> DResult<()> {
            if self.unplugged.load(Ordering::SeqCst) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "fake board unplugged",
                )
                .into());
            }
            Ok(())
        }
    }

    impl Driver for Board {
        fn name(&self) -> &str {
            "typing test board"
        }
        fn supports(&self, feature: &str) -> bool {
            match feature {
                "actuation_readback" => self.readback,
                "paint_readback" => true,
                "host_effects" => self.host_effects.load(Ordering::SeqCst),
                "travel_stream" => self.travel_stream.load(Ordering::SeqCst),
                "typing_keys" => self.fn_drv.is_some(),
                _ => false,
            }
        }
        fn read_trigger_detail(&self, _: &KeyMap) -> DResult<Table> {
            self.present()?;
            self.reads.fetch_add(1, Ordering::SeqCst);
            let mut table = self.keys.lock().unwrap().clone();
            if self.missing.load(Ordering::SeqCst) {
                table.pop_last();
            }
            Ok(table)
        }
        fn set_actuation(
            &self,
            indices: &[usize],
            mode: u8,
            travel: f64,
            press: Option<f64>,
            release: Option<f64>,
        ) -> DResult<()> {
            self.present()?;
            let on_disk = settings(&self.settings)["writing"]["restore"].clone();
            self.writes.lock().unwrap().push(Write::Trigger(
                indices.to_vec(),
                mode,
                travel,
                press,
                release,
                on_disk,
            ));
            if self.discard_trigger_write.swap(false, Ordering::SeqCst) {
                return Ok(());
            }
            let mut table = self.keys.lock().unwrap();
            for idx in indices {
                let t = table.get_mut(idx).unwrap();
                *t = detail(
                    mode,
                    travel,
                    press.unwrap_or(t.rt_press_mm),
                    release.unwrap_or(t.rt_release_mm),
                );
            }
            Ok(())
        }
        fn read_paint(&self) -> DResult<Paint> {
            self.present()?;
            Ok(self.paint.lock().unwrap().clone())
        }
        fn write_paint(&self, paint: &Paint) -> DResult<()> {
            self.present()?;
            self.writes
                .lock()
                .unwrap()
                .push(Write::Paint(paint.clone()));
            *self.paint.lock().unwrap() = paint.clone();
            Ok(())
        }

        fn set_lighting(&self, light: &aether_protocol::Light) -> DResult<()> {
            self.present()?;
            self.writes.lock().unwrap().push(Write::Light(light.fg));
            Ok(())
        }

        fn set_per_key_rgb(&self, colors: &BTreeMap<i64, [i64; 3]>, _: i64, _: i64) -> DResult<()> {
            self.present()?;
            self.writes.lock().unwrap().push(Write::PerKey(colors.clone()));
            Ok(())
        }

        fn begin_host_stream(&self) -> DResult<()> {
            self.present()?;
            self.writes.lock().unwrap().push(Write::StreamStart);
            Ok(())
        }

        fn stream_frame(&self, frame: &BTreeMap<i64, [i64; 3]>, _: bool) -> DResult<()> {
            self.present()?;
            self.paint.lock().unwrap().slot0.fill(0);
            *self.frame.lock().unwrap() = frame.clone();
            Ok(())
        }

        fn end_host_stream(&self) -> DResult<()> {
            self.writes.lock().unwrap().push(Write::StreamStop);
            Ok(())
        }

        fn set_calibration(&self, _on: bool, _any_key: bool) -> DResult<()> {
            self.present()
        }

        fn read_keymap_layer(&self, fn_layer: bool) -> DResult<Option<Vec<u8>>> {
            match &self.fn_drv {
                Some(d) => d.read_keymap_layer(fn_layer),
                None => Err(aether_device::DriverError::Unsupported("remap")),
            }
        }

        fn apply_typing_keys(
            &self,
            keys: &aether_device::TypingKeys,
            previous: Option<&FnPatchRecord>,
            ctx: &KeymapCtx,
            persist: &mut dyn FnMut(&FnPatchRecord) -> Result<(), String>,
        ) -> Result<(FnPatchRecord, Vec<u8>), FnPatchError> {
            self.present().map_err(FnPatchError::Write)?;
            match &self.fn_drv {
                Some(d) => d.apply_typing_keys(keys, previous, ctx, persist),
                None => Err(FnPatchError::Unsupported),
            }
        }

        fn restore_typing_keys(&self, record: &FnPatchRecord, ctx: &KeymapCtx) -> Result<Vec<u8>, FnPatchError> {
            self.present().map_err(FnPatchError::Write)?;
            match &self.fn_drv {
                Some(d) => d.restore_typing_keys(record, ctx),
                None => Err(FnPatchError::Unsupported),
            }
        }
    }

    /// A scripted Win60 keymap memory (the capture's firmware Fn keys, factory-zero tables).
    fn fn_board(settings_path: PathBuf) -> (Win60, SharedMem, FnWrites) {
        let mem: SharedMem = Arc::new(Mutex::new(FnMem {
            base: vec![0; aether_protocol::KEYMAP_TABLE_BYTES],
            fn_layer: vec![0; aether_protocol::KEYMAP_TABLE_BYTES],
            ignore_fn_writes: false,
        }));
        let log: FnWrites = Arc::default();
        let (state, seen) = (mem.clone(), log.clone());
        let link = MockLink::new(move |req| {
            let mut m = state.lock().unwrap();
            let report = |body: Vec<u8>| {
                let mut r = vec![1u8];
                r.extend(body);
                r.resize(64, 0);
                r
            };
            match (req[1], req[2]) {
                (14, _) => {
                    let mut body = vec![14, 0, 0, 0, 22];
                    body.extend(CAPTURED_FN_STATE);
                    vec![report(body)]
                }
                (24, sub @ (128 | 130)) => {
                    let table = if sub == 130 { m.fn_layer.clone() } else { m.base.clone() };
                    table
                        .chunks(56)
                        .enumerate()
                        .map(|(page, data)| {
                            let mut body = vec![24, sub, 0, page as u8, data.len() as u8];
                            body.extend_from_slice(data);
                            report(body)
                        })
                        .collect()
                }
                (24, layer @ (0 | 2)) => {
                    seen.lock().unwrap().push(settings(&settings_path)["typing"]["fn"].clone());
                    let page = ((req[3] as usize) << 8) | req[4] as usize;
                    let len = req[5] as usize;
                    let data = &req[6..6 + len];
                    if layer == 2 && m.ignore_fn_writes {
                        return vec![];
                    }
                    let table = if layer == 2 { &mut m.fn_layer } else { &mut m.base };
                    table[page * 56..page * 56 + len].copy_from_slice(data);
                    vec![]
                }
                _ => vec![],
            }
        });
        let mut d = Win60::new(Box::new(link), LightRange::default());
        d.table_read_timeout = Duration::from_millis(60);
        (d, mem, log)
    }

    /// The test hardware as a WIN 60 HE shows itself: its own USB product string on its ids.
    fn win60_hw(d: Arc<dyn Driver>) -> MockHardware {
        let mut hw = MockHardware::with_driver(d);
        hw.seen = vec![SeenDevice { vid: 0x2E3C, pid: 0xC365, product: Some("WIN 60 HE".into()) }];
        hw
    }

    /// A hook thread that is only a flag and a log.
    #[derive(Default)]
    struct FakeHost {
        active: AtomicBool,
        refuse: AtomicBool,
        /// Why, if the host knows; and how often the user was asked for the permission.
        refusal: Mutex<Option<String>>,
        asked: AtomicUsize,
        modes: Mutex<Vec<TypingMode>>,
        /// The last options the bridge handed over, and how often it did.
        options: Mutex<Option<TypingOptions>>,
        option_calls: AtomicUsize,
        /// Every `set_active` call, in order.
        active_log: Mutex<Vec<bool>>,
        /// How many board writes there were each time the hook went out.
        writes_when_out: Mutex<Vec<usize>>,
        board: Mutex<Option<Arc<Board>>>,
        /// Run once, the first time the bridge asks whether the hook is in (to put an event in that window).
        on_is_active: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        /// Every `set_shortcut` call, in order.
        shortcut_log: Mutex<Vec<bool>>,
    }

    impl TypingHost for FakeHost {
        fn set_active(&self, on: bool) {
            self.active_log.lock().unwrap().push(on);
            if on {
                self.active.store(!self.refuse.load(Ordering::SeqCst), Ordering::SeqCst);
            } else {
                let n = self.board.lock().unwrap().as_ref().map_or(0, |b| b.writes.lock().unwrap().len());
                self.writes_when_out.lock().unwrap().push(n);
                self.active.store(false, Ordering::SeqCst);
            }
        }
        fn is_active(&self) -> bool {
            let once = self.on_is_active.lock().unwrap().take();
            if let Some(once) = once {
                once();
            }
            self.active.load(Ordering::SeqCst)
        }
        fn set_mode(&self, mode: TypingMode) {
            self.modes.lock().unwrap().push(mode);
        }
        fn set_options(&self, options: TypingOptions) {
            self.option_calls.fetch_add(1, Ordering::SeqCst);
            *self.options.lock().unwrap() = Some(options);
        }
        fn set_shortcut(&self, armed: bool) {
            self.shortcut_log.lock().unwrap().push(armed);
        }
        fn refusal(&self) -> Option<String> {
            self.refusal.lock().unwrap().clone()
        }
        fn ask_permission(&self) {
            self.asked.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl FakeHost {
        /// The last options `set_options` got, if any.
        fn last_options(&self) -> Option<TypingOptions> {
            *self.options.lock().unwrap()
        }
        /// Whether the shortcut is armed as far as the bridge told the thread (false before it said anything).
        fn armed(&self) -> bool {
            self.shortcut_log.lock().unwrap().last().copied().unwrap_or(false)
        }
    }

    /// What the original-state restore asks of writing mode: off, and the Fn patch undone.
    fn off_for_restore(f: &Fixture) -> Result<(), Value> {
        let mut s = f.b.sess();
        f.b.typing_off_for_restore(&mut s)
    }

    struct Fixture {
        b: Arc<Bridge>,
        d: Arc<Board>,
        host: Arc<FakeHost>,
        mem: Option<SharedMem>,
        fn_writes: FnWrites,
        initial: Table,
        paint: Paint,
        fn_original: Vec<u8>,
    }

    impl Fixture {
        fn new(name: &str, readback: bool) -> Self {
            Self::build(name, readback, false)
        }

        /// The same board with a Win60 behind the Fn-layer calls.
        fn win60(name: &str) -> Self {
            Self::build(name, true, true)
        }

        fn build(name: &str, readback: bool, with_fn: bool) -> Self {
            Self::build_as(name, readback, with_fn, None, Some("WIN 60 HE"))
        }

        /// `slug`: the board the app starts on (None: the WIN 60 HE); `product`: the USB product string the
        /// attached keyboard reports on the WIN 60 HE's ids.
        fn build_as(name: &str, readback: bool, with_fn: bool, slug: Option<&str>, product: Option<&str>) -> Self {
            let km = match slug {
                Some(slug) => {
                    let reg = Registry::load(&root()).unwrap();
                    let path = reg.by_slug(slug).unwrap().keymap.clone();
                    KeyMap::from_json(&std::fs::read_to_string(path).unwrap()).unwrap()
                }
                None => keymap(),
            };
            let initial = km
                .indices()
                .into_iter()
                .enumerate()
                .map(|(n, i)| {
                    (
                        i,
                        if n < 2 {
                            detail(13, 0.8, 0.15, 0.25)
                        } else {
                            detail(0, 1.5, 0.01, 0.01)
                        },
                    )
                })
                .collect::<Table>();
            let paint = Paint {
                active: 1,
                slot0: vec![17; 396],
                slot1: vec![31; 396],
            };
            let dir = tmp(name);
            let settings_path = dir.join("settings.json");
            let (fn_drv, mem, fn_writes) = if with_fn {
                let (d, mem, log) = fn_board(settings_path.clone());
                (Some(d), Some(mem), log)
            } else {
                (None, None, FnWrites::default())
            };
            let fn_original = mem.as_ref().map(|m| m.lock().unwrap().fn_layer.clone()).unwrap_or_default();
            let d = Arc::new(Board {
                keys: Mutex::new(initial.clone()),
                paint: Mutex::new(paint.clone()),
                writes: Mutex::default(),
                reads: AtomicUsize::default(),
                missing: AtomicBool::default(),
                unplugged: AtomicBool::default(),
                discard_trigger_write: AtomicBool::default(),
                readback,
                host_effects: AtomicBool::default(),
                travel_stream: AtomicBool::default(),
                frame: Mutex::default(),
                settings: settings_path,
                fn_drv,
            });
            let mut hw = MockHardware::with_driver(d.clone());
            hw.seen = vec![SeenDevice { vid: 0x2E3C, pid: 0xC365, product: product.map(str::to_string) }];
            let b = Arc::new(Bridge::new(
                Registry::load(&root()).unwrap(),
                Settings::new(dir.clone()),
                dir,
                Box::new(hw),
                slug.map(str::to_string),
            ));
            let host = Arc::new(FakeHost::default());
            *host.board.lock().unwrap() = Some(d.clone());
            b.set_typing_host(host.clone());
            std::fs::write(
                &d.settings,
                br#"{"profiles":[{"id":"p1","actuation":1.3}],"activeProfile":"p1"}"#,
            )
            .unwrap();
            assert_eq!(b.call("connect", &[])["ok"], true);
            Self {
                b,
                d,
                host,
                mem,
                fn_writes,
                initial,
                paint,
                fn_original,
            }
        }

        /// Another app instance on the same board and settings folder (a restart, a crash recovery).
        fn restart(&self, hw: MockHardware) -> (Arc<Bridge>, Arc<FakeHost>) {
            let b = Arc::new(Bridge::new(
                Registry::load(&root()).unwrap(),
                Settings::new(self.b.udd.clone()),
                self.b.udd.clone(),
                Box::new(hw),
                None,
            ));
            let host = Arc::new(FakeHost::default());
            *host.board.lock().unwrap() = Some(self.d.clone());
            b.set_typing_host(host.clone());
            (b, host)
        }

        fn call(&self, method: &str, arg: Value) -> Value {
            self.b.call(method, &[arg])
        }
        fn set(&self, patch: Value) -> Value {
            self.call("typing_set", patch)
        }
        fn status(&self) -> Value {
            self.b.call("typing_status", &[])
        }
        /// Turn the feature on (mode starts in ghost text).
        fn enable(&self) -> Value {
            self.set(json!({"enabled": true}))
        }
        fn disable(&self) -> Value {
            self.set(json!({"enabled": false}))
        }
        /// Switch writing mode off, through the same patch the old "mode off" meant.
        fn off(&self) {
            assert_eq!(self.set(json!({"mode": "off"}))["ok"], true);
        }
        /// "Look again": any event that makes the bridge reconcile.
        fn resync(&self) {
            self.b.typing_event(TypingEvent::Game);
        }
        fn keys(&self) -> Table {
            self.d.keys.lock().unwrap().clone()
        }
        fn saved(&self) -> Value {
            settings(&self.d.settings)
        }
        fn record(&self) -> Value {
            self.saved()["writing"]["restore"].clone()
        }
        fn fn_record(&self) -> Value {
            self.saved()["typing"]["fn"].clone()
        }
        fn count(&self) -> usize {
            self.d.writes.lock().unwrap().len()
        }
        fn fn_layer(&self) -> Vec<u8> {
            self.mem.as_ref().unwrap().lock().unwrap().fn_layer.clone()
        }
        fn unchanged(&self) {
            assert_eq!(self.keys(), self.initial);
            assert_eq!(self.count(), 0);
            assert!(self.record().is_null());
        }
        fn restored(&self) {
            assert_eq!(self.keys(), self.initial);
            assert!(self.record().is_null());
            assert_eq!(*self.d.paint.lock().unwrap(), self.paint);
            assert!(self
                .d
                .writes
                .lock()
                .unwrap()
                .iter()
                .any(|w| matches!(w, Write::Trigger(..))));
        }
        /// A hand edit of the settings file, as the owner (or a crash) leaves it.
        /// The settings file becomes unparseable (a half-written or damaged file); returns what to put back.
        fn break_settings(&self) -> String {
            let original = std::fs::read_to_string(&self.d.settings).unwrap();
            std::fs::write(&self.d.settings, "{ not json").unwrap();
            original
        }
        fn fix_settings(&self, original: &str) {
            std::fs::write(&self.d.settings, original).unwrap();
        }
        fn edit(&self, change: impl FnOnce(&mut Value)) -> Value {
            let mut saved = self.saved();
            change(&mut saved);
            std::fs::write(&self.d.settings, saved.to_string()).unwrap();
            saved
        }
    }

    // ---- the actuation guarantees carried over from the Writing tab ----

    #[test]
    fn enable_saves_every_key_then_writes_only_the_ones_that_differ() {
        let f = Fixture::new("typing-enter", true);
        f.edit(|s| s["writing"] = json!({"actuationMm": 1.5}));
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["actuation"], "applied");
        let record = f.record();
        let mut expected = f.initial.clone();
        let changed: Vec<_> = expected
            .iter_mut()
            .filter_map(|(&idx, t)| {
                if t.mode == 0 {
                    return None;
                }
                t.mode = 0;
                t.travel_mm = 1.5;
                Some(idx)
            })
            .collect();
        assert_eq!(f.keys(), expected);
        for (&idx, t) in &f.initial {
            assert_eq!(
                record["keys"][idx.to_string()],
                json!([t.mode, t.travel_mm, t.rt_press_mm, t.rt_release_mm])
            );
        }
        // The record was on disk when the first key was written.
        assert_eq!(
            *f.d.writes.lock().unwrap(),
            [Write::Trigger(changed, 0, 1.5, None, None, record)]
        );
        assert!(f.host.is_active());
    }

    #[test]
    fn switching_off_restores_each_key_exactly_including_rt_pairs_and_paint_and_drops_the_record() {
        let f = Fixture::new("typing-off", true);
        assert_eq!(f.enable()["ok"], true);
        f.d.paint.lock().unwrap().slot0.fill(2);
        f.off();
        f.restored();
        assert_eq!(f.status()["actuation"], "off");
        assert!(f
            .d
            .writes
            .lock()
            .unwrap()
            .iter()
            .any(|w| matches!(w, Write::Trigger(_, 13, 0.8, Some(0.15), Some(0.25), _))));
        // Off is off: the hook is out too (there is no third mode that keeps it in).
        assert!(!f.host.is_active());
        assert_eq!(f.status()["enabled"], false);
        // On again takes the board again.
        assert_eq!(f.enable()["ok"], true);
        assert_ne!(f.keys(), f.initial);
        assert!(!f.record().is_null());
    }

    #[test]
    fn switching_off_puts_the_board_back_at_once_with_no_flash_to_wait_for() {
        let f = Fixture::new("typing-off-at-once", true);
        assert_eq!(f.enable()["ok"], true);
        assert_ne!(f.keys(), f.initial);
        assert_eq!(f.disable()["ok"], true);
        f.restored();
        assert!(f.b.typing_deadline().is_none(), "nothing is waiting for a flash or a game");
        // A late colour plan from the thread, or a tick, changes nothing.
        f.b.typing_event(TypingEvent::Lights(vec![("A", [255, 0, 0])]));
        f.b.typing_event(TypingEvent::Tick);
        f.restored();
        assert!(f.b.typing_layer().is_none());
    }

    #[test]
    fn choosing_the_other_suggestion_mode_keeps_the_board_and_the_hook_and_saves_the_choice() {
        let f = Fixture::new("typing-choice-keeps-board", true);
        assert_eq!(f.enable()["ok"], true);
        let (typing_keys, record, writes) = (f.keys(), f.record(), f.count());
        assert_eq!(f.set(json!({"mode": "tab"}))["ok"], true);
        assert_eq!(f.saved()["typing"]["mode"], "tab");
        assert_eq!(f.status()["mode"], "tab");
        assert_eq!(f.host.modes.lock().unwrap().last(), Some(&TypingMode::TabOnly));
        assert_eq!((f.keys(), f.record(), f.count()), (typing_keys, record, writes));
        assert!(f.host.is_active());
        assert_eq!(*f.host.active_log.lock().unwrap(), [true]);
        assert!(f.b.typing_deadline().is_none());
    }

    #[test]
    fn a_restore_write_that_does_not_stick_keeps_the_record() {
        let f = Fixture::new("typing-restore-lost", true);
        assert_eq!(f.enable()["ok"], true);
        let record = f.record();
        f.d.discard_trigger_write.store(true, Ordering::SeqCst);
        assert_eq!(f.disable()["ok"], false);
        assert_eq!(f.record(), record);
        assert_ne!(f.keys(), f.initial);
        assert_eq!(f.disable()["ok"], true);
        f.restored();
    }

    #[test]
    fn rapid_trigger_writes_mode_12_with_0_30_and_disable_restores_all_four_values() {
        let f = Fixture::new("typing-rapid-trigger", true);
        f.edit(|s| s["writing"] = json!({"rapidTrigger": true}));
        assert_eq!(f.enable()["ok"], true);
        assert!(f.keys().values().all(|t| *t == detail(12, 2.0, 0.30, 0.30)));
        assert!(f
            .d
            .writes
            .lock()
            .unwrap()
            .iter()
            .any(|w| { matches!(w, Write::Trigger(_, 12, 2.0, Some(0.30), Some(0.30), _)) }));
        assert_eq!(f.disable()["ok"], true);
        f.restored();
        assert!(f
            .d
            .writes
            .lock()
            .unwrap()
            .iter()
            .any(|w| { matches!(w, Write::Trigger(_, 0, 1.5, Some(0.01), Some(0.01), _)) }));
    }

    #[test]
    fn leaving_gives_the_restored_actuation_back_to_key_statistics() {
        let f = Fixture::new("typing-restore-telemetry", true);
        f.d.travel_stream.store(true, Ordering::SeqCst);
        let telemetry = f.b.tel.as_ref().unwrap();
        assert_eq!(f.call("verify_actuation", json!([]))["ok"], true);
        let before = telemetry.actuation();
        assert_eq!(before.len(), f.initial.len());
        assert_eq!(f.enable()["ok"], true);
        assert!(telemetry.actuation().is_empty());
        assert_eq!(f.disable()["ok"], true);
        assert_eq!(telemetry.actuation(), before);
    }

    #[test]
    fn connect_works_when_writing_prefs_do_not_parse_and_no_restore_is_owed() {
        let f = Fixture::new("typing-malformed-prefs", true);
        assert_eq!(f.b.call("disconnect", &[])["ok"], true);
        let saved = f.edit(|s| s["writing"] = json!({"rapidTrigger": "yes"}));
        assert_eq!(f.b.call("connect", &[])["ok"], true);
        let status = f.status();
        assert!(
            status["error"].as_str().is_some_and(|r| r.contains("invalid")),
            "{status}"
        );
        assert_eq!(f.saved(), saved);
        f.unchanged();
    }

    #[test]
    fn a_retried_restore_does_not_rewrite_paint_that_already_matches() {
        let f = Fixture::new("typing-retry-paint", true);
        assert_eq!(f.enable()["ok"], true);
        let record = f.record();
        f.d.paint.lock().unwrap().slot0.fill(3);
        let block = f.b.udd.join(format!("settings.json.{}.tmp", std::process::id()));
        std::fs::create_dir(&block).unwrap();
        // Switching off: the board is restored, but neither the record nor the flag can be saved.
        assert_eq!(f.disable()["ok"], false);
        assert_eq!(f.record(), record);
        assert_eq!(*f.d.paint.lock().unwrap(), f.paint);
        assert!(f.status()["error"].is_string());
        let count = f.count();
        std::fs::remove_dir(&block).unwrap();
        // Retried (by the user, once settings can be saved): the paint that already matches is not written again.
        assert_eq!(f.disable()["ok"], true);
        assert_eq!(f.count(), count);
        f.restored();
        assert!(f.status()["error"].is_null());
    }

    #[test]
    fn enabling_twice_keeps_the_first_snapshot() {
        let f = Fixture::new("typing-twice", true);
        assert_eq!(f.enable()["ok"], true);
        let (keys, count, record) = (f.keys(), f.count(), f.record());
        assert_ne!(keys, f.initial);
        assert_eq!(f.enable()["ok"], true);
        assert_eq!((f.keys(), f.count(), f.record()), (keys, count, record));
        f.disable();
        f.restored();
    }

    #[test]
    fn a_record_left_by_a_crash_is_restored_on_connect_before_a_new_snapshot() {
        let f = Fixture::new("typing-crash", true);
        assert_eq!(f.enable()["ok"], true);
        let record = f.record();
        // The feature is off by the time the app is back: the owed restore still happens, and nothing else does.
        f.edit(|s| s["typing"]["enabled"] = json!(false));
        let (b, _host) = f.restart(win60_hw(f.d.clone()));
        assert_eq!(b.call("connect", &[])["ok"], true);
        f.restored();
        assert_eq!(b.call("typing_set", &[json!({"enabled": true})])["ok"], true);
        assert_eq!(f.record(), record);
        assert_ne!(f.keys(), f.initial);
    }

    #[test]
    fn a_crash_with_the_feature_still_on_snapshots_the_users_values_not_the_typing_ones() {
        let f = Fixture::new("typing-crash-on", true);
        assert_eq!(f.enable()["ok"], true);
        let record = f.record();
        let (b, host) = f.restart(win60_hw(f.d.clone()));
        assert_eq!(b.call("connect", &[])["ok"], true);
        // Restored first, then entered again: the new record holds the same user values.
        assert_eq!(f.record(), record);
        assert_ne!(f.keys(), f.initial);
        assert!(host.is_active());
        let _ = b.call("typing_set", &[json!({"enabled": false})]);
        f.restored();
    }

    #[test]
    fn unplugged_leave_keeps_the_record_and_reconnect_restores_it() {
        let f = Fixture::new("typing-unplug", true);
        assert_eq!(f.enable()["ok"], true);
        let (keys, count, record) = (f.keys(), f.count(), f.record());
        f.d.unplugged.store(true, Ordering::SeqCst);
        // Off while the board cannot be reached: the hook is out, the restore is owed.
        assert_eq!(f.disable()["ok"], false);
        assert_eq!((f.keys(), f.count(), f.record()), (keys, count, record));
        f.d.unplugged.store(false, Ordering::SeqCst);
        assert_eq!(f.b.call("connect", &[])["ok"], true);
        f.restored();
    }

    #[test]
    fn a_restore_with_a_serial_waits_for_that_keyboard() {
        let f = Fixture::new("typing-serial", true);
        assert_eq!(f.enable()["ok"], true);
        let settings = f.edit(|s| {
            s["writing"]["restore"]["serial"] = json!("original-keyboard");
            s["typing"]["enabled"] = json!(false);
        });
        let (keys, count) = (f.keys(), f.count());
        let (without_serial, _) = f.restart(win60_hw(f.d.clone()));
        assert_eq!(without_serial.call("connect", &[])["ok"], true);
        assert_eq!(f.count(), count);
        assert_eq!(f.keys(), keys);
        assert_eq!(f.saved(), settings);

        for serial in ["different-keyboard", "original-keyboard"] {
            let mut hw = win60_hw(f.d.clone());
            hw.serial = Some(serial.into());
            let (reconnect, _) = f.restart(hw);
            assert_eq!(reconnect.call("connect", &[])["ok"], true);
            if serial == "different-keyboard" {
                assert_eq!((f.keys(), f.count(), f.saved()), (keys.clone(), count, settings.clone()));
            } else {
                f.restored();
                assert_eq!(reconnect.call("typing_set", &[json!({"enabled": true})])["ok"], true);
                assert_eq!(f.record()["serial"], "original-keyboard");
                assert_eq!(reconnect.call("typing_set", &[json!({"enabled": false})])["ok"], true);
                f.restored();
            }
        }
    }

    #[test]
    fn a_record_for_another_board_is_not_written_to_this_one() {
        let f = Fixture::new("typing-other", true);
        assert_eq!(f.enable()["ok"], true);
        let saved = f.edit(|s| s["writing"]["restore"]["board"] = json!("another-board"));
        let (keys, count) = (f.keys(), f.count());
        let (b, _) = f.restart(win60_hw(f.d.clone()));
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert_eq!(b.call("typing_status", &[])["actuation"], "off");
        assert!(b.call("typing_status", &[])["error"].is_string());
        assert_eq!((f.keys(), f.count(), f.saved()), (keys, count, saved));
    }

    #[test]
    fn a_settings_save_failure_writes_nothing_to_the_board() {
        let f = Fixture::new("typing-save-error", true);
        let saved = f.saved();
        let block = f.b.udd.join(format!("settings.json.{}.tmp", std::process::id()));
        std::fs::create_dir(&block).unwrap();
        let r = f.set(json!({"enabled": true}));
        assert_eq!(r["ok"], false);
        assert!(r["error"].as_str().is_some_and(|e| e.contains("save")), "{r}");
        assert!(!f.host.is_active());
        f.unchanged();
        assert_eq!(f.saved(), saved);
    }

    #[test]
    fn a_record_that_cannot_be_saved_writes_nothing_to_the_board() {
        let f = Fixture::new("typing-record-error", true);
        assert_eq!(f.enable()["ok"], true);
        // The board goes back (as for any user operation) while writing mode stays on.
        {
            let mut s = f.b.sess();
            f.b.typing_restore_board(&mut s).unwrap();
        }
        f.restored();
        let writes = f.count();
        let block = f.b.udd.join(format!("settings.json.{}.tmp", std::process::id()));
        std::fs::create_dir(&block).unwrap();
        // Looking again, the snapshot cannot be saved: nothing is written to the keys.
        f.resync();
        assert_eq!(f.count(), writes);
        assert_eq!(f.keys(), f.initial);
        assert!(f.status()["error"].as_str().is_some_and(|e| e.contains("save")));
    }

    #[test]
    fn an_incomplete_read_back_leaves_actuation_alone() {
        let f = Fixture::new("typing-partial", true);
        f.d.missing.store(true, Ordering::SeqCst);
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["actuation"], "unavailable");
        assert_eq!(f.keys(), f.initial);
        assert_eq!(f.count(), 0);
        assert!(f.record()["keys"].as_object().unwrap().is_empty());
    }

    #[test]
    fn a_board_without_read_back_turns_on_without_actuation() {
        let f = Fixture::new("typing-unsupported", false);
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["actuation"], "unavailable");
        assert_eq!(f.keys(), f.initial);
        assert_eq!(f.count(), 0);
        assert!(f.record()["keys"].as_object().unwrap().is_empty());
    }

    #[test]
    fn a_profile_apply_while_typing_restores_first_then_applies_then_the_mode_returns() {
        let f = Fixture::new("typing-profile", true);
        assert_eq!(f.enable()["ok"], true);
        f.d.paint.lock().unwrap().slot0.fill(2);
        let n = f.count();
        assert_eq!(f.call("apply_profile_to_board", json!({"actuation": 1.1}))["ok"], true);
        let user = f
            .initial
            .iter()
            .map(|(&idx, t)| (idx, detail(0, 1.1, t.rt_press_mm, t.rt_release_mm)))
            .collect::<Table>();
        {
            let log = f.d.writes.lock().unwrap();
            assert!(matches!(
                log[n..],
                [
                    Write::Trigger(..),
                    Write::Trigger(..),
                    Write::Paint(_),
                    Write::Trigger(_, 0, 1.1, None, None, Value::Null),
                    Write::Trigger(_, 0, 2.0, None, None, Value::Object(_)),
                ]
            ));
        }
        // The snapshot the mode took after the profile holds the profile's values, and the page still sees them.
        for (idx, t) in &user {
            assert_eq!(f.record()["keys"][idx.to_string()][1], t.travel_mm);
        }
        assert!(f.keys().values().all(|t| t.travel_mm == 2.0));
        assert_eq!(f.disable()["ok"], true);
        assert_eq!(f.keys(), user);
        assert!(f.record().is_null());
    }

    #[test]
    fn a_running_game_keeps_the_hook_out_and_the_board_alone_and_its_end_brings_both_back() {
        use aether_games::service::ServiceOptions;
        let f = Fixture::new("typing-game", true);
        let running = Arc::new(AtomicBool::new(true));
        let flag = running.clone();
        let service = f
            .b
            .install_games(ServiceOptions {
                platform: Some("win32".into()),
                scanner: Some(Arc::new(move |_| {
                    if flag.load(Ordering::SeqCst) {
                        (["101".to_string()].into_iter().collect(), Some("101".into()))
                    } else {
                        (Default::default(), None)
                    }
                })),
                ..Default::default()
            })
            .unwrap();
        service.tick();
        assert_eq!(f.b.call("set_games_auto_switch", &[json!(false)])["ok"], true);
        // Enabled while a game runs: saved, but the hook stays out and the board is not touched.
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["gamePaused"], true);
        assert_eq!(f.status()["enabled"], true);
        assert!(!f.host.is_active());
        f.unchanged();
        // The game ends.
        running.store(false, Ordering::SeqCst);
        service.tick();
        f.resync();
        assert!(f.host.is_active());
        assert_eq!(f.status()["gamePaused"], false);
        assert_eq!(f.status()["mode"], "ghost");
        assert_ne!(f.keys(), f.initial);
        // A game starts again: the hook comes out first, then the board goes back.
        running.store(true, Ordering::SeqCst);
        service.tick();
        let writes = f.count();
        f.resync();
        assert!(!f.host.is_active());
        assert_eq!(f.host.writes_when_out.lock().unwrap().last(), Some(&writes));
        f.restored();
    }

    #[test]
    fn the_hook_returns_when_the_game_is_gone_even_while_the_profile_switch_is_still_debouncing() {
        use aether_games::detectable::{Clock, DetectableStore, Fetcher};
        use aether_games::service::ServiceOptions;
        let f = Fixture::new("typing-game-debounce", true);
        let running = Arc::new(AtomicBool::new(true));
        let clock = Arc::new(Mutex::new(1000.0f64));
        let (flag, now) = (running.clone(), clock.clone());
        let service = f
            .b
            .install_games(ServiceOptions {
                platform: Some("win32".into()),
                scanner: Some(Arc::new(move |_| {
                    if flag.load(Ordering::SeqCst) {
                        (["101".to_string()].into_iter().collect(), Some("101".into()))
                    } else {
                        (Default::default(), None)
                    }
                })),
                clock: Some(Arc::new(move || *now.lock().unwrap())),
                store: Some({
                    let fetch: Fetcher = Arc::new(|_, _| {
                        Ok(br#"[{"id":"101","name":"Test Game","executables":[{"os":"win32","name":"testgame.exe"}]}]"#.to_vec())
                    });
                    let fixed: Clock = Arc::new(|| 1_000_000.0);
                    Arc::new(DetectableStore::new(f.b.udd.join("games"), Some(fetch), Some(fixed)))
                }),
                programs: Some(Arc::new(|_| {
                    vec![aether_games::procs::Program { exe: "testgame.exe".into(), name: "Test Game".into(),
                                                        game_id: Some("101".into()) }]
                })),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(f.b.call("refresh_detectable", &[])["ok"], true);
        assert_eq!(f.b.call("set_game_profile", &[json!("101"), json!("p1")])["ok"], true);
        assert_eq!(f.b.call("set_games_auto_switch", &[json!(true)])["ok"], true);
        f.b.call("games_sync", &[json!({"activeProfile": "p1", "profiles": [{"id": "p1"}], "handledSeq": 0})]);
        assert_eq!(f.enable()["ok"], true);
        for _ in 0..3 {
            service.tick();
            *clock.lock().unwrap() += 10.0;
        }
        assert!(!f.b.call("games_status", &[])["active"].is_null(), "the switcher should hold the game");
        f.resync();
        assert!(!f.host.is_active());
        // The game closes: `detected` empties at once, `active` only after the revert debounce.
        running.store(false, Ordering::SeqCst);
        service.tick();
        let status = f.b.call("games_status", &[]);
        assert!(!status["active"].is_null(), "{status}");
        assert!(status["detected"].as_array().unwrap().is_empty());
        // Nothing announces that: the pump's re-check while paused notices.
        assert!(f.b.typing_deadline().is_some());
        f.b.typing_event(TypingEvent::Tick);
        assert!(f.host.is_active());
        assert_ne!(f.keys(), f.initial);
    }

    #[test]
    fn a_game_event_takes_the_hook_out_without_waiting_for_the_session_lock() {
        use aether_games::service::ServiceOptions;
        let f = Fixture::new("typing-game-first", true);
        let running = Arc::new(AtomicBool::new(false));
        let flag = running.clone();
        let service = f
            .b
            .install_games(ServiceOptions {
                platform: Some("win32".into()),
                scanner: Some(Arc::new(move |_| {
                    if flag.load(Ordering::SeqCst) {
                        (["101".to_string()].into_iter().collect(), Some("101".into()))
                    } else {
                        (Default::default(), None)
                    }
                })),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(f.enable()["ok"], true);
        assert!(f.host.is_active());
        running.store(true, Ordering::SeqCst);
        service.tick();
        // Somebody holds the session (a long HID read): the hook must still come out.
        let held = f.b.sess();
        let b = f.b.clone();
        let worker = std::thread::spawn(move || b.typing_event(TypingEvent::Game));
        let deadline = Instant::now() + Duration::from_secs(3);
        while f.host.active.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "the hook stayed in while the session was busy");
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(held);
        worker.join().unwrap();
        f.restored();
    }

    #[test]
    fn the_bridge_and_the_hook_thread_agree_on_the_saved_choice() {
        let f = Fixture::new("typing-mode-agree", true);
        f.host.refuse.store(true, Ordering::SeqCst);
        // Enabling says the choice (ghost text, never chosen) to the thread even though the hook is refused.
        assert_eq!(f.enable()["ok"], false);
        assert_eq!(f.host.modes.lock().unwrap().last(), Some(&TypingMode::Ghost));
        f.host.refuse.store(false, Ordering::SeqCst);
        assert_eq!(f.enable()["ok"], true);
        // The choice is made with writing mode off, and the thread is told whether or not the hook is in.
        f.off();
        f.host.modes.lock().unwrap().clear();
        assert_eq!(f.set(json!({"mode": "tab"}))["ok"], true);
        assert_eq!(f.host.modes.lock().unwrap().last(), Some(&TypingMode::TabOnly));
        // Off and on again: the thread has it before the hook goes in, and the status says it.
        f.host.modes.lock().unwrap().clear();
        let r = f.enable();
        assert_eq!(r["mode"], "tab");
        assert_eq!(f.host.modes.lock().unwrap().last(), Some(&TypingMode::TabOnly));
        assert!(f.host.is_active());
    }

    #[test]
    fn quitting_in_the_middle_of_a_sync_keeps_the_hook_out() {
        let f = Fixture::new("typing-quit-race", true);
        let b = f.b.clone();
        *f.host.on_is_active.lock().unwrap() = Some(Box::new(move || b.typing_shutdown()));
        // The first look at the hook finds quitting under way: nothing may put the hook in or touch the board.
        let r = f.set(json!({"enabled": true}));
        assert!(!f.host.active.load(Ordering::SeqCst), "{r}");
        assert_eq!(f.keys(), f.initial);
        assert_eq!(f.count(), 0);
        f.resync();
        assert!(!f.host.active.load(Ordering::SeqCst));
    }

    #[test]
    fn verify_actuation_reads_the_board_when_typing_changed_no_key() {
        let f = Fixture::new("typing-verify-unavailable", true);
        f.d.missing.store(true, Ordering::SeqCst);
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["actuation"], "unavailable");
        f.d.missing.store(false, Ordering::SeqCst);
        let before = f.d.reads.load(Ordering::SeqCst);
        let r = f.call("verify_actuation", json!([]));
        assert_eq!(r["ok"], true);
        assert_eq!(r["actuation_mm"].as_object().unwrap().len(), f.initial.len());
        assert_eq!(f.d.reads.load(Ordering::SeqCst), before + 1);
        assert_eq!(f.keys(), f.initial);
        assert_eq!(f.count(), 0);
    }

    #[test]
    fn verify_actuation_while_typing_reports_the_users_values() {
        let f = Fixture::new("typing-verify", true);
        assert_eq!(f.enable()["ok"], true);
        let (keys, count, record) = (f.keys(), f.count(), f.record());
        let reads = f.d.reads.load(Ordering::SeqCst);
        let r = f.call("verify_actuation", json!([]));
        let km = keymap();
        for (&idx, t) in &f.initial {
            let code = km.code_of(idx).unwrap();
            assert_eq!(r["actuation_mm"][code], t.travel_mm);
            assert_eq!(r["trigger"][code]["rt_press_mm"], t.rt_press_mm);
        }
        assert_eq!(f.d.reads.load(Ordering::SeqCst), reads);
        assert_eq!((f.keys(), f.count(), f.record()), (keys, count, record));
    }

    #[test]
    fn typing_never_changes_profiles_or_active_profile_and_the_page_cannot_flip_the_switch() {
        let f = Fixture::new("typing-isolation", true);
        let original = f.saved();
        assert_eq!(f.enable()["ok"], true);
        let record = f.record();
        assert_eq!(
            f.call("save_settings", json!({"writing": {"actuationMm": 0.5}, "typing": {"enabled": false}}))["ok"],
            true
        );
        assert_eq!(f.record(), record);
        assert_eq!(f.saved()["typing"]["enabled"], true);
        assert!(f.keys().values().all(|t| t.travel_mm == 2.0));
        assert_eq!(f.disable()["ok"], true);
        f.restored();
        let saved = f.saved();
        assert_eq!(saved["activeProfile"], original["activeProfile"]);
        assert_eq!(saved["profiles"], original["profiles"]);
    }

    #[test]
    fn calibration_takes_the_board_as_the_user_left_it_and_the_mode_returns_after() {
        let f = Fixture::new("typing-calibrate", true);
        assert_eq!(f.enable()["ok"], true);
        f.b.call("calibrate", &[json!(true), json!(false)]);
        // While calibrating the board is the user's, and the mode does not come back in the middle of it.
        f.restored();
        assert!(f.b.sess().calibrating);
        f.resync();
        assert_eq!(f.keys(), f.initial);
        f.b.call("calibrate", &[json!(false), json!(false)]);
        assert_ne!(f.keys(), f.initial);
        assert!(!f.record().is_null());
        assert_eq!(f.status()["actuation"], "applied");
    }

    #[test]
    fn a_disable_whose_save_fails_still_takes_the_hook_out_and_restores_and_it_stays_out() {
        let f = Fixture::new("typing-disable-save-fails", true);
        assert_eq!(f.enable()["ok"], true);
        assert!(f.host.is_active());
        let block = f.b.udd.join(format!("settings.json.{}.tmp", std::process::id()));
        std::fs::create_dir(&block).unwrap();
        let r = f.disable();
        assert_eq!(r["ok"], false);
        assert!(r["error"].as_str().is_some_and(|e| e.contains("save")), "{r}");
        // The hook is out and the keys are back, though nothing could be written to settings.
        assert!(!f.host.is_active());
        assert_eq!(f.keys(), f.initial);
        assert_eq!(f.status()["enabled"], false);
        assert_eq!(f.saved()["typing"]["enabled"], true);
        // Nothing that looks again (a game ending, a connect) may bring it back in this run.
        f.resync();
        f.b.typing_event(TypingEvent::Tick);
        assert!(!f.host.is_active());
        assert_eq!(f.keys(), f.initial);
        // Once settings can be written again the retry finishes the job.
        std::fs::remove_dir(&block).unwrap();
        assert_eq!(f.disable()["ok"], true);
        assert_eq!(f.saved()["typing"]["enabled"], false);
        f.restored();
        // And the user can turn it on again.
        assert_eq!(f.enable()["ok"], true);
        assert!(f.host.is_active());
    }

    #[test]
    fn a_tray_command_that_fails_is_kept_for_the_status() {
        let f = Fixture::new("typing-tray-error", true);
        let block = f.b.udd.join(format!("settings.json.{}.tmp", std::process::id()));
        std::fs::create_dir(&block).unwrap();
        f.b.typing_event(TypingEvent::Set(json!({"enabled": true})));
        let status = f.status();
        assert_eq!(status["enabled"], false);
        assert!(status["error"].as_str().is_some_and(|e| e.contains("save")), "{status}");
        assert!(!f.host.is_active());
        std::fs::remove_dir(&block).unwrap();
    }

    #[test]
    fn disconnect_restores_before_closing() {
        let f = Fixture::new("typing-disconnect", true);
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.b.call("disconnect", &[])["ok"], true);
        assert!(!f.b.is_connected());
        f.restored();
        // The feature itself stays on: the hook stays in.
        assert_eq!(f.saved()["typing"]["enabled"], true);
        assert!(f.host.is_active());
    }

    // ---- the switch, the status and the hook ----

    #[test]
    fn the_feature_is_off_until_it_is_enabled() {
        let f = Fixture::new("typing-default-off", true);
        let status = f.status();
        assert_eq!(status["ok"], true);
        assert_eq!(status["supported"], true);
        assert_eq!(status["enabled"], false);
        assert_eq!(status["mode"], "ghost");
        assert_eq!(status["hookActive"], false);
        assert_eq!(status["fnKeys"], "off");
        assert!(status["toggleKey"].is_null());
        assert!(!f.host.is_active());
        f.unchanged();
        // The suggestion choice works with writing mode off: it is saved, and nothing else happens.
        let r = f.set(json!({"mode": "tab"}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["mode"], "tab");
        assert_eq!(r["enabled"], false);
        assert_eq!(f.saved()["typing"]["mode"], "tab");
        assert!(!f.host.is_active());
        f.unchanged();
        // Bad input is refused.
        assert_eq!(f.set(json!({"mode": "loud"}))["ok"], false);
        assert_eq!(f.set(json!({"mode": 3}))["ok"], false);
        assert_eq!(f.set(json!({"enabled": "yes"}))["ok"], false);
        assert_eq!(f.set(json!("on"))["ok"], false);
        // "off" is the old name of the switch being off; it cannot be asked together with on.
        assert_eq!(f.set(json!({"mode": "off", "enabled": true}))["ok"], false);
        assert_eq!(f.status()["mode"], "tab");
    }

    #[test]
    fn enabling_installs_the_hook_with_the_saved_choice_and_disabling_takes_it_out() {
        let f = Fixture::new("typing-switch", true);
        let r = f.enable();
        assert_eq!(r["ok"], true);
        assert_eq!(r["enabled"], true);
        assert_eq!(r["mode"], "ghost");
        assert_eq!(r["hookActive"], true);
        assert_eq!(f.saved()["typing"]["enabled"], true);
        assert_eq!(f.set(json!({"mode": "tab"}))["mode"], "tab");
        assert_eq!(*f.host.modes.lock().unwrap().last().unwrap(), TypingMode::TabOnly);
        let r = f.disable();
        assert_eq!(r["ok"], true);
        assert_eq!(r["enabled"], false);
        assert_eq!(r["hookActive"], false);
        assert_eq!(f.saved()["typing"]["enabled"], false);
        // The choice is not reset: off and on again starts with it.
        assert_eq!(r["mode"], "tab");
        assert_eq!(f.enable()["mode"], "tab");
        assert_eq!(*f.host.modes.lock().unwrap().last().unwrap(), TypingMode::TabOnly);
    }

    #[test]
    fn a_hook_windows_refuses_leaves_the_feature_off_and_says_why() {
        let f = Fixture::new("typing-refused", true);
        f.host.refuse.store(true, Ordering::SeqCst);
        let r = f.enable();
        assert_eq!(r["ok"], false);
        assert!(r["error"].as_str().unwrap().contains("hook"), "{r}");
        assert_eq!(r["enabled"], false);
        assert_eq!(f.saved()["typing"]["enabled"], false);
        f.unchanged();
    }

    #[test]
    fn a_missing_permission_is_asked_for_once_per_switch_on_and_never_at_start() {
        let f = Fixture::new("typing-permission", true);
        f.host.refuse.store(true, Ordering::SeqCst);
        *f.host.refusal.lock().unwrap() = Some("Allow Aether HE".into());
        for asked in 1..=2 {
            let r = f.enable();
            assert_eq!((&r["ok"], &r["enabled"], &r["error"]), (&json!(false), &json!(false), &json!("Allow Aether HE")));
            assert_eq!(f.host.asked.load(Ordering::SeqCst), asked);
        }
        f.unchanged();
        // Allowed, on, and then the app starts again without the permission: it says why, and asks nothing.
        f.host.refuse.store(false, Ordering::SeqCst);
        assert_eq!(f.enable()["ok"], true);
        f.host.active.store(false, Ordering::SeqCst);
        f.host.refuse.store(true, Ordering::SeqCst);
        f.b.typing_start();
        assert_eq!(f.host.asked.load(Ordering::SeqCst), 2);
        assert_eq!(f.b.call("typing_status", &[])["error"], "Allow Aether HE");
        assert_eq!(f.saved()["typing"]["enabled"], true);
    }

    #[test]
    fn a_permission_withdrawn_switches_writing_mode_off_and_puts_the_board_back() {
        let f = Fixture::new("typing-withdrawn", true);
        assert_eq!(f.enable()["ok"], true);
        // The thread has already taken the hook out.
        f.host.active.store(false, Ordering::SeqCst);
        f.host.refuse.store(true, Ordering::SeqCst);
        *f.host.refusal.lock().unwrap() = Some("Allow Aether HE".into());
        f.b.typing_event(TypingEvent::HookLost);
        f.restored();
        let r = f.b.call("typing_status", &[]);
        assert_eq!((&r["enabled"], &r["error"]), (&json!(false), &json!("Allow Aether HE")));
        assert_eq!(f.host.asked.load(Ordering::SeqCst), 0);
        // Told late, after the user has it on again: nothing happens.
        f.host.refuse.store(false, Ordering::SeqCst);
        assert_eq!(f.enable()["ok"], true);
        f.b.typing_event(TypingEvent::HookLost);
        assert_eq!(f.b.call("typing_status", &[])["enabled"], true);
    }

    #[test]
    fn without_a_hook_thread_the_methods_say_so() {
        let dir = tmp("typing-no-host");
        let b = Bridge::new(
            Registry::load(&root()).unwrap(),
            Settings::new(dir.clone()),
            dir,
            Box::new(MockHardware::alive()),
            None,
        );
        assert_eq!(b.call("typing_status", &[])["supported"], false);
        let r = b.call("typing_set", &[json!({"enabled": true})]);
        assert_eq!(r["ok"], false);
        assert!(all_methods().contains(&"typing_status") && all_methods().contains(&"typing_set"));
        assert!(!all_methods().iter().any(|m| m.starts_with("writing_")));
    }

    #[test]
    fn quitting_takes_the_hook_out_before_the_board_is_touched() {
        let f = Fixture::new("typing-quit", true);
        assert_eq!(f.enable()["ok"], true);
        let writes = f.count();
        f.b.typing_shutdown();
        assert!(!f.host.is_active());
        assert_eq!(*f.host.writes_when_out.lock().unwrap(), [writes]);
        // Afterwards nothing re-enters, and the board is put back as it always was on quit.
        f.resync();
        assert!(!f.host.is_active());
        assert_eq!(f.b.call("disconnect", &[])["ok"], true);
        f.restored();
        assert_eq!(f.saved()["typing"]["enabled"], true);
    }

    #[test]
    fn the_tray_hears_every_change_and_its_commands_take_the_same_path() {
        let f = Fixture::new("typing-tray", true);
        let seen: Arc<Mutex<Vec<TypingTray>>> = Arc::default();
        let sink = seen.clone();
        f.b.set_typing_listener(Arc::new(move |t| sink.lock().unwrap().push(t)));
        let last = || *seen.lock().unwrap().last().unwrap();
        f.enable();
        assert_eq!(
            last(),
            TypingTray { supported: true, enabled: true, mode: TypingMode::Ghost, paused: false }
        );
        // A tray command goes through typing_set.
        f.b.typing_event(TypingEvent::Set(json!({"mode": "tab"})));
        assert_eq!(last().mode, TypingMode::TabOnly);
        // The shortcut is the same switch.
        f.b.typing_event(TypingEvent::Toggle);
        assert_eq!(last().enabled, false);
        // The choice is still the user's to change with writing mode off.
        f.b.typing_event(TypingEvent::Set(json!({"mode": "ghost"})));
        assert_eq!(last(), TypingTray { supported: true, enabled: false, mode: TypingMode::Ghost, paused: false });
        f.b.typing_event(TypingEvent::Set(json!({"enabled": true})));
        assert_eq!(last().enabled, true);
        assert_eq!(f.b.typing_tray(), last());
    }

    #[test]
    fn the_event_pump_runs_tray_commands_on_its_own_thread() {
        let f = Fixture::new("typing-pump", true);
        let (tx, rx) = mpsc::channel();
        let handle = f.b.typing_pump(rx).unwrap();
        tx.send(TypingEvent::Set(json!({"enabled": true}))).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while f.saved()["typing"]["enabled"] != true || f.record().is_null() {
            assert!(Instant::now() < deadline, "the pump did not run the command");
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(tx);
        handle.join().unwrap();
        assert!(f.host.is_active());
    }

    // ---- the Fn keys ----

    #[test]
    fn enabling_patches_the_fn_layer_with_the_record_on_disk_before_the_first_write() {
        let f = Fixture::win60("typing-fn-apply");
        assert_eq!(f.enable()["ok"], true);
        let status = f.status();
        assert_eq!(status["fnKeys"], "applied");
        assert_eq!(status["toggleKey"], "Fn+B");
        let record = f.fn_record();
        assert_eq!(record["toggle"], "B");
        assert_eq!(record["board"], f.fn_record()["board"]);
        assert!(record["record"]["entries"].as_array().is_some_and(|e| e.len() == 2));
        assert_ne!(f.fn_layer(), f.fn_original);
        // Every keymap write found the record already saved.
        let seen = f.fn_writes.lock().unwrap();
        assert!(!seen.is_empty());
        assert!(seen.iter().all(|r| *r == record), "{seen:?}");
    }

    #[test]
    fn a_second_enable_does_not_write_the_fn_layer_again() {
        let f = Fixture::win60("typing-fn-twice");
        assert_eq!(f.enable()["ok"], true);
        let writes = f.fn_writes.lock().unwrap().len();
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.fn_writes.lock().unwrap().len(), writes);
        assert_eq!(f.status()["fnKeys"], "applied");
    }

    #[test]
    fn switching_off_keeps_the_fn_keys_and_their_record_so_the_shortcut_can_switch_it_back_on() {
        let f = Fixture::win60("typing-fn-restore");
        assert_eq!(f.enable()["ok"], true);
        let (record, layer) = (f.fn_record(), f.fn_layer());
        let writes = f.fn_writes.lock().unwrap().len();
        assert_eq!(f.disable()["ok"], true);
        assert_eq!((f.fn_record(), f.fn_layer()), (record.clone(), layer.clone()));
        assert_eq!(f.fn_writes.lock().unwrap().len(), writes, "off writes nothing to the Fn layer");
        // The shortcut is still there: named, and armed for the thread.
        let status = f.status();
        assert_eq!(status["fnKeys"], "applied");
        assert_eq!(status["toggleKey"], "Fn+B");
        assert_eq!(status["enabled"], false);
        assert!(f.host.armed());
        f.restored();
        // Switching on again does not write the Fn layer again.
        assert_eq!(f.enable()["ok"], true);
        assert_eq!((f.fn_record(), f.fn_layer()), (record, layer));
        assert_eq!(f.fn_writes.lock().unwrap().len(), writes);
    }

    #[test]
    fn a_user_who_never_turned_writing_mode_on_never_has_the_fn_layer_written_or_the_shortcut_armed() {
        let f = Fixture::win60("typing-fn-never");
        let layer = f.fn_layer();
        for step in 0..3 {
            match step {
                0 => assert_eq!(f.b.call("connect", &[])["ok"], true),
                1 => assert_eq!(f.set(json!({"mode": "tab", "lights": {"flash": true}}))["ok"], true),
                _ => f.resync(),
            }
            assert_eq!(f.fn_layer(), layer);
            assert!(f.fn_writes.lock().unwrap().is_empty());
            assert!(f.fn_record().is_null());
            assert!(!f.host.armed());
        }
        let (b, host) = reopened(&f);
        b.typing_start();
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert_eq!(f.fn_layer(), layer);
        assert!(f.fn_record().is_null());
        assert!(!host.armed());
        assert_eq!(b.call("typing_status", &[])["fnKeys"], "off");
        assert!(host.shortcut_log.lock().unwrap().iter().all(|armed| !armed));
    }

    #[test]
    fn the_fn_patch_is_applied_the_first_time_writing_mode_is_turned_on_and_arms_the_shortcut() {
        let f = Fixture::win60("typing-fn-first");
        assert!(!f.host.armed());
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["fnKeys"], "applied");
        assert!(!f.fn_record().is_null());
        assert!(f.host.armed());
    }

    #[test]
    fn the_shortcut_is_armed_only_while_supported_fn_keys_on_a_record_exists_and_no_game_runs() {
        use aether_games::service::ServiceOptions;
        let f = Fixture::win60("typing-arm");
        assert!(!f.host.armed());
        assert_eq!(f.enable()["ok"], true);
        assert!(f.host.armed());
        // Off: still armed (it turns writing mode back on).
        assert_eq!(f.disable()["ok"], true);
        assert!(f.host.armed());
        // A game: neither the hook nor the hotkey is in; it comes back when the game is over.
        let running = Arc::new(AtomicBool::new(true));
        let flag = running.clone();
        let service = f
            .b
            .install_games(ServiceOptions {
                platform: Some("win32".into()),
                scanner: Some(Arc::new(move |_| {
                    if flag.load(Ordering::SeqCst) {
                        (["101".to_string()].into_iter().collect(), Some("101".into()))
                    } else {
                        (Default::default(), None)
                    }
                })),
                ..Default::default()
            })
            .unwrap();
        service.tick();
        f.b.typing_event(TypingEvent::Game);
        assert!(!f.host.armed(), "no shortcut while a game runs, even with writing mode off");
        running.store(false, Ordering::SeqCst);
        service.tick();
        f.b.typing_event(TypingEvent::Tick);
        f.b.typing_event(TypingEvent::Game);
        assert!(f.host.armed());
        // The option off disarms it, and quitting does too.
        assert_eq!(f.set(json!({"fnKeys": false}))["ok"], true);
        assert!(!f.host.armed());
        assert_eq!(f.set(json!({"fnKeys": true}))["ok"], true);
        assert!(!f.host.armed(), "the patch is only written when writing mode is on");
        assert_eq!(f.enable()["ok"], true);
        assert!(f.host.armed());
        f.b.typing_shutdown();
        assert!(!f.host.armed());
    }

    #[test]
    fn a_hook_refused_when_a_game_ends_still_leaves_the_shortcut_armed() {
        use aether_games::service::ServiceOptions;
        let f = Fixture::win60("typing-arm-refused");
        assert_eq!(f.enable()["ok"], true);
        let running = Arc::new(AtomicBool::new(true));
        let flag = running.clone();
        let service = f
            .b
            .install_games(ServiceOptions {
                platform: Some("win32".into()),
                scanner: Some(Arc::new(move |_| {
                    if flag.load(Ordering::SeqCst) {
                        (["101".to_string()].into_iter().collect(), Some("101".into()))
                    } else {
                        (Default::default(), None)
                    }
                })),
                ..Default::default()
            })
            .unwrap();
        service.tick();
        f.b.typing_event(TypingEvent::Game);
        assert!(!f.host.armed());
        f.host.refuse.store(true, Ordering::SeqCst);
        running.store(false, Ordering::SeqCst);
        service.tick();
        f.b.typing_event(TypingEvent::Tick);
        f.b.typing_event(TypingEvent::Game);
        assert!(!f.host.is_active());
        assert!(f.host.armed(), "Fn+B must still be able to switch it off");
    }

    #[test]
    fn the_fn_option_off_undoes_the_patch_even_with_writing_mode_off_and_nothing_puts_it_back() {
        let f = Fixture::win60("typing-fn-opt-off");
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.disable()["ok"], true);
        assert_ne!(f.fn_layer(), f.fn_original);
        let r = f.set(json!({"fnKeys": false}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["fnKeys"], "off", "no record and writing mode off: nothing to report");
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_record().is_null());
        assert!(!f.host.armed());
        // Turning writing mode on again does not write it (the option says no).
        let writes = f.fn_writes.lock().unwrap().len();
        assert_eq!(f.enable()["fnKeys"], "disabled");
        assert_eq!(f.fn_writes.lock().unwrap().len(), writes);
        assert_eq!(f.fn_layer(), f.fn_original);
    }

    #[test]
    fn the_original_state_restore_turns_writing_mode_off_and_undoes_the_fn_patch_and_it_stays_off() {
        let f = Fixture::win60("typing-fn-orig");
        assert_eq!(f.enable()["ok"], true);
        assert_ne!(f.fn_layer(), f.fn_original);
        assert!(off_for_restore(&f).is_ok());
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_record().is_null());
        f.restored();
        assert!(!f.host.is_active());
        assert!(!f.host.armed());
        assert_eq!(f.status()["enabled"], false);
        assert_eq!(f.status()["fnKeys"], "off");
        assert_eq!(f.saved()["typing"]["enabled"], false);
    }

    #[test]
    fn an_original_state_restore_that_does_not_stick_keeps_the_fn_record() {
        let f = Fixture::win60("typing-fn-lost");
        assert_eq!(f.enable()["ok"], true);
        let record = f.fn_record();
        let applied = f.fn_layer();
        f.mem.as_ref().unwrap().lock().unwrap().ignore_fn_writes = true;
        let r = off_for_restore(&f);
        assert!(r.is_err() && r.as_ref().unwrap_err()["error"].is_string());
        assert_eq!(f.fn_record(), record);
        assert_eq!(f.fn_layer(), applied);
        // Retried once the firmware takes it.
        f.mem.as_ref().unwrap().lock().unwrap().ignore_fn_writes = false;
        assert!(off_for_restore(&f).is_ok());
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_record().is_null());
    }

    #[test]
    fn a_fn_key_the_user_changed_since_is_left_alone_and_reported() {
        let f = Fixture::win60("typing-fn-changed");
        assert_eq!(f.enable()["ok"], true);
        let record = f.fn_record();
        let index = record["record"]["entries"][0]["index"].as_u64().unwrap() as usize;
        {
            let mut m = f.mem.as_ref().unwrap().lock().unwrap();
            m.fn_layer[index * 4..index * 4 + 4].copy_from_slice(&[0x10, 0x04, 0, 0]);
        }
        let changed = f.fn_layer();
        let writes = f.fn_writes.lock().unwrap().len();
        let r = off_for_restore(&f);
        assert!(r.is_err() && r.as_ref().unwrap_err()["error"].is_string());
        assert_eq!(f.fn_layer(), changed);
        assert_eq!(f.fn_record(), record);
        assert_eq!(f.fn_writes.lock().unwrap().len(), writes);
        // The board itself was still put back, and the hook is out.
        f.restored();
        assert!(!f.host.is_active());
    }

    #[test]
    fn a_fn_record_that_cannot_be_saved_writes_nothing_to_the_keymap() {
        let f = Fixture::win60("typing-fn-persist");
        assert_eq!(f.b.call("disconnect", &[])["ok"], true);
        assert_eq!(f.enable()["ok"], true);
        let block = f.b.udd.join(format!("settings.json.{}.tmp", std::process::id()));
        std::fs::create_dir(&block).unwrap();
        assert_eq!(f.b.call("connect", &[])["ok"], true);
        assert!(f.fn_writes.lock().unwrap().is_empty());
        assert_eq!(f.fn_layer(), f.fn_original);
        assert_eq!(f.status()["fnKeys"], "error");
        assert!(f.status()["error"].is_string());
        std::fs::remove_dir(&block).unwrap();
    }

    #[test]
    fn a_fn_write_that_failed_midway_keeps_the_record_for_the_next_connect() {
        let f = Fixture::win60("typing-fn-unverified");
        f.mem.as_ref().unwrap().lock().unwrap().ignore_fn_writes = true;
        assert_eq!(f.enable()["ok"], true);
        // The firmware kept its old Fn layer, so the apply was not verified: the record is kept, the key is not
        // offered to the user.
        assert_eq!(f.status()["fnKeys"], "error");
        assert!(!f.fn_record().is_null());
        assert!(f.status()["toggleKey"].is_null());
        f.mem.as_ref().unwrap().lock().unwrap().ignore_fn_writes = false;
        assert_eq!(f.b.call("connect", &[])["ok"], true);
        assert_eq!(f.status()["fnKeys"], "applied");
    }

    #[test]
    fn an_owed_fn_record_is_kept_on_connect_when_writing_mode_is_off_and_undone_when_the_option_is_off() {
        let f = Fixture::win60("typing-fn-owed-off");
        assert_eq!(f.enable()["ok"], true);
        assert_ne!(f.fn_layer(), f.fn_original);
        let (record, layer) = (f.fn_record(), f.fn_layer());
        // Off in settings (as after a restart): the patch and its record stay for the shortcut.
        f.edit(|s| s["typing"]["enabled"] = json!(false));
        let (b, host) = f.restart(win60_hw(f.d.clone()));
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert_eq!((f.fn_record(), f.fn_layer()), (record, layer));
        assert!(!host.is_active());
        assert_eq!(b.call("typing_status", &[])["fnKeys"], "applied");
        // With the option off in settings, the patch is owed an undo.
        f.edit(|s| s["typing"]["options"] = json!({"fnKeys": false}));
        let (b, _) = f.restart(win60_hw(f.d.clone()));
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_record().is_null());
    }

    #[test]
    fn an_owed_fn_record_is_accepted_on_connect_when_the_feature_is_on() {
        let f = Fixture::win60("typing-fn-owed-on");
        assert_eq!(f.enable()["ok"], true);
        let (record, layer) = (f.fn_record(), f.fn_layer());
        let writes = f.fn_writes.lock().unwrap().len();
        let (b, host) = f.restart(win60_hw(f.d.clone()));
        assert_eq!(b.call("connect", &[])["ok"], true);
        // The patch is already in place: nothing is written again and the record is the same.
        assert_eq!((f.fn_record(), f.fn_layer()), (record, layer));
        assert_eq!(f.fn_writes.lock().unwrap().len(), writes);
        assert_eq!(b.call("typing_status", &[])["fnKeys"], "applied");
        assert_eq!(b.call("typing_status", &[])["toggleKey"], "Fn+B");
        assert!(host.is_active());
    }

    #[test]
    fn a_fn_record_for_another_keyboard_is_left_untouched() {
        let f = Fixture::win60("typing-fn-other");
        assert_eq!(f.enable()["ok"], true);
        let saved = f.edit(|s| {
            s["typing"]["fn"]["board"] = json!("another-board");
            s["typing"]["enabled"] = json!(false);
        });
        let (layer, writes) = (f.fn_layer(), f.fn_writes.lock().unwrap().len());
        let (b, _) = f.restart(win60_hw(f.d.clone()));
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert_eq!(f.fn_layer(), layer);
        assert_eq!(f.fn_writes.lock().unwrap().len(), writes);
        assert_eq!(settings(&f.d.settings)["typing"], saved["typing"]);
    }

    #[test]
    fn an_original_state_restore_while_offline_keeps_the_fn_record_for_the_next_connect() {
        let f = Fixture::win60("typing-fn-offline");
        assert_eq!(f.enable()["ok"], true);
        let (record, layer) = (f.fn_record(), f.fn_layer());
        assert_eq!(f.b.call("disconnect", &[])["ok"], true);
        assert_eq!(f.disable()["ok"], true);
        assert_eq!((f.fn_record(), f.fn_layer()), (record.clone(), layer.clone()));
        // Off while offline changes nothing on the board; the patch is still owed an undo only on request.
        assert_eq!(f.b.call("connect", &[])["ok"], true);
        assert_eq!((f.fn_record(), f.fn_layer()), (record, layer));
        assert!(off_for_restore(&f).is_ok());
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_record().is_null());
    }

    #[test]
    fn a_game_leaves_the_fn_patch_in_place() {
        use aether_games::service::ServiceOptions;
        let f = Fixture::win60("typing-fn-game");
        assert_eq!(f.enable()["ok"], true);
        let (record, layer) = (f.fn_record(), f.fn_layer());
        let service = f
            .b
            .install_games(ServiceOptions {
                platform: Some("win32".into()),
                scanner: Some(Arc::new(|_| {
                    (["101".to_string()].into_iter().collect(), Some("101".into()))
                })),
                ..Default::default()
            })
            .unwrap();
        service.tick();
        f.resync();
        assert!(!f.host.is_active());
        f.restored();
        assert_eq!((f.fn_record(), f.fn_layer()), (record, layer));
    }

    #[test]
    fn a_board_without_typing_keys_enables_without_them() {
        let f = Fixture::new("typing-fn-unsupported", true);
        assert_eq!(f.enable()["ok"], true);
        let status = f.status();
        assert_eq!(status["fnKeys"], "unsupported");
        assert!(status["toggleKey"].is_null());
        assert!(f.fn_record().is_null());
        assert_eq!(status["hookActive"], true);
    }

    // ---- the boards writing mode may change ----

    /// Writing mode on a board its keyboard writes were never run on: suggestions work, the keys stay as they are.
    fn assert_keys_untouched(f: &Fixture) {
        assert_eq!(f.enable()["ok"], true);
        let status = f.status();
        assert_eq!(status["enabled"], true);
        assert_eq!(status["hookActive"], true);
        assert_eq!(status["actuation"], "unavailable");
        assert_eq!(status["fnKeys"], "unsupported");
        assert_eq!(status["available"]["actuation"], false);
        assert_eq!(status["available"]["fnKeys"], false);
        assert_eq!(f.keys(), f.initial);
        assert!(!f.d.writes.lock().unwrap().iter().any(|w| matches!(w, Write::Trigger(..))));
        assert!(f.fn_record().is_null());
        assert_eq!(f.fn_layer(), f.fn_original);
        assert_eq!(f.disable()["ok"], true);
        assert_eq!(f.keys(), f.initial);
    }

    #[test]
    fn the_win68_keeps_its_fn_layer_and_actuation() {
        let f = Fixture::build_as("typing-win68", true, true, Some("aula-win68-he"), Some("WIN 68 HE"));
        assert_keys_untouched(&f);
    }

    #[test]
    fn an_unknown_keyboard_on_the_win60_ids_keeps_its_fn_layer_and_actuation() {
        // The M4G MAG75 PRO reports 2E3C:C365 with a product string the registry does not know.
        for (n, product) in [Some("MAG75 PRO"), None].into_iter().enumerate() {
            let f = Fixture::build_as(&format!("typing-unknown-{n}"), true, true, None, product);
            assert_keys_untouched(&f);
        }
    }

    #[test]
    fn the_win60_shows_every_part_as_available() {
        let f = Fixture::win60("typing-available");
        let status = f.status();
        assert_eq!(status["available"]["actuation"], true);
        assert_eq!(status["available"]["fnKeys"], true);
        assert!(status["available"]["lights"].is_boolean());
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["actuation"], "applied");
        assert_eq!(f.status()["fnKeys"], "applied");
    }

    #[test]
    fn nothing_is_available_while_no_board_is_connected() {
        let f = Fixture::win60("typing-available-offline");
        assert_eq!(f.b.call("disconnect", &[])["ok"], true);
        assert!(f.status()["available"].is_null());
    }

    #[test]
    fn a_key_in_a_mode_that_cannot_be_written_back_is_never_overwritten() {
        // The protocol writes only modes 0, 12 and 13: a key in another mode could not be put back.
        let f = Fixture::new("typing-odd-mode", true);
        let odd = *f.initial.keys().nth(5).unwrap();
        f.d.keys.lock().unwrap().insert(odd, detail(5, 2.0, 0.2, 0.2));
        let before = f.keys();
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["actuation"], "applied");
        assert_eq!(f.keys()[&odd], before[&odd]);
        assert!(f.record()["keys"].get(odd.to_string()).is_none(), "{}", f.record());
        for w in f.d.writes.lock().unwrap().iter() {
            if let Write::Trigger(indices, ..) = w {
                assert!(!indices.contains(&odd), "{w:?}");
            }
        }
        assert_eq!(f.disable()["ok"], true);
        assert_eq!(f.keys(), before);
        assert!(f.record().is_null());
    }

    // ---- the lights ----

    /// What every key without a typing colour shows while writing mode is on (full brightness).
    const CALM: [i64; 3] = [180, 180, 180];

    fn lights_fixture(name: &str) -> Fixture {
        let f = Fixture::new(name, true);
        f.d.host_effects.store(true, Ordering::SeqCst);
        assert_eq!(f.b.call("set_light", &[json!(0), json!(7), json!(11), json!(13)])["ok"], true);
        f
    }

    fn wait_frame(f: &Fixture, check: impl Fn(&BTreeMap<i64, [i64; 3]>) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let frame = f.d.frame.lock().unwrap().clone();
            if check(&frame) {
                return;
            }
            assert!(Instant::now() < deadline, "unexpected frame: {frame:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_typing_colours_go_over_a_calm_white_board_and_disabling_resends_the_users_lighting() {
        let f = lights_fixture("typing-carrier");
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["lights"], "ok");
        f.b.typing_event(TypingEvent::Lights(vec![("A", [255, 255, 255]), ("Space", [10, 20, 30])]));
        let km = keymap();
        let (a, space) = (km.index_of_code["A"] as i64, km.index_of_code["Space"] as i64);
        let other = km.index_of_code["Z"] as i64;
        wait_frame(&f, |frame| {
            frame.get(&a) == Some(&[255; 3])
                && frame.get(&space) == Some(&[10, 20, 30])
                && frame.get(&other) == Some(&CALM)
        });
        // The user's colour is nowhere on the board while writing mode is on.
        assert!(f.d.frame.lock().unwrap().values().all(|rgb| *rgb != [7, 11, 13]));
        assert_eq!(f.disable()["ok"], true);
        let log = f.d.writes.lock().unwrap();
        assert!(log.contains(&Write::StreamStart));
        assert_eq!(log.last(), Some(&Write::Light([7, 11, 13])));
    }

    #[test]
    fn an_empty_plan_in_ghost_text_keeps_the_carrier_up_so_it_does_not_stop_and_start() {
        let f = lights_fixture("typing-empty-plan");
        assert_eq!(f.enable()["ok"], true);
        f.b.typing_event(TypingEvent::Lights(vec![("A", [255, 255, 255])]));
        wait_frame(&f, |frame| !frame.is_empty());
        let starts = f.d.writes.lock().unwrap().iter().filter(|w| **w == Write::StreamStart).count();
        f.b.typing_event(TypingEvent::Lights(vec![]));
        assert_eq!(f.b.typing_layer(), Some(BTreeMap::new()));
        let km = keymap();
        let a = km.index_of_code["A"] as i64;
        wait_frame(&f, |frame| frame.get(&a) == Some(&CALM));
        let now = f.d.writes.lock().unwrap().iter().filter(|w| **w == Write::StreamStart).count();
        assert_eq!(starts, now);
        assert_eq!(f.disable()["ok"], true);
    }

    #[test]
    fn no_effect_or_status_bar_shows_through_while_writing_mode_is_on_and_all_of_it_returns_after() {
        let f = lights_fixture("typing-calm-only");
        assert_eq!(f.b.call("set_overlay", &[json!("cpu"), json!(true)])["ok"], true);
        assert_eq!(f.enable()["ok"], true);
        f.b.typing_event(TypingEvent::Lights(vec![("A", [255, 255, 255])]));
        let a = keymap().index_of_code["A"] as i64;
        wait_frame(&f, |frame| frame.get(&a) == Some(&[255; 3]));
        {
            let frame = f.d.frame.lock().unwrap();
            let others = frame.iter().filter(|(k, _)| **k != a);
            assert!(others.clone().count() > 40, "the whole board is lit, not just the plan");
            assert!(others.into_iter().all(|(_, rgb)| *rgb == CALM), "{frame:?}");
        }
        assert_eq!(f.disable()["ok"], true);
        // Writing mode off: the status bar (an overlay of the user's) is back under the carrier's frame.
        // (Every key, in one frame: the last writing mode frame may still be there, and its "A" is not calm white.)
        wait_frame(&f, |frame| !frame.is_empty() && frame.values().all(|rgb| *rgb != CALM));
    }

    #[test]
    fn the_calm_white_follows_the_users_brightness_and_lighting_they_switched_off_stays_dark() {
        let f = lights_fixture("typing-calm-level");
        assert_eq!(f.enable()["ok"], true);
        wait_frame(&f, |frame| !frame.is_empty() && frame.values().all(|rgb| *rgb == CALM));
        // Half brightness (of the board's 4 steps): half the white, at once while writing mode stays on.
        assert_eq!(f.b.call("set_light", &[json!(0), json!(7), json!(11), json!(13), json!(2)])["ok"], true);
        wait_frame(&f, |frame| {
            !frame.is_empty() && frame.values().all(|rgb| (89..=91).contains(&rgb[0]) && rgb[0] == rgb[2])
        });
        // Lighting switched off: the keys stay dark, no light comes on because writing mode did.
        let off = [json!(0), json!(7), json!(11), json!(13), json!(4), json!(4), json!(0), json!(0), json!(0),
                   json!(0), json!(false)];
        assert_eq!(f.b.call("set_light", &off)["ok"], true);
        wait_frame(&f, |frame| !frame.is_empty() && frame.values().all(|rgb| *rgb == [0, 0, 0]));
        // Typing colours still show on the dark board.
        f.b.typing_event(TypingEvent::Lights(vec![("A", [255, 0, 0])]));
        let a = keymap().index_of_code["A"] as i64;
        wait_frame(&f, |frame| frame.get(&a) == Some(&[255, 0, 0]));
        // Lighting back on: the white follows.
        assert_eq!(f.b.call("set_light", &[json!(0), json!(7), json!(11), json!(13)])["ok"], true);
        let z = keymap().index_of_code["Z"] as i64;
        wait_frame(&f, |frame| frame.get(&z) == Some(&CALM));
        // And off with writing mode on: the user's own lighting, exactly, is sent again.
        assert_eq!(f.disable()["ok"], true);
        assert_eq!(f.d.writes.lock().unwrap().last(), Some(&Write::Light([7, 11, 13])));
    }

    #[test]
    fn with_likely_letters_on_the_board_is_dark_but_for_them_and_the_switch_shows_at_once() {
        let f = lights_fixture("typing-hints-dark");
        let hints = |on: bool| f.b.call("typing_set", &[json!({"lights": {"suggestions": on}})]);
        assert_eq!(f.enable()["ok"], true);
        wait_frame(&f, |frame| !frame.is_empty() && frame.values().all(|rgb| *rgb == CALM));
        // Switched on while writing: dark before a letter is typed.
        assert_eq!(hints(true)["ok"], true);
        wait_frame(&f, |frame| !frame.is_empty() && frame.values().all(|rgb| *rgb == [0, 0, 0]));
        let a = keymap().index_of_code["A"] as i64;
        f.b.typing_event(TypingEvent::Lights(vec![("A", [200; 3]), ("B", [0; 3])]));
        wait_frame(&f, |frame| {
            frame.len() > 40 && frame.iter().all(|(k, rgb)| *rgb == if *k == a { [200; 3] } else { [0; 3] })
        });
        // A new brightness does not bring the white back.
        assert_eq!(f.b.call("set_light", &[json!(0), json!(7), json!(11), json!(13), json!(2)])["ok"], true);
        f.b.typing_event(TypingEvent::Lights(vec![]));
        wait_frame(&f, |frame| !frame.is_empty() && frame.values().all(|rgb| *rgb == [0, 0, 0]));
        // Off and on again: dark from the start.
        assert_eq!(f.disable()["ok"], true);
        assert_eq!(f.d.writes.lock().unwrap().last(), Some(&Write::Light([7, 11, 13])));
        assert_eq!(f.enable()["ok"], true);
        wait_frame(&f, |frame| !frame.is_empty() && frame.values().all(|rgb| *rgb == [0, 0, 0]));
        assert_eq!(hints(false)["ok"], true);
        wait_frame(&f, |frame| !frame.is_empty() && frame.values().all(|rgb| rgb[0] > 80 && rgb[0] == rgb[2]));
        assert_eq!(f.disable()["ok"], true);
    }

    #[test]
    fn lighting_switched_off_over_a_running_effect_goes_dark_while_writing_mode_is_on() {
        let f = lights_fixture("typing-calm-effect-off");
        let effect = f.b.call("start_multicolor", &[json!("wave"), json!([[255, 0, 0], [0, 0, 255]])]);
        assert_eq!(effect["ok"], true, "{effect}");
        assert_eq!(f.enable()["ok"], true);
        wait_frame(&f, |frame| !frame.is_empty() && frame.values().all(|rgb| *rgb == CALM));
        let off = [json!(0), json!(7), json!(11), json!(13), json!(4), json!(4), json!(0), json!(0), json!(0),
                   json!(0), json!(false)];
        assert_eq!(f.b.call("set_light", &off)["ok"], true);
        wait_frame(&f, |frame| !frame.is_empty() && frame.values().all(|rgb| *rgb == [0, 0, 0]));
        assert_eq!(f.disable()["ok"], true);
    }

    #[test]
    fn the_shortcut_flips_writing_mode_from_off_and_from_on() {
        let f = Fixture::new("typing-toggle", true);
        assert_eq!(f.status()["enabled"], false);
        f.b.typing_event(TypingEvent::Toggle);
        let on = f.status();
        assert_eq!(on["enabled"], true);
        assert_eq!(on["hookActive"], true);
        assert_eq!(f.saved()["typing"]["enabled"], true);
        assert_ne!(f.keys(), f.initial);
        f.b.typing_event(TypingEvent::Toggle);
        let off = f.status();
        assert_eq!(off["enabled"], false);
        assert_eq!(off["hookActive"], false);
        assert_eq!(f.saved()["typing"]["enabled"], false);
        f.restored();
        // The page switch, the tray and the shortcut are the same one state.
        f.b.typing_event(TypingEvent::Set(json!({"enabled": true})));
        f.b.typing_event(TypingEvent::Toggle);
        assert_eq!(f.status()["enabled"], false);
        assert_eq!(f.enable()["enabled"], true);
        f.b.typing_event(TypingEvent::Toggle);
        assert_eq!(f.status()["enabled"], false);
    }

    #[test]
    fn only_the_shortcut_shows_a_message_and_it_says_what_happened() {
        let f = Fixture::new("typing-notice", true);
        let seen: Arc<Mutex<Vec<TypingNotice>>> = Arc::default();
        let sink = seen.clone();
        f.b.set_typing_notice(Arc::new(move |n| sink.lock().unwrap().push(n)));
        // The page and the tray show their own switch: no message.
        f.enable();
        f.b.typing_event(TypingEvent::Set(json!({"enabled": false})));
        assert!(seen.lock().unwrap().is_empty());
        f.b.typing_event(TypingEvent::Toggle);
        f.b.typing_event(TypingEvent::Toggle);
        assert_eq!(
            *seen.lock().unwrap(),
            [TypingNotice { enabled: true, error: None }, TypingNotice { enabled: false, error: None }]
        );
        f.host.refuse.store(true, Ordering::SeqCst);
        f.b.typing_event(TypingEvent::Toggle);
        let last = seen.lock().unwrap().last().unwrap().clone();
        assert!(!last.enabled && last.error.is_some(), "{last:?}");
    }

    #[test]
    fn a_shortcut_press_that_cannot_turn_it_on_is_reported_and_leaves_it_off() {
        let f = Fixture::new("typing-toggle-refused", true);
        f.host.refuse.store(true, Ordering::SeqCst);
        f.b.typing_event(TypingEvent::Toggle);
        let status = f.status();
        assert_eq!(status["enabled"], false);
        assert!(status["error"].is_string(), "{status}");
        assert_eq!(f.saved()["typing"]["enabled"].as_bool().unwrap_or(false), false);
        f.unchanged();
    }

    #[test]
    fn a_shortcut_press_still_switches_off_when_the_settings_cannot_be_read() {
        let f = Fixture::win60("typing-toggle-unreadable");
        assert_eq!(f.enable()["ok"], true);
        assert!(f.host.is_active());
        let original = f.break_settings();
        f.b.typing_event(TypingEvent::Toggle);
        assert!(!f.host.is_active(), "the off switch must work");
        // And it must not turn writing mode on blind.
        f.b.typing_event(TypingEvent::Toggle);
        assert!(!f.host.is_active());
        drop(original);
    }

    #[test]
    fn nothing_toggles_while_a_game_runs_or_the_app_quits() {
        use aether_games::service::ServiceOptions;
        let f = Fixture::win60("typing-toggle-game");
        let service = f
            .b
            .install_games(ServiceOptions {
                platform: Some("win32".into()),
                scanner: Some(Arc::new(|_| {
                    (["101".to_string()].into_iter().collect(), Some("101".into()))
                })),
                ..Default::default()
            })
            .unwrap();
        service.tick();
        f.b.typing_event(TypingEvent::Toggle);
        assert_eq!(f.status()["enabled"], false);
        assert!(!f.host.is_active());
        assert!(f.fn_record().is_null(), "a press during a game writes nothing");
        // On before the game, a press in the game does not turn it off.
        let g = Fixture::win60("typing-toggle-game-on");
        assert_eq!(g.enable()["ok"], true);
        let service = g
            .b
            .install_games(ServiceOptions {
                platform: Some("win32".into()),
                scanner: Some(Arc::new(|_| {
                    (["101".to_string()].into_iter().collect(), Some("101".into()))
                })),
                ..Default::default()
            })
            .unwrap();
        service.tick();
        g.b.typing_event(TypingEvent::Game);
        g.b.typing_event(TypingEvent::Toggle);
        assert_eq!(g.status()["enabled"], true);
        assert_eq!(g.status()["gamePaused"], true);
        assert!(!g.host.armed());
        // Quitting: a press already on its way is dropped.
        let q = Fixture::new("typing-toggle-quit", true);
        q.b.typing_shutdown();
        q.b.typing_event(TypingEvent::Toggle);
        assert_eq!(q.saved()["typing"]["enabled"].as_bool().unwrap_or(false), false);
    }

    #[test]
    fn the_suggestion_choice_survives_off_on_a_game_and_a_restart() {
        use aether_games::service::ServiceOptions;
        let f = Fixture::new("typing-choice-kept", true);
        // Chosen while off: stored, not applied to anything.
        assert_eq!(f.set(json!({"mode": "tab"}))["mode"], "tab");
        assert_eq!(f.saved()["typing"]["mode"], "tab");
        f.unchanged();
        // On: starts with it, not with ghost text.
        let r = f.enable();
        assert_eq!(r["mode"], "tab");
        assert_eq!(r["modeLabel"], "Suggest when I press Tab");
        assert_eq!(f.host.modes.lock().unwrap().last(), Some(&TypingMode::TabOnly));
        // Off and on: still it.
        assert_eq!(f.disable()["mode"], "tab");
        assert_eq!(f.enable()["mode"], "tab");
        // A game and its end: still it, and the thread is told again before the hook goes back in.
        let running = Arc::new(AtomicBool::new(true));
        let flag = running.clone();
        let service = f
            .b
            .install_games(ServiceOptions {
                platform: Some("win32".into()),
                scanner: Some(Arc::new(move |_| {
                    if flag.load(Ordering::SeqCst) {
                        (["101".to_string()].into_iter().collect(), Some("101".into()))
                    } else {
                        (Default::default(), None)
                    }
                })),
                ..Default::default()
            })
            .unwrap();
        service.tick();
        f.resync();
        assert!(!f.host.is_active());
        assert_eq!(f.status()["mode"], "tab");
        running.store(false, Ordering::SeqCst);
        service.tick();
        f.host.modes.lock().unwrap().clear();
        f.resync();
        assert!(f.host.is_active());
        assert_eq!(f.status()["mode"], "tab");
        assert_eq!(f.host.modes.lock().unwrap().last(), Some(&TypingMode::TabOnly));
        // A restart: a new app run reads it from settings and says it to the thread at start.
        let (b, host) = reopened(&f);
        b.typing_start();
        assert_eq!(b.call("typing_status", &[])["mode"], "tab");
        assert_eq!(host.modes.lock().unwrap().last(), Some(&TypingMode::TabOnly));
        // The thread reporting ghost text (its own start) does not change the saved choice.
        assert_eq!(f.saved()["typing"]["mode"], "tab");
    }

    #[test]
    fn the_old_off_mode_means_switched_off_and_a_stored_off_is_no_choice() {
        let f = Fixture::new("typing-mode-off-compat", true);
        assert_eq!(f.enable()["ok"], true);
        let r = f.set(json!({"mode": "off"}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["enabled"], false);
        assert_eq!(r["mode"], "ghost");
        assert!(f.saved()["typing"].get("mode").is_none(), "off is not stored as a suggestion choice");
        f.restored();
        // Stored by an older build: read as no choice, without a complaint.
        f.edit(|s| s["typing"] = json!({"enabled": false, "mode": "off"}));
        let status = f.status();
        assert_eq!(status["mode"], "ghost");
        assert!(status["error"].is_null(), "{status}");
        // Anything else that is not a choice is a warning.
        f.edit(|s| s["typing"] = json!({"enabled": false, "mode": "loud"}));
        assert!(f.status()["error"].as_str().is_some_and(|e| e.contains("invalid")));
    }

    #[test]
    fn the_colours_follow_a_rebuilt_overlay_layer() {
        let f = lights_fixture("typing-rebind");
        assert_eq!(f.enable()["ok"], true);
        f.b.typing_event(TypingEvent::Lights(vec![("A", [255, 255, 255])]));
        assert!(f.b.typing_layer().is_some_and(|k| !k.is_empty()));
        // A status bar switched on rebuilds the layer; the typing colours are carried across.
        assert_eq!(f.b.call("set_overlay", &[json!("cpu"), json!(true)])["ok"], true);
        assert!(f.b.typing_layer().is_some_and(|k| !k.is_empty()));
        assert_eq!(f.disable()["ok"], true);
        assert!(f.b.typing_layer().is_none());
    }

    #[test]
    fn paint_is_written_back_before_the_lighting_is_resent() {
        let f = lights_fixture("typing-paint-order");
        assert_eq!(f.enable()["ok"], true);
        f.b.typing_event(TypingEvent::Lights(vec![]));
        wait_frame(&f, |frame| !frame.is_empty());
        assert_ne!(*f.d.paint.lock().unwrap(), f.paint);
        assert_eq!(f.disable()["ok"], true);
        assert_eq!(*f.d.paint.lock().unwrap(), f.paint);
        assert!(f.d.writes.lock().unwrap().ends_with(&[
            Write::StreamStop,
            Write::Paint(f.paint.clone()),
            Write::Light([7, 11, 13]),
        ]));
    }

    #[test]
    fn colours_painted_while_typing_is_on_are_sent_again_after_the_saved_paint_is_restored() {
        let f = lights_fixture("typing-paint-while-on");
        assert_eq!(f.enable()["ok"], true);
        f.b.typing_event(TypingEvent::Lights(vec![]));
        // A frame must have reached the board, or its paint is untouched and nothing needs restoring.
        wait_frame(&f, |frame| !frame.is_empty());
        let km = keymap();
        let a = km.index_of_code["A"] as i64;
        let r = f.b.call("set_custom_colors", &[json!({"A": [1, 2, 3]}), json!(4), json!(4)]);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(f.disable()["ok"], true);
        let log = f.d.writes.lock().unwrap();
        let paint = log.iter().rposition(|w| matches!(w, Write::Paint(_))).unwrap();
        assert_eq!(log[paint], Write::Paint(f.paint.clone()));
        assert!(
            log[paint..].iter().any(|w| *w == Write::PerKey(BTreeMap::from([(a, [1, 2, 3])]))),
            "the colours painted meanwhile were lost: {:?}",
            &log[paint..]
        );
        assert!(!f.b.sess().typing_paint_dirty);
    }

    // ---- an unreadable settings file decides nothing ----

    #[test]
    fn an_unreadable_settings_file_is_not_a_finished_restore() {
        let f = Fixture::new("typing-unreadable-recover", true);
        assert_eq!(f.enable()["ok"], true);
        let typing_keys = f.keys();
        assert_ne!(typing_keys, f.initial);
        let original = f.break_settings();
        let count = f.count();
        {
            let mut s = f.b.sess();
            assert!(f.b.typing_recover(&mut s).is_err(), "reported success without restoring");
        }
        assert_eq!(f.disable()["ok"], false);
        assert_eq!(f.keys(), typing_keys, "nothing may be written without the record");
        assert_eq!(f.count(), count);
        assert_eq!(std::fs::read_to_string(&f.d.settings).unwrap(), "{ not json", "the file stays as it was");
        assert!(!f.host.is_active(), "the hook is out all the same");
        f.fix_settings(&original);
        assert_eq!(f.disable()["ok"], true);
        f.restored();
    }

    #[test]
    fn an_unreadable_settings_file_keeps_the_fn_undo_record_on_enable() {
        let f = Fixture::win60("typing-unreadable-fn");
        assert_eq!(f.enable()["ok"], true);
        let record = f.fn_record();
        assert!(!record.is_null());
        let original = f.break_settings();
        let r = f.enable();
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(std::fs::read_to_string(&f.d.settings).unwrap(), "{ not json");
        f.fix_settings(&original);
        assert_eq!(f.fn_record(), record, "the undo record survives");
    }

    #[test]
    fn an_unreadable_settings_file_stops_a_snapshot_from_replacing_an_owed_restore() {
        let f = Fixture::new("typing-unreadable-enter", true);
        assert_eq!(f.enable()["ok"], true);
        let owed = f.record();
        assert!(!owed.is_null());
        // A board that still holds typing values while the in-memory state forgot (as after a crash).
        f.b.sess().typing_on = false;
        let original = f.break_settings();
        let count = f.count();
        {
            let mut s = f.b.sess();
            assert!(f.b.typing_enter(&mut s).is_err());
        }
        assert_eq!(f.count(), count, "no board write without a readable record");
        assert_eq!(std::fs::read_to_string(&f.d.settings).unwrap(), "{ not json");
        f.fix_settings(&original);
        assert_eq!(f.record(), owed, "the owed restore is still the user's own values");
    }

    #[test]
    fn a_host_effect_started_while_typing_is_left_running_on_leave() {
        let f = lights_fixture("typing-host-effect");
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(
            f.b.call("start_multicolor", &[json!("wave"), json!([[120, 90, 30]])])["ok"],
            true
        );
        let count = f.count();
        f.off();
        assert!(f.b.fx_lock().as_ref().unwrap().is_running());
        assert!(!f.b.sess().carrier_on);
        let log = f.d.writes.lock().unwrap();
        assert!(
            !log[count..].iter().any(|w| matches!(w, Write::Light(_) | Write::StreamStop)),
            "leaving must leave the host effect in control of lighting"
        );
    }

    #[test]
    fn status_bars_stay_under_the_typing_colours_and_return_after_leaving() {
        let f = lights_fixture("typing-bars");
        assert_eq!(f.enable()["ok"], true);
        f.b.typing_event(TypingEvent::Lights(vec![]));
        assert_eq!(f.b.call("set_overlay", &[json!("cpu"), json!(true)])["ok"], true);
        let layer = f.b.ov.lock().unwrap().as_ref().unwrap().mgr.layer.clone();
        let number = layer.rows()["cpu"][0] as i64;
        wait_frame(&f, |frame| frame.get(&number).is_some_and(|rgb| *rgb != [7, 11, 13]));
        f.off();
        wait_frame(&f, |frame| frame.get(&number).is_some_and(|rgb| *rgb != [0; 3]));
        assert_eq!(f.b.call("set_overlay", &[json!("cpu"), json!(false)])["ok"], true);
    }

    // ---- the settings: lights, guard, Fn keys, actuation ----

    fn opts(sug: bool, light_guard: bool, flash: bool, guard: bool) -> TypingOptions {
        TypingOptions { light_suggestions: sug, light_guard, light_flash: flash, guard }
    }

    /// The options nobody set: key hints and the colour flash off, the Enter guard and its light on, the Fn keys on.
    fn defaults() -> Value {
        json!({"lights": {"suggestions": false, "guard": true, "flash": false}, "guard": true, "fnKeys": true,
               "actuationMm": 2.0})
    }

    /// A fresh app instance on the same settings folder (nothing in memory carries over).
    fn reopened(f: &Fixture) -> (Arc<Bridge>, Arc<FakeHost>) {
        f.restart(win60_hw(f.d.clone()))
    }

    #[test]
    fn the_options_default_to_hints_off_flash_off_guard_on_and_nothing_is_written_until_one_is_set() {
        let f = Fixture::new("typing-opt-defaults", true);
        let status = f.status();
        assert_eq!(status["options"], defaults());
        assert_eq!(status["actuationRange"], json!({"min": 0.5, "max": 3.4}));
        assert!(status["error"].is_null());
        let before = f.saved();
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["options"], defaults());
        assert!(f.saved()["typing"].get("options").is_none(), "enabling alone must not store options");
        assert_ne!(f.saved(), before);
        assert_eq!(f.host.last_options(), Some(TypingOptions::default()));
        assert_eq!(f.host.last_options(), Some(opts(false, true, false, true)));
    }

    #[test]
    fn explicitly_saved_options_are_respected_even_where_they_equal_the_old_all_on_defaults() {
        let f = Fixture::new("typing-opt-explicit", true);
        f.edit(|s| {
            s["typing"] = json!({"enabled": false, "options": {"lights": {"suggestions": true, "flash": true}}});
        });
        let status = f.status();
        assert_eq!(status["options"]["lights"], json!({"suggestions": true, "guard": true, "flash": true}));
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.host.last_options(), Some(opts(true, true, true, true)));
        // Setting another option keeps what was set, and adds nothing else.
        assert_eq!(f.set(json!({"guard": false}))["ok"], true);
        assert_eq!(
            f.saved()["typing"]["options"],
            json!({"lights": {"suggestions": true, "flash": true}, "guard": false})
        );
    }

    #[test]
    fn each_light_switch_round_trips_and_survives_a_restart() {
        let f = Fixture::new("typing-opt-lights", true);
        // The other way round from each one's default (hints off, guard light on, flash off).
        for (key, i, to) in [("suggestions", 0, true), ("guard", 1, false), ("flash", 2, true)] {
            let r = f.set(json!({"lights": {key: to}}));
            assert_eq!(r["ok"], true, "{r}");
            let mut want = [false, true, false];
            want[i] = to;
            assert_eq!(
                r["options"]["lights"],
                json!({"suggestions": want[0], "guard": want[1], "flash": want[2]})
            );
            assert_eq!(f.status()["options"]["lights"], r["options"]["lights"]);
            assert_eq!(f.saved()["typing"]["options"]["lights"][key], to);
            assert_eq!(f.host.last_options(), Some(opts(want[0], want[1], want[2], true)));
            // Another app instance reads the same.
            let (b, _) = reopened(&f);
            assert_eq!(b.call("typing_status", &[])["options"]["lights"], r["options"]["lights"]);
            assert_eq!(f.set(json!({"lights": {key: !to}}))["ok"], true);
        }
        // Several at once, and the others stay as they were.
        let r = f.set(json!({"lights": {"suggestions": true, "flash": true}}));
        assert_eq!(r["options"]["lights"], json!({"suggestions": true, "guard": true, "flash": true}));
        assert_eq!(f.host.last_options(), Some(opts(true, true, true, true)));
        // Only the lights changed: guard and fnKeys are as they were.
        assert_eq!(r["options"]["guard"], true);
        assert_eq!(r["options"]["fnKeys"], true);
    }

    #[test]
    fn the_enter_guard_switch_round_trips_and_survives_a_restart() {
        let f = Fixture::new("typing-opt-guard", true);
        let r = f.set(json!({"guard": false}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["options"]["guard"], false);
        assert_eq!(f.saved()["typing"]["options"]["guard"], false);
        assert!(f.saved()["typing"]["options"].get("lights").is_none(), "only what was set is stored");
        assert_eq!(f.host.last_options(), Some(opts(false, true, false, false)));
        let (b, _) = reopened(&f);
        assert_eq!(b.call("typing_status", &[])["options"]["guard"], false);
        assert_eq!(f.set(json!({"guard": true}))["options"]["guard"], true);
        assert_eq!(f.host.last_options(), Some(TypingOptions::default()));
        // Once set, it is stored, even back at the default; nothing else is.
        assert_eq!(f.saved()["typing"]["options"], json!({"guard": true}));
    }

    #[test]
    fn the_options_are_kept_by_every_save_of_the_typing_block() {
        let f = Fixture::win60("typing-opt-kept");
        assert_eq!(f.set(json!({"lights": {"flash": true}, "guard": false}))["ok"], true);
        let stored = f.saved()["typing"]["options"].clone();
        // enable (and the Fn record save), disable, enable again: each load -> modify -> save keeps them.
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.saved()["typing"]["options"], stored);
        assert!(!f.fn_record().is_null());
        assert_eq!(f.disable()["ok"], true);
        assert_eq!(f.saved()["typing"]["options"], stored);
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.saved()["typing"]["options"], stored);
        assert_eq!(f.status()["options"]["guard"], false);
    }

    #[test]
    fn options_can_be_stored_with_the_assist_off_and_reach_the_thread_when_it_goes_on() {
        let f = Fixture::new("typing-opt-while-off", true);
        let r = f.set(json!({"lights": {"suggestions": false}, "guard": false, "fnKeys": false, "actuationMm": 1.4}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["enabled"], false);
        assert!(!f.host.is_active());
        f.unchanged();
        let saved = f.saved();
        assert_eq!(saved["typing"]["enabled"].as_bool().unwrap_or(false), false);
        assert_eq!(saved["writing"]["actuationMm"], 1.4);
        // A new run: the thread has none yet; switching on hands over the stored ones before the hook goes in.
        let (b, host) = reopened(&f);
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert_eq!(host.last_options(), None, "nothing is handed over while the assist is off");
        assert_eq!(b.call("typing_set", &[json!({"enabled": true})])["ok"], true);
        assert_eq!(host.last_options(), Some(opts(false, true, false, false)));
        assert_eq!(*host.active_log.lock().unwrap(), [true]);
        // Neither the suggestion choice nor the options need writing mode on.
        assert_eq!(b.call("typing_set", &[json!({"enabled": false})])["ok"], true);
        assert_eq!(b.call("typing_set", &[json!({"mode": "tab"})])["ok"], true);
        assert_eq!(b.call("typing_set", &[json!({"guard": true})])["ok"], true);
    }

    #[test]
    fn the_thread_gets_the_saved_options_at_start() {
        let f = Fixture::new("typing-opt-start", true);
        f.edit(|s| {
            s["typing"] = json!({"enabled": true,
                                 "options": {"lights": {"flash": true, "suggestions": true}, "guard": false}});
        });
        let (b, host) = reopened(&f);
        b.typing_start();
        assert_eq!(host.last_options(), Some(opts(true, true, true, false)));
        assert!(host.is_active());
        assert_eq!(b.call("typing_status", &[])["options"]["lights"]["flash"], true);
        // Not handed over again when nothing changed.
        let calls = host.option_calls.load(Ordering::SeqCst);
        b.typing_event(TypingEvent::Game);
        assert_eq!(host.option_calls.load(Ordering::SeqCst), calls);
    }

    #[test]
    fn a_wrongly_typed_stored_option_is_on_and_the_status_warns() {
        let f = Fixture::new("typing-opt-invalid-stored", true);
        let saved = f.edit(|s| {
            s["typing"] = json!({"enabled": false, "options": {"guard": "no", "lights": {"flash": true, "guard": 3}}});
        });
        let status = f.status();
        assert_eq!(status["options"]["guard"], true);
        assert_eq!(status["options"]["lights"], json!({"suggestions": false, "guard": true, "flash": true}));
        assert!(status["error"].as_str().is_some_and(|e| e.contains("invalid typing settings")), "{status}");
        // Reading changes nothing on disk.
        assert_eq!(f.saved(), saved);
        // An options block that is not an object is all defaults, with the warning.
        f.edit(|s| s["typing"]["options"] = json!("loud"));
        assert_eq!(f.status()["options"]["guard"], true);
        assert!(f.status()["error"].is_string());
        // Setting one repairs the block: what was valid stays, the wrong values go, only what was set is added.
        f.edit(|s| s["typing"]["options"] = json!({"guard": "no", "lights": {"flash": true, "guard": 3}}));
        assert_eq!(f.set(json!({"guard": false}))["ok"], true);
        assert_eq!(f.saved()["typing"]["options"], json!({"guard": false, "lights": {"flash": true}}));
        assert!(f.status()["error"].is_null());
    }

    #[test]
    fn bad_option_values_are_refused_whole_and_nothing_is_saved_or_applied() {
        let f = Fixture::new("typing-opt-bad", true);
        let saved = f.saved();
        let status = f.status();
        let bad = [
            json!({"lights": "on"}),
            json!({"lights": []}),
            json!({"lights": {"bogus": true}}),
            json!({"lights": {"suggestions": true, "bogus": true}}),
            json!({"lights": {"flash": "no"}}),
            json!({"lights": {"guard": 0}}),
            json!({"guard": 1}),
            json!({"guard": "false"}),
            json!({"fnKeys": "false"}),
            json!({"fnKeys": []}),
            json!({"actuationMm": 0.4}),
            json!({"actuationMm": 3.5}),
            json!({"actuationMm": -2}),
            json!({"actuationMm": 1.0e308}),
            json!({"actuationMm": "NaN"}),
            json!({"actuationMm": "Infinity"}),
            json!({"actuationMm": "2"}),
            json!({"actuationMm": true}),
            json!({"actuationMm": [2.0]}),
            // Atomic: a good field next to a bad one applies neither.
            json!({"guard": false, "actuationMm": 9}),
            json!({"lights": {"flash": false}, "fnKeys": "x"}),
            json!({"guard": false, "lights": {"bogus": 1}}),
            json!({"enabled": true, "guard": false, "actuationMm": 0.1}),
            json!({"mode": "ghost", "guard": 5}),
        ];
        for patch in bad {
            let r = f.set(patch.clone());
            assert_eq!(r["ok"], false, "{patch}");
            assert!(r["error"].as_str().is_some_and(|e| e.len() > 8), "{patch}: {r}");
            assert_eq!(f.saved(), saved, "{patch}");
            assert_eq!(f.status(), status, "{patch}");
            assert_eq!(f.host.last_options(), None, "{patch}");
            assert!(!f.host.is_active(), "{patch}");
        }
        f.unchanged();
        // The limits themselves are fine.
        assert_eq!(f.set(json!({"actuationMm": 0.5}))["options"]["actuationMm"], 0.5);
        assert_eq!(f.set(json!({"actuationMm": 3.4}))["options"]["actuationMm"], 3.4);
        // null means "not given".
        assert_eq!(f.set(json!({"guard": null, "lights": null, "fnKeys": null, "actuationMm": null}))["ok"], true);
    }

    #[test]
    fn options_that_cannot_be_read_or_saved_are_an_error_and_change_nothing() {
        let f = Fixture::new("typing-opt-io", true);
        let saved = f.saved();
        // Cannot be saved.
        let block = f.b.udd.join(format!("settings.json.{}.tmp", std::process::id()));
        std::fs::create_dir(&block).unwrap();
        for patch in [json!({"guard": false}), json!({"actuationMm": 1.0}), json!({"lights": {"flash": false}})] {
            let r = f.set(patch.clone());
            assert_eq!(r["ok"], false, "{patch}");
            assert!(r["error"].as_str().is_some_and(|e| e.contains("save")), "{r}");
            assert_eq!(r["options"], defaults(), "the status still says what is stored");
        }
        assert_eq!(f.host.last_options(), None);
        std::fs::remove_dir(&block).unwrap();
        assert_eq!(f.saved(), saved);
        // Cannot be read: an error, never "defaults then overwrite".
        let original = f.break_settings();
        for patch in [json!({"guard": false}), json!({"actuationMm": 1.0})] {
            let r = f.set(patch.clone());
            assert_eq!(r["ok"], false, "{patch}");
            assert!(r["error"].as_str().is_some_and(|e| e.contains("settings")), "{r}");
        }
        assert_eq!(std::fs::read_to_string(&f.d.settings).unwrap(), "{ not json");
        f.fix_settings(&original);
        assert_eq!(f.saved(), saved);
    }

    #[test]
    fn the_actuation_is_stored_beside_the_restore_record_and_leaves_rapid_trigger_alone() {
        let f = Fixture::new("typing-opt-act-store", true);
        f.edit(|s| s["writing"] = json!({"rapidTrigger": true, "note": "mine"}));
        let r = f.set(json!({"actuationMm": 2.75}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["options"]["actuationMm"], 2.75);
        let writing = f.saved()["writing"].clone();
        assert_eq!(writing, json!({"rapidTrigger": true, "note": "mine", "actuationMm": 2.75}));
        // The assist uses it, with the rapid-trigger choice as it was.
        assert_eq!(f.enable()["ok"], true);
        assert!(f.keys().values().all(|t| *t == detail(12, 2.75, 0.30, 0.30)));
        assert_eq!(f.disable()["ok"], true);
        f.restored();
        let (b, _) = reopened(&f);
        assert_eq!(b.call("typing_status", &[])["options"]["actuationMm"], 2.75);
    }

    #[test]
    fn a_new_actuation_while_the_mode_is_on_puts_the_board_back_and_enters_again_with_it() {
        let f = Fixture::new("typing-opt-act-live", true);
        assert_eq!(f.enable()["ok"], true);
        let record = f.record();
        assert!(f.keys().values().all(|t| t.mode == 0 && t.travel_mm == 2.0));
        let r = f.set(json!({"actuationMm": 1.2}));
        assert_eq!(r["ok"], true, "{r}");
        // Already back in the mode when the answer comes, with the new value, and the user's own values still owed.
        assert_eq!(r["actuation"], "applied");
        assert!(f.keys().values().all(|t| t.mode == 0 && t.travel_mm == 1.2), "{:?}", f.keys());
        assert_eq!(f.record()["keys"], record["keys"]);
        assert_eq!(f.saved()["writing"]["actuationMm"], 1.2);
        // The keyboard went back in between, as for any user operation.
        assert!(f.d.writes.lock().unwrap().iter().any(|w| matches!(w, Write::Trigger(_, 13, 0.8, ..))));
        // Same value again: nothing is written.
        let n = f.count();
        assert_eq!(f.set(json!({"actuationMm": 1.2}))["ok"], true);
        assert_eq!(f.count(), n);
        // Leaving brings the user's original values back, not the typing ones.
        assert_eq!(f.disable()["ok"], true);
        f.restored();
    }

    #[test]
    fn a_new_actuation_through_the_tray_path_and_the_event_pump_re_enters_the_same_way() {
        let f = Fixture::new("typing-opt-act-event", true);
        assert_eq!(f.enable()["ok"], true);
        f.b.typing_event(TypingEvent::Set(json!({"actuationMm": 0.9})));
        assert!(f.keys().values().all(|t| t.mode == 0 && t.travel_mm == 0.9), "{:?}", f.keys());
        assert_eq!(f.status()["actuation"], "applied");
        assert!(f.status()["error"].is_null());
        // A refusal from there is kept for the status.
        f.b.typing_event(TypingEvent::Set(json!({"actuationMm": 9})));
        assert!(f.status()["error"].as_str().is_some_and(|e| e.contains("actuationMm")));
        assert!(f.keys().values().all(|t| t.travel_mm == 0.9));
    }

    #[test]
    fn the_actuation_chosen_with_writing_mode_off_is_only_stored() {
        let f = Fixture::new("typing-opt-act-off", true);
        assert_eq!(f.set(json!({"actuationMm": 1.0}))["ok"], true);
        f.unchanged();
        assert_eq!(f.enable()["ok"], true);
        assert!(f.keys().values().all(|t| t.travel_mm == 1.0));
        f.off();
        f.restored();
        let n = f.count();
        assert_eq!(f.set(json!({"actuationMm": 3.0}))["ok"], true);
        assert_eq!(f.count(), n, "off: the board is the user's");
        assert_eq!(f.keys(), f.initial);
        // The suggestion choice is stored too, and changes nothing on the board while off.
        assert_eq!(f.set(json!({"mode": "ghost"}))["ok"], true);
        assert_eq!(f.keys(), f.initial);
        assert_eq!(f.enable()["ok"], true);
        assert!(f.keys().values().all(|t| t.travel_mm == 3.0));
        assert_eq!(f.disable()["ok"], true);
        f.restored();
    }

    #[test]
    fn a_failed_leave_for_a_new_actuation_changes_nothing() {
        let f = Fixture::new("typing-opt-act-leave-fails", true);
        assert_eq!(f.enable()["ok"], true);
        let (keys, record) = (f.keys(), f.record());
        f.d.discard_trigger_write.store(true, Ordering::SeqCst);
        let r = f.set(json!({"actuationMm": 1.1, "guard": false}));
        assert_eq!(r["ok"], false, "{r}");
        // The option stored first was put back, the actuation was not stored.
        assert_eq!(r["options"]["guard"], true);
        assert_eq!(f.saved()["writing"]["actuationMm"].as_f64().unwrap_or(2.0), 2.0);
        assert!(f.saved()["typing"].get("options").is_none(), "the options block is as it was: absent");
        assert_eq!(f.record(), record);
        // The board is as the failed restore left it (as for disabling): the record is kept for the retry.
        assert_ne!(f.keys(), keys);
        assert_eq!(f.host.last_options(), Some(TypingOptions::default()));
    }

    #[test]
    fn switching_the_fn_keys_off_undoes_the_patch_at_once_and_nothing_puts_it_back() {
        let f = Fixture::win60("typing-opt-fn-off");
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["fnKeys"], "applied");
        assert_ne!(f.fn_layer(), f.fn_original);
        let r = f.set(json!({"fnKeys": false}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["fnKeys"], "disabled");
        assert!(r["toggleKey"].is_null());
        assert_eq!(r["options"]["fnKeys"], false);
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_record().is_null());
        assert_eq!(f.saved()["typing"]["options"]["fnKeys"], false);
        // The assist itself keeps running.
        assert!(f.host.is_active());
        assert_eq!(r["enabled"], true);
        let writes = f.fn_writes.lock().unwrap().len();
        // Later syncs, a mode change and a reconnect do not apply it again.
        f.resync();
        assert_eq!(f.set(json!({"mode": "tab"}))["ok"], true);
        f.b.typing_event(TypingEvent::Tick);
        assert_eq!(f.b.call("disconnect", &[])["ok"], true);
        assert_eq!(f.b.call("connect", &[])["ok"], true);
        let (b, host) = reopened(&f);
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert!(host.is_active());
        assert_eq!(f.fn_writes.lock().unwrap().len(), writes);
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_record().is_null());
        assert_eq!(f.status()["fnKeys"], "disabled");
        assert_eq!(b.call("typing_status", &[])["fnKeys"], "disabled");
        // Back on: applied again, with a record.
        let r = f.set(json!({"fnKeys": true}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["fnKeys"], "applied");
        assert_eq!(r["toggleKey"], "Fn+B");
        assert_ne!(f.fn_layer(), f.fn_original);
        assert!(!f.fn_record().is_null());
        assert_eq!(f.saved()["typing"]["options"]["fnKeys"], true);
    }

    #[test]
    fn a_fn_undo_that_fails_keeps_the_option_on_and_says_why() {
        let f = Fixture::win60("typing-opt-fn-undo-fails");
        assert_eq!(f.enable()["ok"], true);
        let (record, layer) = (f.fn_record(), f.fn_layer());
        f.mem.as_ref().unwrap().lock().unwrap().ignore_fn_writes = true;
        let r = f.set(json!({"fnKeys": false, "guard": false}));
        assert_eq!(r["ok"], false, "{r}");
        assert!(r["error"].is_string());
        assert_eq!(r["options"]["fnKeys"], true);
        assert_eq!(r["options"]["guard"], true, "the rest of the patch is not applied either");
        assert_eq!(r["fnKeys"], "applied");
        assert_eq!(f.fn_record(), record);
        assert_eq!(f.fn_layer(), layer);
        assert!(f.saved()["typing"].get("options").is_none());
        // Once the firmware takes it, the same request works.
        f.mem.as_ref().unwrap().lock().unwrap().ignore_fn_writes = false;
        let r = f.set(json!({"fnKeys": false}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(f.fn_layer(), f.fn_original);
    }

    #[test]
    fn switching_the_fn_keys_off_over_a_key_the_user_changed_turns_off_and_keeps_the_record() {
        let f = Fixture::win60("typing-opt-fn-off-changed");
        assert_eq!(f.enable()["ok"], true);
        let record = f.fn_record();
        let index = record["record"]["entries"][0]["index"].as_u64().unwrap() as usize;
        let applied = f.fn_layer()[index * 4..index * 4 + 4].to_vec();
        let set_entry = |entry: &[u8]| {
            f.mem.as_ref().unwrap().lock().unwrap().fn_layer[index * 4..index * 4 + 4].copy_from_slice(entry);
        };
        set_entry(&[0x10, 0x04, 0, 0]);
        let changed = f.fn_layer();
        let writes = f.fn_writes.lock().unwrap().len();
        let r = f.set(json!({"fnKeys": false}));
        assert_eq!(r["ok"], false, "{r}");
        assert!(r["error"].as_str().is_some_and(|e| e.contains("left as they are")), "{r}");
        assert_eq!(r["options"]["fnKeys"], false);
        assert_eq!(r["fnKeys"], "disabled");
        assert_eq!(f.saved()["typing"]["options"]["fnKeys"], false);
        // Later syncs, a mode change and reconnects write nothing and keep the record.
        f.resync();
        assert_eq!(f.set(json!({"mode": "tab"}))["ok"], true);
        assert_eq!(f.b.call("disconnect", &[])["ok"], true);
        assert_eq!(f.b.call("connect", &[])["ok"], true);
        let (b, host) = reopened(&f);
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert!(host.is_active());
        assert_eq!(f.fn_writes.lock().unwrap().len(), writes);
        assert_eq!(f.fn_layer(), changed);
        assert_eq!(f.fn_record(), record);
        assert_eq!(b.call("typing_status", &[])["fnKeys"], "disabled");
        // With the key back as Aether set it, the owed undo happens on the next connect.
        set_entry(&applied);
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_record().is_null());
    }

    #[test]
    fn a_wrongly_typed_writing_preference_leaves_the_other_one_in_use() {
        for (n, (stored, mode, travel)) in [
            (json!({"actuationMm": 1.4, "rapidTrigger": "yes"}), 0, 1.4),
            (json!({"actuationMm": "deep", "rapidTrigger": true}), 12, 2.0),
        ]
        .into_iter()
        .enumerate()
        {
            let f = Fixture::new(&format!("typing-opt-prefs-{n}"), true);
            f.edit(|s| s["writing"] = stored.clone());
            let status = f.status();
            assert_eq!(status["options"]["actuationMm"], travel);
            assert!(status["error"].as_str().is_some_and(|e| e.contains("invalid writing settings")), "{status}");
            assert_eq!(f.enable()["ok"], true);
            assert!(f.keys().values().all(|t| t.mode == mode && t.travel_mm == travel), "{:?}", f.keys());
            assert_eq!(f.record()["keys"].as_object().map(|k| k.len()), Some(f.initial.len()));
            assert_eq!(f.disable()["ok"], true);
            f.restored();
        }
    }

    #[test]
    fn with_the_fn_keys_off_an_owed_record_is_undone_on_connect_and_nothing_is_applied() {
        let f = Fixture::win60("typing-opt-fn-owed");
        assert_eq!(f.enable()["ok"], true);
        assert_ne!(f.fn_layer(), f.fn_original);
        // A crash after the option was written but before the undo: record and patch are still there.
        f.edit(|s| s["typing"]["options"] = json!({"fnKeys": false}));
        let (b, host) = reopened(&f);
        assert_eq!(b.call("connect", &[])["ok"], true);
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_record().is_null());
        assert!(host.is_active(), "the assist itself is on");
        assert_eq!(b.call("typing_status", &[])["fnKeys"], "disabled");
    }

    #[test]
    fn the_fn_keys_switched_off_while_offline_are_undone_when_the_keyboard_is_back() {
        let f = Fixture::win60("typing-opt-fn-offline");
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.b.call("disconnect", &[])["ok"], true);
        assert_eq!(f.set(json!({"fnKeys": false}))["ok"], true);
        assert!(!f.fn_record().is_null());
        assert_eq!(f.b.call("connect", &[])["ok"], true);
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_record().is_null());
        assert_eq!(f.status()["fnKeys"], "disabled");
    }

    #[test]
    fn fn_keys_stored_off_with_the_assist_off_are_never_patched() {
        let f = Fixture::win60("typing-opt-fn-stored-off");
        assert_eq!(f.set(json!({"fnKeys": false}))["ok"], true);
        assert_eq!(f.status()["fnKeys"], "off");
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(f.status()["fnKeys"], "disabled");
        assert_eq!(f.fn_layer(), f.fn_original);
        assert!(f.fn_writes.lock().unwrap().is_empty());
        assert!(f.fn_record().is_null());
        assert!(f.host.is_active());
    }

    #[test]
    fn status_and_settings_carry_only_the_documented_keys_and_no_text() {
        let f = Fixture::win60("typing-opt-no-text");
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(
            f.set(json!({"lights": {"flash": false}, "guard": false, "fnKeys": true, "actuationMm": 1.5}))["ok"],
            true
        );
        f.b.typing_event(TypingEvent::Lights(vec![("A", [1, 2, 3])]));
        let status = f.status();
        let mut keys: Vec<_> = status.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "actuation", "actuationRange", "available", "enabled", "error", "fnKeys", "gamePaused", "hookActive",
                "lights", "mode", "modeLabel", "ok", "options", "supported", "toggleKey"
            ]
        );
        let mut option_keys: Vec<_> = status["options"].as_object().unwrap().keys().cloned().collect();
        option_keys.sort();
        assert_eq!(option_keys, ["actuationMm", "fnKeys", "guard", "lights"]);
        let typing = f.saved()["typing"].clone();
        let mut stored: Vec<_> = typing.as_object().unwrap().keys().cloned().collect();
        stored.sort();
        assert_eq!(stored, ["enabled", "fn", "options"]);
        let mut stored: Vec<_> = typing["options"].as_object().unwrap().keys().cloned().collect();
        stored.sort();
        assert_eq!(stored, ["fnKeys", "guard", "lights"]);
        let mut writing: Vec<_> = f.saved()["writing"].as_object().unwrap().keys().cloned().collect();
        writing.sort();
        assert_eq!(writing, ["actuationMm", "rapidTrigger", "restore"]);
        // Every option value is a flag or the one number.
        fn leaves(v: &Value, out: &mut Vec<Value>) {
            match v {
                Value::Object(m) => m.values().for_each(|v| leaves(v, out)),
                v => out.push(v.clone()),
            }
        }
        let mut all = vec![];
        leaves(&status["options"], &mut all);
        leaves(&typing["options"], &mut all);
        assert!(all.iter().all(|v| v.is_boolean() || v.is_number()), "{all:?}");
    }

    // ---- nothing about the hook depends on the page ----

    #[test]
    fn the_hook_goes_in_once_and_stays_whatever_the_page_does_or_does_not_do() {
        let f = Fixture::win60("typing-page-independent");
        assert_eq!(f.enable()["ok"], true);
        assert_eq!(*f.host.active_log.lock().unwrap(), [true]);
        // No page activity at all: nothing happens on its own.
        std::thread::sleep(Duration::from_millis(50));
        assert!(f.host.is_active());
        assert_eq!(*f.host.active_log.lock().unwrap(), [true]);
        // A lot of unrelated page activity: polling, settings, lighting, board reads, option changes.
        for _ in 0..40 {
            assert_eq!(f.status()["hookActive"], true);
            assert_eq!(f.b.call("typing_status", &[])["ok"], true);
        }
        assert_eq!(f.call("save_settings", json!({"theme": "dark", "zoom": 1.1}))["ok"], true);
        assert_eq!(f.b.call("set_light", &[json!(0), json!(7), json!(11), json!(13)])["ok"], true);
        for method in ["status", "get_board", "list_boards", "games_status", "platform_info"] {
            let _ = f.b.call(method, &[]);
        }
        assert_eq!(f.set(json!({"guard": false}))["ok"], true);
        assert_eq!(f.set(json!({"lights": {"flash": false}, "actuationMm": 1.6}))["ok"], true);
        assert_eq!(f.set(json!({"mode": "tab"}))["ok"], true);
        f.b.typing_event(TypingEvent::Lights(vec![("A", [255, 0, 0])]));
        assert!(f.host.is_active());
        assert_eq!(f.status()["hookActive"], true);
        assert_eq!(*f.host.active_log.lock().unwrap(), [true], "only the switch moves the hook");
    }

    #[test]
    fn the_page_cannot_touch_the_typing_settings_and_a_page_that_closed_changes_nothing() {
        let f = Fixture::new("typing-page-cannot", true);
        assert_eq!(f.set(json!({"guard": false, "actuationMm": 1.3}))["ok"], true);
        assert_eq!(f.enable()["ok"], true);
        let saved = f.saved();
        // save_settings strips `typing` and `writing` as before, options included.
        assert_eq!(
            f.call(
                "save_settings",
                json!({"typing": {"enabled": false, "options": {"guard": true}}, "writing": {"actuationMm": 3.0}})
            )["ok"],
            true
        );
        assert_eq!(f.saved()["typing"], saved["typing"]);
        assert_eq!(f.saved()["writing"], saved["writing"]);
        // The window going away is the shell's business (`main.rs` hides it): no bridge method is involved, and
        // the bridge, asked later, still has the hook in.
        assert!(f.host.is_active());
        assert_eq!(*f.host.active_log.lock().unwrap(), [true]);
    }
}
