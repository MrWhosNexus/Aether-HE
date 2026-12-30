//! Tray residency (port of tray.py): closing the window hides it, a tray
//! icon brings it back, and its mini panel (`ui/tray_panel.html`) picks an
//! effect / speed through the main app (`window.__aetherTraySet`). The panel
//! never drives the board itself.
//!
//! The icon is written on Win32 directly (`Shell_NotifyIconW`): the cached
//! `tray-icon` crate is yanked and `muda` does not resolve offline.
//!
//! macOS has a menu bar item instead (mactray.rs); its menu is modelled here
//! ([`mac_menu`]) and has submenus in place of the mini panel.

use crate::bridge::{TypingMode, TypingNotice, TypingTray};
use serde_json::{json, Map, Value};

pub const APP_NAME: &str = "Aether HE";
pub const PANEL_W: i32 = 340;
pub const PANEL_H: i32 = 500;
pub const MINIMIZED_FLAG: &str = "--minimized";
pub const AUTOSTART_FLAG: &str = "--autostart";
pub const PREF_KEY: &str = "startMinimized";

/// The mini panel's own `window.pywebview.api`.
pub const PANEL_METHODS: &[&str] = &["get_state", "set_effect", "set_speed", "open_main", "hide_panel", "exit_app"];

/// Menu / icon commands the tray thread hands to the event loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayCmd {
    Open,
    Hide,
    /// The mini panel (Windows only).
    #[cfg_attr(not(windows), allow(dead_code))]
    Panel,
    Exit,
    /// Writing mode's switch.
    TypingToggle,
    /// One of the two suggestion choices.
    TypingMode(TypingMode),
    /// A lighting effect picked in the macOS menu (by id).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    SetEffect(String),
    /// A speed step picked in the macOS menu (0-100).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    SetSpeed(u8),
}

/// Menu command ids of the typing items (the tray's own are 1-4). 11 was the old "Off" item and is not used.
pub const ID_TYPING_TOGGLE: usize = 10;
pub const ID_TYPING_GHOST: usize = 12;
pub const ID_TYPING_TAB: usize = 13;

/// One line of the tray menu's typing part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuEntry {
    pub id: usize,
    pub label: String,
    pub checked: bool,
    pub enabled: bool,
}

/// Writing mode's lines in the tray menu: the switch, then the two suggestion choices (checked = the saved choice,
/// which can be changed while writing mode is off). There is no "Off" item: the switch is that. Nothing where the
/// feature does not exist (not Windows); the switch says so while a game has the hook out.
pub fn typing_menu(t: &TypingTray) -> Vec<MenuEntry> {
    if !t.supported {
        return Vec::new();
    }
    let switch = if t.paused { "Writing mode (paused: game running)" } else { "Writing mode" };
    let mut out = vec![MenuEntry { id: ID_TYPING_TOGGLE, label: switch.into(), checked: t.enabled, enabled: true }];
    for (id, mode) in [(ID_TYPING_GHOST, TypingMode::Ghost), (ID_TYPING_TAB, TypingMode::TabOnly)] {
        out.push(MenuEntry { id, label: format!("    {}", mode.label()), checked: t.mode == mode, enabled: true });
    }
    out
}

/// The command a menu id stands for.
pub fn typing_cmd(id: usize) -> Option<TrayCmd> {
    match id {
        ID_TYPING_TOGGLE => Some(TrayCmd::TypingToggle),
        ID_TYPING_GHOST => Some(TrayCmd::TypingMode(TypingMode::Ghost)),
        ID_TYPING_TAB => Some(TrayCmd::TypingMode(TypingMode::TabOnly)),
        _ => None,
    }
}

/// The `typing_set` patch a typing command means, given what the tray shows now.
pub fn typing_patch(cmd: TrayCmd, now: &TypingTray) -> Option<Value> {
    match cmd {
        TrayCmd::TypingToggle => Some(json!({"enabled": !now.enabled})),
        TrayCmd::TypingMode(mode) => Some(json!({"mode": mode.id()})),
        _ => None,
    }
}

/// The `__aetherTraySet` patch of a lighting command: the same path the mini panel's `set_effect` / `set_speed` take.
pub fn menu_patch(cmd: &TrayCmd) -> Option<Value> {
    let (method, arg) = match cmd {
        TrayCmd::SetEffect(id) => ("set_effect", json!(id)),
        TrayCmd::SetSpeed(v) => ("set_speed", json!(v)),
        _ => return None,
    };
    match panel_call(method, &[arg], &Map::new()).1 {
        PanelAction::Push(patch) => Some(patch),
        _ => None,
    }
}

/// One line of the macOS menu bar menu. A line without a command does nothing when picked.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacLine {
    Item { label: String, checked: bool, enabled: bool, cmd: Option<TrayCmd> },
    Submenu { label: String, enabled: bool, items: Vec<MacLine> },
    Separator,
}

#[cfg(any(target_os = "macos", test))]
const SPEED_STEPS: [u8; 5] = [0, 25, 50, 75, 100];

/// The menu bar menu, from what the page last synced (`state`), whether the window shows and [`typing_menu`].
#[cfg(any(target_os = "macos", test))]
pub fn mac_menu(state: &Map<String, Value>, visible: bool, typing: &[MenuEntry]) -> Vec<MacLine> {
    let item = |label: &str, checked: bool, enabled: bool, cmd: Option<TrayCmd>| {
        MacLine::Item { label: label.to_string(), checked, enabled, cmd }
    };
    let connected = state.get("connected").and_then(Value::as_bool).unwrap_or(false);
    let board = state.get("board").and_then(Value::as_str).filter(|b| !b.is_empty()).unwrap_or("Keyboard");
    let status = format!("{board} — {}", if connected { "Connected" } else { "Not connected" });

    let pattern = state.get("pattern").and_then(Value::as_str);
    let effects: Vec<MacLine> = state
        .get("effects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let id = e.get("id")?.as_str()?;
            let label = e.get("label").and_then(Value::as_str).unwrap_or(id);
            Some(item(label, pattern == Some(id), true, Some(TrayCmd::SetEffect(id.to_string()))))
        })
        .collect();
    let speed = state.get("speed").and_then(Value::as_f64).unwrap_or(60.0);
    let off = |v: &u8| (speed - f64::from(*v)).abs();
    let nearest = SPEED_STEPS.into_iter().min_by(|a, b| off(a).total_cmp(&off(b)));
    let speeds: Vec<MacLine> = SPEED_STEPS
        .into_iter()
        .map(|v| item(&format!("{v} %"), nearest == Some(v), true, Some(TrayCmd::SetSpeed(v))))
        .collect();

    // Why the two submenus cannot be used; without the effect list the page is not listening yet.
    let why = if effects.is_empty() {
        Some("waiting for the app")
    } else if !connected {
        Some("keyboard not connected")
    } else {
        None
    };
    let submenu = |name: &str, items: Vec<MacLine>| {
        let label = why.map_or_else(|| name.to_string(), |why| format!("{name} ({why})"));
        MacLine::Submenu { label, enabled: why.is_none(), items }
    };

    let mut out = vec![
        item(&status, false, false, None),
        item(&format!("Open {APP_NAME}"), false, true, Some(TrayCmd::Open)),
        item("Hide window", false, visible, Some(TrayCmd::Hide)),
        MacLine::Separator,
        submenu("Lighting", effects),
        submenu("Speed", speeds),
    ];
    if !typing.is_empty() {
        out.push(MacLine::Separator);
        out.extend(typing.iter().map(|e| item(&e.label, e.checked, e.enabled, typing_cmd(e.id))));
    }
    out.push(MacLine::Separator);
    out.push(item(&format!("Quit {APP_NAME}"), false, true, Some(TrayCmd::Exit)));
    out
}

pub fn wants_minimized(argv: &[String]) -> bool {
    argv.iter().any(|a| a == MINIMIZED_FLAG)
}

pub fn launched_at_login(argv: &[String]) -> bool {
    argv.iter().any(|a| a == AUTOSTART_FLAG)
}

/// The persisted "Start minimized" toggle (missing/corrupt -> false).
pub fn start_minimized_pref(settings: Option<&Value>) -> bool {
    settings.and_then(|s| s.get(PREF_KEY)).is_some_and(|v| match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Null => false,
    })
}

/// `--minimized` always; the toggle only for the sign-in autostart launch.
pub fn start_hidden(argv: &[String], settings: Option<&Value>) -> bool {
    wants_minimized(argv) || (launched_at_login(argv) && start_minimized_pref(settings))
}

/// Top-left of the mini panel: above/left of the cursor, clamped on screen;
/// no cursor -> bottom-right above a typical taskbar.
pub fn panel_position(screen_w: i32, screen_h: i32, cursor: Option<(i32, i32)>) -> (i32, i32) {
    let (w, h, margin) = (PANEL_W, PANEL_H, 12);
    let (x, y) = match cursor {
        None => (screen_w - w - margin, screen_h - h - 56),
        Some((cx, cy)) => (cx - w.div_euclid(2), cy - h - margin),
    };
    let x = x.min(screen_w - w - margin).max(margin);
    let y = y.min(screen_h - h - margin).max(margin);
    (x, y)
}

/// Tooltip: "Aether HE — <game>" (control characters dropped, 120 chars max).
pub fn tooltip(game: Option<&str>) -> String {
    let name: String = game.unwrap_or("").chars().filter(|c| *c >= ' ').collect();
    let name = name.trim();
    let t = if name.is_empty() { APP_NAME.to_string() } else { format!("{APP_NAME} — {name}") };
    t.chars().take(120).collect()
}

/// The message shown after a press of the shortcut: title, then one short line.
pub fn typing_notice(n: &TypingNotice) -> (&'static str, String) {
    match (&n.error, n.enabled) {
        (Some(why), _) => ("Writing mode could not change", why.clone()),
        (None, true) => ("Writing mode on", "Pause mid-word, then press Tab.".into()),
        (None, false) => ("Writing mode off", "Your keyboard is back to normal.".into()),
    }
}

/// Tooltip with writing mode's state: "Aether HE — <game> | Writing mode". Nothing is added while the feature is off
/// or does not exist.
pub fn tooltip_with_typing(game: Option<&str>, typing: &TypingTray) -> String {
    let base = tooltip(game);
    let extra = match (typing.supported && typing.enabled, typing.paused) {
        (false, _) => return base,
        (true, true) => "Writing paused (game)".to_string(),
        (true, false) => "Writing mode".to_string(),
    };
    // The game's name gives way, never the typing state.
    let room = 120usize.saturating_sub(extra.chars().count() + 3);
    format!("{} | {extra}", base.chars().take(room).collect::<String>())
}

/// `Api.tray_sync(state)`: the React app's mirror of what the panel shows.
pub fn merge_tray_state(cur: &mut Map<String, Value>, state: &Value) -> Value {
    let Some(st) = state.as_object() else {
        return json!({"ok": false, "error": "state must be an object"});
    };
    let speed = st.get("speed").cloned().unwrap_or_else(|| cur.get("speed").cloned().unwrap_or(json!(60)));
    let truthy = |v: Option<&Value>| match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    };
    let text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        other => other.to_string(),
    };
    let effects: Vec<Value> = st
        .get("effects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .filter(|e| truthy(e.get("id")))
        .map(|e| {
            let id = text(&e["id"]);
            let label = e.get("label").filter(|l| truthy(Some(l))).map(text).unwrap_or_else(|| id.clone());
            let icon = e.get("icon").filter(|l| truthy(Some(l))).map(text).unwrap_or_default();
            json!({"id": id, "label": label, "icon": icon})
        })
        .collect();
    cur.insert("pattern".into(), st.get("pattern").cloned().unwrap_or(Value::Null));
    cur.insert("speed".into(), speed);
    cur.insert("connected".into(), json!(truthy(st.get("connected"))));
    cur.insert("board".into(), st.get("board").cloned().unwrap_or(Value::Null));
    cur.insert("effects".into(), Value::Array(effects));
    json!({"ok": true})
}

/// `TrayController.state()` for the panel's `get_state`.
pub fn panel_state(cur: &Map<String, Value>) -> Value {
    let mut st = cur.clone();
    for (k, d) in [("effects", json!([])), ("pattern", Value::Null), ("speed", json!(60)),
                   ("connected", json!(false)), ("board", Value::Null)] {
        st.entry(k.to_string()).or_insert(d);
    }
    st.insert("appName".into(), json!(APP_NAME));
    let mut out = Map::new();
    out.insert("ok".into(), json!(true));
    out.extend(st);
    Value::Object(out)
}

/// What a panel call asks the event loop to do besides answering.
#[derive(Debug, Clone, PartialEq)]
pub enum PanelAction {
    None,
    /// `window.__aetherTraySet(patch)` in the main window (and mirror it).
    Push(Value),
    OpenMain,
    HidePanel,
    Exit,
}

/// The mini panel's `TrayApi` (pure part): the answer and the action.
pub fn panel_call(method: &str, args: &[Value], state: &Map<String, Value>) -> (Value, PanelAction) {
    match method {
        "get_state" => (panel_state(state), PanelAction::None),
        "set_effect" => {
            let id = match args.first() {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => "None".into(),
                Some(v) => v.to_string(),
            };
            (json!({"ok": true}), PanelAction::Push(json!({"pattern": id})))
        }
        "set_speed" => {
            let v = match args.first() {
                Some(Value::Number(n)) => n.as_f64(),
                Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
                Some(Value::Bool(b)) => Some(*b as i64 as f64),
                _ => None,
            };
            match v.filter(|f| f.is_finite()) {
                Some(f) => {
                    let v = (f.round_ties_even() as i64).clamp(0, 100);
                    (json!({"ok": true}), PanelAction::Push(json!({"speed": v})))
                }
                None => (json!({"ok": false, "error": "speed must be a number 0-100"}), PanelAction::None),
            }
        }
        "open_main" => (json!({"ok": true}), PanelAction::OpenMain),
        "hide_panel" => (json!({"ok": true}), PanelAction::HidePanel),
        "exit_app" => (json!({"ok": true}), PanelAction::Exit),
        other => (json!({"ok": false, "error": format!("unknown panel method {other}")}), PanelAction::None),
    }
}

#[cfg(windows)]
pub use win::{cursor_pos, Tray};

#[cfg(windows)]
mod win {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_REALTIME, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIM_ADD,
        NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const WM_TRAY: u32 = WM_APP + 1;
    const WM_TRAY_TIP: u32 = WM_APP + 2;
    const WM_TRAY_QUIT: u32 = WM_APP + 3;
    const WM_TRAY_NOTICE: u32 = WM_APP + 4;
    const ID_OPEN: usize = 1;
    const ID_HIDE: usize = 2;
    const ID_PANEL: usize = 3;
    const ID_EXIT: usize = 4;

    type Handler = Box<dyn Fn(TrayCmd) + Send + Sync>;
    static HANDLER: OnceLock<Handler> = OnceLock::new();
    static MAIN_VISIBLE: AtomicBool = AtomicBool::new(true);
    static HWND_TRAY: AtomicIsize = AtomicIsize::new(0);
    static TIP: Mutex<String> = Mutex::new(String::new());
    static NOTICE: Mutex<Option<(String, String)>> = Mutex::new(None);
    static TYPING_MENU: Mutex<Vec<MenuEntry>> = Mutex::new(Vec::new());
    static ICON: AtomicIsize = AtomicIsize::new(0);
    static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn cursor_pos() -> Option<(i32, i32)> {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: GetCursorPos writes one POINT.
        (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
    }

    fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
        // SAFETY: NOTIFYICONDATAW is plain data; zeroed is its documented init.
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = ICON.load(Ordering::SeqCst) as _;
        let tip = TIP.lock().unwrap().clone();
        for (i, c) in tip.encode_utf16().take(nid.szTip.len() - 1).enumerate() {
            nid.szTip[i] = c;
        }
        nid
    }

    fn add_icon(hwnd: HWND) -> bool {
        let nid = icon_data(hwnd);
        // SAFETY: nid is fully initialised for this window.
        unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 }
    }

    fn menu(hwnd: HWND) {
        // SAFETY: standard popup-menu sequence on the tray thread's own window.
        unsafe {
            let m = CreatePopupMenu();
            if m.is_null() {
                return;
            }
            let open = wide(&format!("Open {APP_NAME}"));
            let hide = wide("Hide window");
            let panel = wide("Mini mode");
            let exit = wide(&format!("Exit {APP_NAME}"));
            AppendMenuW(m, MF_STRING, ID_OPEN, open.as_ptr());
            let hide_flags = if MAIN_VISIBLE.load(Ordering::SeqCst) { MF_STRING } else { MF_STRING | MF_GRAYED };
            AppendMenuW(m, hide_flags, ID_HIDE, hide.as_ptr());
            AppendMenuW(m, MF_STRING, ID_PANEL, panel.as_ptr());
            let typing = TYPING_MENU.lock().unwrap().clone();
            let labels: Vec<Vec<u16>> = typing.iter().map(|e| wide(&e.label)).collect();
            if !typing.is_empty() {
                AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
                for (e, label) in typing.iter().zip(&labels) {
                    let mut flags = MF_STRING;
                    if e.checked {
                        flags |= MF_CHECKED;
                    }
                    if !e.enabled {
                        flags |= MF_GRAYED;
                    }
                    AppendMenuW(m, flags, e.id, label.as_ptr());
                }
            }
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(m, MF_STRING, ID_EXIT, exit.as_ptr());
            SetMenuDefaultItem(m, ID_PANEL as u32, 0);
            let (x, y) = cursor_pos().unwrap_or((0, 0));
            SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, x, y, 0, hwnd,
                                     std::ptr::null());
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(m);
            let c = match cmd as usize {
                ID_OPEN => Some(TrayCmd::Open),
                ID_HIDE => Some(TrayCmd::Hide),
                ID_PANEL => Some(TrayCmd::Panel),
                ID_EXIT => Some(TrayCmd::Exit),
                other => typing_cmd(other),
            };
            if let (Some(c), Some(h)) = (c, HANDLER.get()) {
                h(c);
            }
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_TRAY => {
                match (lp & 0xFFFF) as u32 {
                    WM_LBUTTONUP => {
                        if let Some(h) = HANDLER.get() {
                            h(TrayCmd::Panel);
                        }
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
                    _ => {}
                }
                0
            }
            WM_TRAY_TIP => {
                let nid = icon_data(hwnd);
                Shell_NotifyIconW(NIM_MODIFY, &nid);
                0
            }
            WM_TRAY_NOTICE => {
                let notice = NOTICE.lock().unwrap().take();
                if let Some((title, text)) = notice {
                    let mut nid = icon_data(hwnd);
                    // Realtime: a message that cannot be shown now is dropped, not shown late.
                    nid.uFlags |= NIF_INFO | NIF_REALTIME;
                    nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
                    for (i, c) in title.encode_utf16().take(nid.szInfoTitle.len() - 1).enumerate() {
                        nid.szInfoTitle[i] = c;
                    }
                    for (i, c) in text.encode_utf16().take(nid.szInfo.len() - 1).enumerate() {
                        nid.szInfo[i] = c;
                    }
                    Shell_NotifyIconW(NIM_MODIFY, &nid);
                }
                0
            }
            WM_TRAY_QUIT => {
                let nid = icon_data(hwnd);
                Shell_NotifyIconW(NIM_DELETE, &nid);
                DestroyWindow(hwnd);
                PostQuitMessage(0);
                0
            }
            m if Some(&m) == TASKBAR_CREATED.get() => {
                add_icon(hwnd); // Explorer restarted: put the icon back
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    /// The running tray icon (its own thread and message loop).
    pub struct Tray;

    impl Tray {
        /// Start the icon; `None` when it could not be created (closing then quits).
        pub fn start(icon_path: &std::path::Path, on_cmd: impl Fn(TrayCmd) + Send + Sync + 'static)
            -> Option<Tray> {
            if HANDLER.set(Box::new(on_cmd)).is_err() {
                return None; // one tray per process
            }
            *TIP.lock().unwrap() = tooltip(None);
            let path = wide(&icon_path.display().to_string());
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::Builder::new().name("aether-tray".into()).spawn(move || {
                // SAFETY: window class + message-only window owned by this thread.
                unsafe {
                    let inst = GetModuleHandleW(std::ptr::null());
                    let icon = LoadImageW(std::ptr::null_mut(), path.as_ptr(), IMAGE_ICON, 0, 0,
                                          LR_LOADFROMFILE | LR_DEFAULTSIZE);
                    ICON.store(icon as isize, Ordering::SeqCst);
                    let cls = wide("AetherHE.Tray");
                    let wc = WNDCLASSW {
                        style: 0,
                        lpfnWndProc: Some(wndproc),
                        cbClsExtra: 0,
                        cbWndExtra: 0,
                        hInstance: inst,
                        hIcon: std::ptr::null_mut(),
                        hCursor: std::ptr::null_mut(),
                        hbrBackground: std::ptr::null_mut(),
                        lpszMenuName: std::ptr::null(),
                        lpszClassName: cls.as_ptr(),
                    };
                    RegisterClassW(&wc);
                    let tb = wide("TaskbarCreated");
                    let _ = TASKBAR_CREATED.set(RegisterWindowMessageW(tb.as_ptr()));
                    let title = wide(APP_NAME);
                    // A hidden top-level window (not HWND_MESSAGE): it must
                    // receive the broadcast TaskbarCreated message.
                    let hwnd = CreateWindowExW(0, cls.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0,
                                               std::ptr::null_mut(), std::ptr::null_mut(), inst,
                                               std::ptr::null());
                    if hwnd.is_null() || icon.is_null() || !add_icon(hwnd) {
                        let _ = tx.send(false);
                        return;
                    }
                    HWND_TRAY.store(hwnd as isize, Ordering::SeqCst);
                    let _ = tx.send(true);
                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }).ok()?;
            rx.recv().ok().filter(|ok| *ok).map(|_| Tray)
        }

        pub fn set_main_visible(&self, on: bool) {
            MAIN_VISIBLE.store(on, Ordering::SeqCst);
        }

        /// What the typing lines of the menu say (read when the menu opens).
        pub fn set_typing(&self, entries: Vec<MenuEntry>) {
            *TYPING_MENU.lock().unwrap() = entries;
        }

        pub fn set_tooltip(&self, text: &str) {
            *TIP.lock().unwrap() = text.to_string();
            self.post(WM_TRAY_TIP);
        }

        /// A short silent message from the icon; the newest one wins.
        pub fn notify(&self, title: &str, text: &str) {
            *NOTICE.lock().unwrap() = Some((title.to_string(), text.to_string()));
            self.post(WM_TRAY_NOTICE);
        }

        fn post(&self, msg: u32) {
            let h = HWND_TRAY.load(Ordering::SeqCst);
            if h != 0 {
                // SAFETY: posting to our own live window; harmless if it is gone.
                unsafe { PostMessageW(h as HWND, msg, 0, 0) };
            }
        }

        /// Remove the icon and end the tray thread.
        pub fn remove(&self) {
            self.post(WM_TRAY_QUIT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_shortcut_message_is_short_and_says_the_new_state_or_the_reason() {
        let say = |enabled, error: Option<&str>| typing_notice(&TypingNotice { enabled, error: error.map(Into::into) });
        assert_eq!(say(true, None).0, "Writing mode on");
        assert_eq!(say(false, None).0, "Writing mode off");
        assert_eq!(say(false, Some("no hook")), ("Writing mode could not change", "no hook".to_string()));
    }

    #[test]
    fn hidden_start_rules_match_python() {
        let on = json!({"startMinimized": true});
        assert!(start_hidden(&argv(&["x", "--minimized"]), None));
        assert!(!start_hidden(&argv(&["x"]), Some(&on)), "a shortcut launch shows the window");
        assert!(start_hidden(&argv(&["x", "--autostart"]), Some(&on)));
        assert!(!start_hidden(&argv(&["x", "--autostart"]), Some(&json!({}))));
    }

    #[test]
    fn panel_position_is_clamped_like_python() {
        assert_eq!(panel_position(1920, 1080, None), (1920 - 340 - 12, 1080 - 500 - 56));
        assert_eq!(panel_position(1920, 1080, Some((1900, 1070))), (1920 - 340 - 12, 1070 - 500 - 12));
        assert_eq!(panel_position(1920, 1080, Some((5, 5))), (12, 12));
        assert_eq!(panel_position(1920, 1080, Some((1001, 900))), (1001 - 170, 388));
    }

    #[test]
    fn tray_sync_keeps_only_the_panel_fields() {
        let mut cur = Map::new();
        assert_eq!(merge_tray_state(&mut cur, &json!(3))["ok"], false);
        merge_tray_state(&mut cur, &json!({
            "pattern": "wave", "connected": 1, "board": "Aula Win60 HE",
            "effects": [{"id": "wave", "label": "Wave"}, {"label": "no id"}, 5, {"id": "neon", "icon": "n"}],
        }));
        assert_eq!(cur["speed"], 60);
        assert_eq!(cur["connected"], true);
        assert_eq!(cur["effects"], json!([
            {"id": "wave", "label": "Wave", "icon": ""}, {"id": "neon", "label": "neon", "icon": "n"},
        ]));
        merge_tray_state(&mut cur, &json!({"speed": 30}));
        assert_eq!((cur["speed"].clone(), cur["pattern"].clone()), (json!(30), Value::Null));
        let st = panel_state(&cur);
        assert_eq!((st["ok"].clone(), st["appName"].clone()), (json!(true), json!(APP_NAME)));
    }

    #[test]
    fn panel_calls_map_to_actions() {
        let st = Map::new();
        assert_eq!(panel_call("set_speed", &[json!(42.5)], &st).1, PanelAction::Push(json!({"speed": 42})));
        assert_eq!(panel_call("set_speed", &[json!(250)], &st).1, PanelAction::Push(json!({"speed": 100})));
        assert_eq!(panel_call("set_speed", &[json!("x")], &st).0["error"], "speed must be a number 0-100");
        assert_eq!(panel_call("set_effect", &[json!("ripple")], &st).1,
                   PanelAction::Push(json!({"pattern": "ripple"})));
        assert_eq!(panel_call("exit_app", &[], &st).1, PanelAction::Exit);
        assert_eq!(panel_call("get_state", &[], &st).0["speed"], 60);
    }

    fn typing(supported: bool, enabled: bool, mode: TypingMode, paused: bool) -> TypingTray {
        TypingTray { supported, enabled, mode, paused }
    }

    #[test]
    fn the_typing_menu_is_the_switch_then_the_two_suggestion_choices_with_no_off_item() {
        assert!(typing_menu(&typing(false, true, TypingMode::Ghost, false)).is_empty());
        let on = typing_menu(&typing(true, true, TypingMode::TabOnly, false));
        assert_eq!(on.iter().map(|e| e.id).collect::<Vec<_>>(), [ID_TYPING_TOGGLE, ID_TYPING_GHOST, ID_TYPING_TAB]);
        assert_eq!(on.iter().map(|e| e.checked).collect::<Vec<_>>(), [true, false, true]);
        assert!(on.iter().all(|e| e.enabled));
        assert_eq!(on[0].label, "Writing mode");
        assert_eq!(on[1].label.trim(), "Suggest automatically");
        assert_eq!(on[2].label.trim(), "Suggest when I press Tab");
        assert!(!on.iter().any(|e| e.label.contains("Off")), "the switch is the off item");
        // Off: the choices are still the user's to change, and the saved one stays checked.
        let off = typing_menu(&typing(true, false, TypingMode::Ghost, false));
        assert_eq!(off.iter().map(|e| (e.checked, e.enabled)).collect::<Vec<_>>(),
                   [(false, true), (true, true), (false, true)]);
        let game = typing_menu(&typing(true, true, TypingMode::Ghost, true));
        assert!(game[0].label.contains("paused"));
    }

    #[test]
    fn typing_commands_become_typing_set_patches() {
        let on = typing(true, true, TypingMode::Ghost, false);
        let off = typing(true, false, TypingMode::Ghost, false);
        assert_eq!(typing_cmd(ID_TYPING_TOGGLE), Some(TrayCmd::TypingToggle));
        assert_eq!(typing_cmd(ID_TYPING_TAB), Some(TrayCmd::TypingMode(TypingMode::TabOnly)));
        assert_eq!(typing_cmd(11), None, "the old Off item is gone");
        assert_eq!(typing_cmd(ID_EXIT_FOR_TEST), None);
        assert_eq!(typing_patch(TrayCmd::TypingToggle, &on), Some(json!({"enabled": false})));
        assert_eq!(typing_patch(TrayCmd::TypingToggle, &off), Some(json!({"enabled": true})));
        assert_eq!(typing_patch(TrayCmd::TypingMode(TypingMode::TabOnly), &on), Some(json!({"mode": "tab"})));
        assert_eq!(typing_patch(TrayCmd::TypingMode(TypingMode::Ghost), &off), Some(json!({"mode": "ghost"})));
        assert_eq!(typing_patch(TrayCmd::Exit, &on), None);
    }

    const ID_EXIT_FOR_TEST: usize = 4;

    fn synced(connected: bool, speed: u64) -> Map<String, Value> {
        let mut st = Map::new();
        merge_tray_state(&mut st, &json!({
            "pattern": "wave", "speed": speed, "connected": connected, "board": "Aula Win60 HE",
            "effects": [{"id": "static", "label": "Static"}, {"id": "wave", "label": "Wave"}],
        }));
        st
    }

    fn submenu<'a>(menu: &'a [MacLine], start: &str) -> (&'a str, bool, &'a [MacLine]) {
        menu.iter()
            .find_map(|l| match l {
                MacLine::Submenu { label, enabled, items } if label.starts_with(start) => {
                    Some((label.as_str(), *enabled, items.as_slice()))
                }
                _ => None,
            })
            .unwrap()
    }

    fn checked(items: &[MacLine]) -> Vec<&str> {
        items.iter()
            .filter_map(|l| match l {
                MacLine::Item { label, checked: true, .. } => Some(label.as_str()),
                _ => None,
            })
            .collect()
    }

    fn line(menu: &[MacLine], wanted: &str) -> (bool, Option<TrayCmd>) {
        menu.iter()
            .find_map(|l| match l {
                MacLine::Item { label, enabled, cmd, .. } if label == wanted => Some((*enabled, cmd.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no line {wanted}"))
    }

    #[test]
    fn the_menu_bar_menu_shows_the_board_and_checks_the_effect_and_nearest_speed() {
        let m = mac_menu(&synced(true, 60), true, &[]);
        assert_eq!(line(&m, "Aula Win60 HE — Connected"), (false, None));
        assert_eq!(line(&m, "Open Aether HE"), (true, Some(TrayCmd::Open)));
        assert_eq!(line(&m, "Hide window"), (true, Some(TrayCmd::Hide)));
        assert_eq!(line(&m, "Quit Aether HE"), (true, Some(TrayCmd::Exit)));
        assert_eq!(m.last(), Some(&MacLine::Item {
            label: "Quit Aether HE".into(), checked: false, enabled: true, cmd: Some(TrayCmd::Exit),
        }));
        let (label, enabled, effects) = submenu(&m, "Lighting");
        assert_eq!((label, enabled, effects.len(), checked(effects)), ("Lighting", true, 2, vec!["Wave"]));
        assert_eq!(checked(submenu(&m, "Speed").2), ["50 %"]);
        assert_eq!(checked(submenu(&mac_menu(&synced(true, 88), true, &[]), "Speed").2), ["100 %"]);
        assert!(!line(&mac_menu(&synced(true, 60), false, &[]), "Hide window").0);
    }

    #[test]
    fn the_lighting_submenus_say_why_they_are_disabled() {
        let m = mac_menu(&Map::new(), true, &[]);
        assert_eq!(line(&m, "Keyboard — Not connected"), (false, None));
        assert_eq!(submenu(&m, "Lighting").0, "Lighting (waiting for the app)");
        assert!(!submenu(&m, "Lighting").1 && !submenu(&m, "Speed").1);
        let off = mac_menu(&synced(false, 60), true, &[]);
        assert_eq!(submenu(&off, "Speed").0, "Speed (keyboard not connected)");
        assert!(!submenu(&off, "Lighting").1);
    }

    #[test]
    fn the_menu_bar_menu_carries_the_writing_mode_lines_and_their_commands() {
        let entries = typing_menu(&typing(true, true, TypingMode::TabOnly, false));
        let m = mac_menu(&Map::new(), true, &entries);
        assert_eq!(line(&m, "Writing mode"), (true, Some(TrayCmd::TypingToggle)));
        assert_eq!(line(&m, &entries[2].label), (true, Some(TrayCmd::TypingMode(TypingMode::TabOnly))));
    }

    #[test]
    fn menu_lighting_commands_become_the_panel_s_patches() {
        assert_eq!(menu_patch(&TrayCmd::SetEffect("wave".into())), Some(json!({"pattern": "wave"})));
        assert_eq!(menu_patch(&TrayCmd::SetSpeed(75)), Some(json!({"speed": 75})));
        assert_eq!(menu_patch(&TrayCmd::Open), None);
    }

    #[test]
    fn the_tooltip_says_writing_mode_is_on_and_keeps_it_when_the_game_name_is_long() {
        let g = Some("Halo");
        assert_eq!(tooltip_with_typing(g, &typing(true, false, TypingMode::Ghost, false)), "Aether HE — Halo");
        assert_eq!(tooltip_with_typing(None, &typing(false, true, TypingMode::Ghost, false)), "Aether HE");
        assert_eq!(tooltip_with_typing(None, &typing(true, true, TypingMode::TabOnly, false)),
                   "Aether HE | Writing mode");
        assert_eq!(tooltip_with_typing(g, &typing(true, true, TypingMode::Ghost, true)),
                   "Aether HE — Halo | Writing paused (game)");
        let long = tooltip_with_typing(Some(&"x".repeat(300)), &typing(true, true, TypingMode::Ghost, false));
        assert_eq!(long.chars().count(), 120);
        assert!(long.ends_with("| Writing mode"));
    }

    #[test]
    fn tooltip_names_the_game_safely() {
        assert_eq!(tooltip(None), "Aether HE");
        assert_eq!(tooltip(Some("  Halo\u{7}  ")), "Aether HE — Halo");
        assert_eq!(tooltip(Some(&"x".repeat(300))).chars().count(), 120);
    }
}
