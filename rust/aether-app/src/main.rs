//! Aether HE, Rust build: a tao window with a wry webview showing the existing
//! UI (`ui/index_runtime.html`, loaded as a `file://` page exactly like the
//! Python app), and `window.pywebview.api` answered by [`bridge::Bridge`].
//!
//! Settings stay where they are (design r3 §0.2): settings.json in the same
//! user data folder, and the same WebView2 profile folder, so the page's
//! localStorage (setup done, theme, zoom, layout) carries over.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backups;
mod boards;
mod bridge;
#[cfg(target_os = "macos")]
mod macipc;
mod resources;
mod single;
mod store;
mod tray;
#[cfg(windows)]
mod typing_host;
#[cfg(windows)]
mod winipc;

use bridge::Bridge;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Window, WindowBuilder};
use wry::{WebContext, WebView, WebViewBuilder};

enum UserEvent {
    /// A bridge call finished: `(call id, JSON answer)`.
    Reply(u64, String),
    /// Another launch asked us to come to the front.
    Show,
    /// The tray icon or its menu.
    Tray(tray::TrayCmd),
    /// A call from the tray mini panel: `(call id, method, args)`.
    Panel(u64, String, Vec<Value>),
    /// The detected game changed (None = none): the tray tooltip names it.
    Game(Option<String>),
    /// What the typing assist shows changed (switch, mode, game pause): the tray menu and tooltip follow.
    Typing(bridge::TypingTray),
    /// The writing mode shortcut was pressed: say what it did.
    TypingNotice(bridge::TypingNotice),
}

fn main() {
    if let Err(e) = run() {
        single::message_box("Aether HE", &e);
        eprintln!("aether-he: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let _instance = match single::acquire() {
        single::Instance::First(guard) => guard,
        single::Instance::Running { poked } => {
            // Said even when the poke worked: the copy that came to the front
            // may be the installed Python build, and a silent exit would look
            // like the Rust build "opened the old app".
            let shown = if poked { " Its window was brought to the front." } else { "" };
            return Err(format!(
                "Aether is already running (the Python or the Rust build).{shown} \
                 Exit it first (tray icon > Exit): both cannot share the keyboard or the settings."
            ));
        }
    };

    let res = resources::resource_dir().ok_or(
        "could not find ui/index_runtime.html and data/board_registry.json \
         (reinstall Aether; they must be next to the program)",
    )?;
    let reg = boards::Registry::load(&res)?;

    let udd = store::user_data_dir();
    std::fs::create_dir_all(&udd).map_err(|e| format!("{}: {e}", udd.display()))?;
    let settings = store::Settings::new(udd.clone());
    let has_profiles = settings
        .load()
        .ok()
        .flatten()
        .and_then(|s| s.get("profiles").and_then(Value::as_array).map(|p| !p.is_empty()))
        .unwrap_or(false);
    // Enumeration only (no device is opened): rank the attached boards like
    // Python's Api() so a multi-board machine drives the same one.
    let hw = bridge::RealHardware::new();
    let initial = Bridge::detect_initial(&reg, &hw);
    let bridge = Arc::new(Bridge::new(reg, settings, udd.clone(), Box::new(hw), initial));
    // An update that starts the installer / swap helper needs this process gone
    // (app_web.py: os._exit(0) 0.6 s after the reply). No-op under AETHER_SELFTEST markers.
    // The keyboard hook comes out first here too: the process is about to be replaced.
    {
        let weak = Arc::downgrade(&bridge);
        bridge.set_exit_handler(Arc::new(move || {
            if let Some(b) = weak.upgrade() {
                b.typing_shutdown();
            }
            aether_updater::spawn_delayed_exit();
        }));
    }
    bridge.updater().macos_note_launch();

    let index = resources::under(&res, resources::INDEX_HTML);
    let url = page_url(&index)?;
    // The bridge drives the keyboard and writes settings: only the bundled
    // page may reach it. The init scripts run in every document the webview
    // loads, so the webview never leaves that page (links open in the system
    // browser, dropped files are refused) and IPC from any other URL is dropped.
    let page = file_uri(&index);

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    {
        let p = proxy.clone();
        single::listen_for_show(move || {
            let _ = p.send_event(UserEvent::Show);
        });
    }

    let argv: Vec<String> = std::env::args().collect();
    let settings_now = bridge.load_settings_value();
    // Tray residency (Windows): closing hides; without an icon, closing quits.
    #[cfg(windows)]
    let tray_icon = {
        let p = proxy.clone();
        tray::Tray::start(&resources::under(&res, resources::TRAY_ICON), move |cmd| {
            let _ = p.send_event(UserEvent::Tray(cmd));
        })
    };
    #[cfg(not(windows))]
    let tray_icon: Option<NoTray> = None;
    bridge.tray_supported.store(tray_icon.is_some(), std::sync::atomic::Ordering::SeqCst);
    let hidden = tray_icon.is_some() && tray::start_hidden(&argv, settings_now.as_ref());
    if let Some(t) = &tray_icon {
        t.set_main_visible(!hidden);
    }

    let window = WindowBuilder::new()
        .with_visible(!hidden)
        .with_title("Aether")
        .with_inner_size(LogicalSize::new(1340.0, 900.0))
        .with_min_inner_size(LogicalSize::new(1160.0, 800.0))
        .build(&event_loop)
        .map_err(|e| format!("window: {e}"))?;

    // Game detection exists before the page loads (Python builds it in Api.__init__), so the
    // page's first games_sync / games_status find it. Polling starts below, once the tray exists.
    bridge.init_games();

    // The typing assist: the hook thread (Windows only; its events reach the bridge on a thread of their own, never
    // inside the hook), the tray following it, and the hook going in if the feature is on and no game runs.
    let (typing_tx, typing_rx) = std::sync::mpsc::channel::<bridge::TypingEvent>();
    #[cfg(windows)]
    match typing_host::RealTypingHost::start(typing_tx.clone()) {
        Ok(host) => bridge.set_typing_host(Arc::new(host)),
        Err(e) => eprintln!("aether-he: typing assist unavailable: {e}"),
    }
    {
        let p = proxy.clone();
        bridge.set_typing_listener(Arc::new(move |state| {
            let _ = p.send_event(UserEvent::Typing(state));
        }));
        let p = proxy.clone();
        bridge.set_typing_notice(Arc::new(move |notice| {
            let _ = p.send_event(UserEvent::TypingNotice(notice));
        }));
    }
    if let Err(e) = bridge.typing_pump(typing_rx) {
        eprintln!("aether-he: typing events unavailable: {e}");
    }
    bridge.typing_start();
    if let Some(t) = &tray_icon {
        tray_set_typing(t, tray::typing_menu(&bridge.typing_tray()));
    }

    let mut ctx = WebContext::new(Some(webview_profile_dir(&udd)));
    let ipc_proxy = proxy.clone();
    let ipc_bridge = bridge.clone();
    let (nav_page, ipc_page) = (page.clone(), page.clone());
    let builder = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_background_color((7, 8, 13, 255))
        .with_devtools(std::env::var("AETHER_DEBUG").as_deref() == Ok("1"))
        .with_initialization_script(csp_script())
        .with_initialization_script(bridge::shim_script())
        .with_initialization_script(bridge::KEY_SUPPRESSION_JS)
        .with_initialization_script(setup_done_fallback(has_profiles))
        .with_navigation_handler(move |to| same_page(&to, &nav_page))
        .with_new_window_req_handler(|to, _features| {
            if to.starts_with("https://") || to.starts_with("http://") {
                single::open_in_browser(&to);
            }
            wry::NewWindowResponse::Deny
        })
        .with_drag_drop_handler(|_| true) // never navigate to a dropped file
        ;
    // The page's bridge calls (`window.ipc.postMessage` from the shim). wry's own
    // WebView2 handler panics on a `file://` source (http::Uri rejects the empty
    // authority) and the panic aborts the process; its macOS handler drops the message
    // instead. So both register our own after the build (winipc.rs, macipc.rs).
    let ipc = main_ipc(ipc_page, ipc_bridge, ipc_proxy);
    // On macOS the page is loaded only once our handler is attached.
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_url(url);
    #[cfg(not(any(windows, target_os = "macos")))]
    let builder = builder.with_ipc_handler(move |req| ipc(&req.uri().to_string(), req.body()));
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        // Same switches as the Python build (app_web.main): keep timers at full
        // rate while hidden; no Edge pop-ups or SmartScreen over a local page.
        builder.with_browser_accelerator_keys(false).with_additional_browser_args(
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
             --disable-background-timer-throttling",
        )
    };
    let webview = builder.build(&window).map_err(|e| format!("webview: {e}"))?;
    #[cfg(windows)]
    winipc::attach(&webview, ipc)?;
    #[cfg(target_os = "macos")]
    {
        macipc::attach(&webview, ipc)?;
        webview.load_url(&url).map_err(|e| format!("page: {e}"))?;
    }
    // The macOS healthy marker is written when the page reports its UI mounted
    // (bridge `report_ui_ready`), not here: the page has not loaded yet.

    // Game detection (Windows; a no-op elsewhere). The tooltip is set on the event
    // loop's thread, where the tray lives.
    {
        let p = proxy.clone();
        let typing = typing_tx.clone();
        bridge.start_games(Some(Arc::new(move |name: Option<&str>| {
            let _ = p.send_event(UserEvent::Game(name.map(str::to_string)));
            // A game starting or ending takes the keyboard hook out or puts it back.
            let _ = typing.send(bridge::TypingEvent::Game);
        })));
    }

    let panel_html = resources::under(&res, resources::TRAY_PANEL_HTML);
    let mut panel: Option<(Window, WebView)> = None;
    let main_id = window.id();
    let mut game_name: Option<String> = None;
    event_loop.run(move |event, target, flow| {
        *flow = ControlFlow::Wait;
        let show_main = |t: &Option<_>| {
            window.set_visible(true);
            window.set_minimized(false);
            window.set_focus();
            if let Some(t) = t {
                tray_set_visible(t, true);
            }
            let _ = webview.evaluate_script(
                "window.dispatchEvent(new CustomEvent('aether:tray', {detail:{hidden:false}}))");
        };
        let hide_main = |t: &Option<_>| {
            window.set_visible(false);
            if let Some(t) = t {
                tray_set_visible(t, false);
            }
            let _ = webview.evaluate_script(
                "window.dispatchEvent(new CustomEvent('aether:tray', {detail:{hidden:true}}))");
        };
        let exit = |flow: &mut ControlFlow| {
            // The keyboard hook first, then the board (the typing mode puts it back in `disconnect`).
            bridge.typing_shutdown();
            // Stops the engine (the board keeps its last frame) and releases HID.
            bridge.stop_games();
            bridge.call("disconnect", &[]);
            bridge.stop_overlays();
            if let Some(t) = &tray_icon {
                tray_remove(t);
            }
            *flow = ControlFlow::Exit;
        };
        match event {
            Event::UserEvent(UserEvent::Reply(id, json)) => {
                // JSON is a JS expression; the page resolves the pending promise.
                let _ = webview.evaluate_script(&format!("window.__aetherReply({id}, {json})"));
            }
            Event::UserEvent(UserEvent::Show) => show_main(&tray_icon),
            Event::UserEvent(UserEvent::Game(name)) => {
                game_name = name;
                if let Some(t) = &tray_icon {
                    tray_set_tooltip(t, &tray::tooltip_with_typing(game_name.as_deref(), &bridge.typing_tray()));
                }
            }
            Event::UserEvent(UserEvent::Typing(state)) => {
                if let Some(t) = &tray_icon {
                    tray_set_typing(t, tray::typing_menu(&state));
                    tray_set_tooltip(t, &tray::tooltip_with_typing(game_name.as_deref(), &state));
                }
            }
            Event::UserEvent(UserEvent::TypingNotice(notice)) => {
                if let Some(t) = &tray_icon {
                    let (title, text) = tray::typing_notice(&notice);
                    tray_notify(t, title, &text);
                }
            }
            Event::UserEvent(UserEvent::Tray(cmd)) => match cmd {
                tray::TrayCmd::Open => {
                    hide_panel(&panel);
                    show_main(&tray_icon);
                }
                tray::TrayCmd::Hide => {
                    hide_panel(&panel);
                    hide_main(&tray_icon);
                }
                tray::TrayCmd::Panel => {
                    if panel.is_none() {
                        match build_panel(target, &mut ctx, &panel_html, proxy.clone()) {
                            Ok(p) => panel = Some(p),
                            Err(e) => eprintln!("aether-he: mini panel failed: {e}"),
                        }
                    }
                    if let Some((pw, pv)) = &panel {
                        place_panel(pw);
                        pw.set_visible(true);
                        pw.set_focus();
                        let _ = pv.evaluate_script("window.__aetherPanelRefresh && window.__aetherPanelRefresh()");
                    }
                }
                tray::TrayCmd::Exit => exit(flow),
                // Typing commands take the same path as the settings page, on the bridge's own thread: the
                // hook may take a moment to go in or out, and this thread must not wait for it.
                cmd @ (tray::TrayCmd::TypingToggle | tray::TrayCmd::TypingMode(_)) => {
                    if let Some(patch) = tray::typing_patch(cmd, &bridge.typing_tray()) {
                        let _ = typing_tx.send(bridge::TypingEvent::Set(patch));
                    }
                }
            },
            Event::UserEvent(UserEvent::Panel(id, method, args)) => {
                let (answer, action) = {
                    let st = bridge.tray_state.lock().unwrap();
                    tray::panel_call(&method, &args, &st)
                };
                match action {
                    tray::PanelAction::None => {}
                    tray::PanelAction::Push(patch) => {
                        // Mirror it now so the panel reflects it before the app's echo.
                        if let Some(m) = patch.as_object() {
                            bridge.tray_state.lock().unwrap().extend(m.clone());
                        }
                        let _ = webview.evaluate_script(&format!(
                            "window.__aetherTraySet && window.__aetherTraySet({patch})"));
                    }
                    tray::PanelAction::OpenMain => {
                        show_main(&tray_icon);
                        hide_panel(&panel);
                    }
                    tray::PanelAction::HidePanel => hide_panel(&panel),
                    tray::PanelAction::Exit => exit(flow),
                }
                if let Some((_, pv)) = &panel {
                    let _ = pv.evaluate_script(&format!("window.__aetherReply({id}, {answer})"));
                }
            }
            Event::WindowEvent { window_id, event: WindowEvent::CloseRequested, .. } => {
                if window_id != main_id {
                    hide_panel(&panel);
                } else if tray_icon.is_some() {
                    // Hide instead of quitting: the effects keep streaming.
                    hide_main(&tray_icon);
                } else {
                    exit(flow);
                }
            }
            _ => {}
        }
    });
}

#[cfg(not(windows))]
struct NoTray;

#[cfg(windows)]
fn tray_set_visible(t: &tray::Tray, on: bool) {
    t.set_main_visible(on);
}
#[cfg(not(windows))]
fn tray_set_visible(_t: &NoTray, _on: bool) {}
#[cfg(windows)]
fn tray_set_tooltip(t: &tray::Tray, text: &str) {
    t.set_tooltip(text);
}
#[cfg(not(windows))]
fn tray_set_tooltip(_t: &NoTray, _text: &str) {}
#[cfg(windows)]
fn tray_set_typing(t: &tray::Tray, entries: Vec<tray::MenuEntry>) {
    t.set_typing(entries);
}
#[cfg(not(windows))]
fn tray_set_typing(_t: &NoTray, _entries: Vec<tray::MenuEntry>) {}
#[cfg(windows)]
fn tray_notify(t: &tray::Tray, title: &str, text: &str) {
    t.notify(title, text);
}
#[cfg(not(windows))]
fn tray_notify(_t: &NoTray, _title: &str, _text: &str) {}
#[cfg(windows)]
fn tray_remove(t: &tray::Tray) {
    t.remove();
}
#[cfg(not(windows))]
fn tray_remove(_t: &NoTray) {}
#[cfg(not(windows))]
impl NoTray {
    fn set_main_visible(&self, _on: bool) {}
}

fn hide_panel(panel: &Option<(Window, WebView)>) {
    if let Some((w, _)) = panel {
        w.set_visible(false);
    }
}

/// Above/left of the cursor (the tray icon is under it), clamped on screen.
fn place_panel(w: &Window) {
    let Some(mon) = w.current_monitor().or_else(|| w.primary_monitor()) else { return };
    let scale = mon.scale_factor();
    let size = mon.size().to_logical::<f64>(scale);
    let origin = mon.position().to_logical::<f64>(scale);
    #[cfg(windows)]
    let cursor = tray::cursor_pos().map(|(x, y)| {
        ((x as f64 / scale - origin.x) as i32, (y as f64 / scale - origin.y) as i32)
    });
    #[cfg(not(windows))]
    let cursor = None;
    let (x, y) = tray::panel_position(size.width as i32, size.height as i32, cursor);
    w.set_outer_position(tao::dpi::LogicalPosition::new(origin.x + x as f64, origin.y + y as f64));
}

/// The mini panel: a small frameless always-on-top webview on
/// `ui/tray_panel.html` with its own six-method api.
fn build_panel(target: &tao::event_loop::EventLoopWindowTarget<UserEvent>, ctx: &mut WebContext,
               html: &Path, proxy: tao::event_loop::EventLoopProxy<UserEvent>)
    -> Result<(Window, WebView), String> {
    let w = WindowBuilder::new()
        .with_title(format!("{} — mini mode", tray::APP_NAME))
        .with_inner_size(LogicalSize::new(tray::PANEL_W as f64, tray::PANEL_H as f64))
        .with_resizable(false)
        .with_decorations(false)
        .with_always_on_top(true)
        .with_visible(false)
        .build(target)
        .map_err(|e| format!("panel window: {e}"))?;
    let page = file_uri(html);
    let (nav_page, ipc_page) = (page.clone(), page.clone());
    let v = WebViewBuilder::new_with_web_context(ctx)
        .with_background_color((7, 8, 13, 255))
        .with_initialization_script(csp_script())
        .with_initialization_script(bridge::shim_for(tray::PANEL_METHODS))
        .with_navigation_handler(move |to| same_page(&to, &nav_page))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_drag_drop_handler(|_| true)
        ;
    let ipc = panel_ipc(ipc_page, proxy);
    #[cfg(windows)]
    let v = {
        use wry::WebViewBuilderExtWindows;
        v.with_browser_accelerator_keys(false)
    };
    #[cfg(not(target_os = "macos"))]
    let v = v.with_url(page);
    #[cfg(not(any(windows, target_os = "macos")))]
    let v = v.with_ipc_handler(move |req| ipc(&req.uri().to_string(), req.body()));
    let v = v.build(&w).map_err(|e| format!("panel webview: {e}"))?;
    #[cfg(windows)]
    winipc::attach(&v, ipc)?;
    #[cfg(target_os = "macos")]
    {
        macipc::attach(&v, ipc)?;
        v.load_url(&page).map_err(|e| format!("panel page: {e}"))?;
    }
    Ok((w, v))
}

/// `file:///…/index_runtime.html#v=<mtime>&pf=<platform>`, like app_web.main:
/// the cache-buster goes in the fragment (WebView2 treats a file:// query as
/// part of the file name), and `pf` tells the page the platform before the
/// bridge exists.
fn page_url(index: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(index).map_err(|e| format!("{}: {e}", index.display()))?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let pf = if cfg!(windows) { "win32" } else if cfg!(target_os = "macos") { "darwin" } else { "linux" };
    Ok(format!("{}#v={mtime}&pf={pf}", file_uri(index)))
}

/// `Path.as_uri()` for an absolute path: forward slashes, percent-encoded.
fn file_uri(p: &Path) -> String {
    let windows_path = cfg!(windows) || p.to_string_lossy().starts_with(r"\\");
    let s = p.to_string_lossy().replace('\\', "/");
    let verbatim = s.strip_prefix("//?/");
    let unc = if let Some(path) = verbatim {
        path.get(..4).filter(|prefix| prefix.eq_ignore_ascii_case("UNC/")).map(|_| &path[4..])
    } else {
        s.strip_prefix("//")
    };
    let s = verbatim.unwrap_or(&s);
    let (prefix, path) = if let Some(server_path) = unc.filter(|_| windows_path) {
        ("file://", server_path)
    } else if s.starts_with('/') {
        ("file://", s)
    } else {
        ("file:///", s)
    };
    let mut out = String::from(prefix);
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Is `url` the bundled page? Fragment and query ignored; compared after
/// percent-decoding and without case (Windows paths), since WebView2 may
/// report the URL with different escaping than we built it with.
fn same_page(url: &str, page: &str) -> bool {
    fn norm(u: &str) -> Option<String> {
        let u = u.split(['#', '?']).next()?;
        let rest = u.get(..7).filter(|s| s.eq_ignore_ascii_case("file://")).map(|_| &u[7..])?;
        let bytes = rest.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                let h = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
                out.push(u8::from_str_radix(h, 16).ok()?);
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        let s = String::from_utf8(out).ok()?.replace('\\', "/");
        Some(s.trim_start_matches('/').to_lowercase())
    }
    matches!((norm(url), norm(page)), (Some(a), Some(b)) if a == b)
}

/// The WebView2 user data folder the Python build used: `<udd>\webview`
/// (pywebview `storage_path`). WebView2 keeps its profile in an `EBWebView`
/// folder inside the user data folder; if an older layout put that one level
/// deeper, use the folder that actually holds it, so localStorage is the same.
fn webview_profile_dir(udd: &Path) -> PathBuf {
    let base = udd.join("webview");
    if base.join("EBWebView").is_dir() {
        return base;
    }
    if let Ok(rd) = std::fs::read_dir(&base) {
        for e in rd.flatten() {
            if e.path().join("EBWebView").is_dir() {
                return e.path();
            }
        }
    }
    base
}

/// Nothing remote: both pages are one file each, with inline scripts and styles,
/// `data:` fonts and images, and no requests of their own.
const CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
                   img-src data: blob: file:; font-src data:; connect-src 'none'; base-uri 'none'; \
                   form-action 'none'";

/// Adds [`CSP`] to the page. The HTML files are shared with the Python build (whose
/// pywebview may need `eval`), so the policy cannot be written into them. An init
/// script runs before `<head>` exists; the observer runs between the parser creating
/// it and the first script in it, so every page script is under the policy.
fn csp_script() -> String {
    format!(
        r#"(() => {{
  const add = () => {{
    if (!document.head) return false;
    const m = document.createElement('meta');
    m.httpEquiv = 'Content-Security-Policy';
    m.content = {policy};
    document.head.prepend(m);
    return true;
  }};
  if (add()) return;
  const seen = new MutationObserver(() => {{ if (add()) seen.disconnect(); }});
  seen.observe(document, {{ childList: true, subtree: true }});
}})();"#,
        policy = Value::from(CSP)
    )
}

/// A Python-era install that already has profiles but a fresh WebView2
/// profile (localStorage lost) would show the first-run wizard again; mark
/// setup done instead. Never touches a profile that has its own answer.
fn setup_done_fallback(has_profiles: bool) -> String {
    format!(
        r#"(() => {{ try {{
  if ({has_profiles} && location.protocol === 'file:' && localStorage.getItem('aether-setup-done') === null)
    localStorage.setItem('aether-setup-done', '1');
}} catch (e) {{}} }})();"#
    )
}

/// A bridge call from `source` (the URL of the document that posted it) with `body`, if
/// it came from the bundled page `page` and is a well-formed call to one of `methods`.
/// Never panics, whatever the inputs.
fn accept_call(source: &str, body: &str, page: &str, methods: &[&str]) -> Option<(u64, String, Vec<Value>)> {
    if !same_page(source, page) {
        return None;
    }
    parse_call_in(body, methods)
}

/// The main window's IPC: runs the call on its own thread (HID calls block for seconds)
/// and answers through the event loop.
fn main_ipc(page: String, bridge: Arc<Bridge>, proxy: tao::event_loop::EventLoopProxy<UserEvent>)
    -> impl Fn(&str, &str) + 'static {
    move |source, body| {
        let Some((id, method, args)) = accept_call(source, body, &page, &bridge::all_methods()) else {
            if !same_page(source, &page) {
                eprintln!("aether-he: dropped a bridge call from {source}");
            }
            return;
        };
        let b = bridge.clone();
        let p = proxy.clone();
        std::thread::spawn(move || {
            let answer = b.call(&method, &args);
            let _ = p.send_event(UserEvent::Reply(id, answer.to_string()));
        });
    }
}

/// The mini panel's IPC (its own six methods), answered on the event loop.
fn panel_ipc(page: String, proxy: tao::event_loop::EventLoopProxy<UserEvent>) -> impl Fn(&str, &str) + 'static {
    move |source, body| {
        if let Some((id, method, args)) = accept_call(source, body, &page, tray::PANEL_METHODS) {
            let _ = proxy.send_event(UserEvent::Panel(id, method, args));
        }
    }
}

/// `{"id": n, "method": "...", "args": [...]}` from the shim.
#[cfg(test)]
fn parse_call(body: &str) -> Option<(u64, String, Vec<Value>)> {
    parse_call_in(body, &bridge::all_methods())
}

/// The same, against any method list.
fn parse_call_in(body: &str, methods: &[&str]) -> Option<(u64, String, Vec<Value>)> {
    if body.len() > 4 * 1024 * 1024 {
        return None;
    }
    let v: Value = serde_json::from_str(body).ok()?;
    let id = v.get("id")?.as_u64()?;
    let method = v.get("method")?.as_str()?.to_string();
    if !methods.contains(&method.as_str()) {
        return None;
    }
    let args = v.get("args").and_then(Value::as_array).cloned().unwrap_or_default();
    Some((id, method, args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uri_matches_python_as_uri() {
        assert_eq!(file_uri(Path::new(r"C:\Program Files\AetherHE\ui\index_runtime.html")),
                   "file:///C:/Program%20Files/AetherHE/ui/index_runtime.html");
        assert_eq!(file_uri(Path::new(r"\\?\C:\a b\x.html")), "file:///C:/a%20b/x.html");
    }

    #[test]
    fn file_uri_uses_the_unc_server_as_the_authority() {
        let expected = "file://server/shared%20folder/ui/index_runtime.html";
        for path in [
            r"\\server\shared folder\ui\index_runtime.html",
            r"\\?\UNC\server\shared folder\ui\index_runtime.html",
        ] {
            assert_eq!(file_uri(Path::new(path)), expected);
        }
    }

    #[test]
    fn only_the_bundled_page_counts() {
        let page = "file:///C:/Program%20Files/AetherHE/ui/index_runtime.html";
        assert!(same_page(&format!("{page}#v=1&pf=win32"), page));
        assert!(same_page("file:///c:/Program Files/AetherHE/ui/index_runtime.html", page));
        assert!(same_page("FILE:///C:/program%20files/aetherhe/ui/INDEX_RUNTIME.html?x", page));
        assert!(!same_page("file:///C:/Users/x/Downloads/evil.html", page));
        assert!(!same_page("https://example.com/C:/Program%20Files/AetherHE/ui/index_runtime.html", page));
        assert!(!same_page("about:blank", page));
        assert!(!same_page("file:///C:/Program%2", page));
    }

    #[test]
    fn calls_outside_the_method_list_are_dropped() {
        assert!(parse_call(r#"{"id":1,"method":"status","args":[]}"#).is_some());
        assert!(parse_call(r#"{"id":1,"method":"not_a_bridge_method","args":[]}"#).is_none());
        assert!(parse_call(r#"{"id":"x","method":"status"}"#).is_none());
    }

    #[test]
    fn profile_dir_follows_an_existing_ebwebview() {
        let d = std::env::temp_dir().join(format!("aether-wv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(webview_profile_dir(&d), d.join("webview"));
        std::fs::create_dir_all(d.join("webview").join("inner").join("EBWebView")).unwrap();
        assert_eq!(webview_profile_dir(&d), d.join("webview").join("inner"));
        std::fs::create_dir_all(d.join("webview").join("EBWebView")).unwrap();
        assert_eq!(webview_profile_dir(&d), d.join("webview"));
        let _ = std::fs::remove_dir_all(&d);
    }

    const PAGE: &str = "file:///C:/Aether/ui/index_runtime.html#v=1&pf=win32";
    const CALL: &str = r#"{"id":7,"method":"status","args":[]}"#;

    #[test]
    fn a_call_from_the_bundled_page_is_accepted_whatever_the_url_spelling() {
        let m = bridge::all_methods();
        for src in [
            PAGE,
            "file:///C:/Aether/ui/index_runtime.html",
            "file:///c:/aether/ui/index_runtime.html#v=2",
            "FILE:///C:/Aether/ui/index_runtime.html?x=1",
            "file:///C:/Aether/ui/index%5Fruntime.html#pf=win32",
        ] {
            assert_eq!(accept_call(src, CALL, PAGE, &m).map(|c| c.0), Some(7), "{src}");
        }
    }

    #[test]
    fn calls_from_anywhere_else_are_dropped() {
        let m = bridge::all_methods();
        for src in ["http://example.com/", "https://example.com/index_runtime.html",
                    "file:///C:/Other/index_runtime.html", "file:///C:/Aether/ui/tray_panel.html",
                    "about:blank", "", "file://", "%", "\u{0}"] {
            assert!(accept_call(src, CALL, PAGE, &m).is_none(), "{src}");
        }
    }

    #[test]
    fn garbage_bodies_and_sources_never_panic() {
        let m = bridge::all_methods();
        for body in ["", "not json", "[]", "null", "{\"id\":1}", r#"{"id":-1,"method":"status"}"#,
                     r#"{"id":1,"method":"nope"}"#, "\u{0}\u{fffd}", "{{{{"] {
            assert!(accept_call(PAGE, body, PAGE, &m).is_none(), "{body:?}");
        }
        assert!(accept_call("", "", "", &m).is_none());
        assert!(accept_call("file:///%zz", CALL, "file:///%zz", &m).is_none());
        let huge = format!(r#"{{"id":1,"method":"status","args":["{}"]}}"#, "x".repeat(5 * 1024 * 1024));
        assert!(accept_call(PAGE, &huge, PAGE, &m).is_none());
        // The mini panel only answers its own methods.
        assert!(accept_call(PAGE, CALL, PAGE, tray::PANEL_METHODS).is_none());
    }

    /// Why Windows does not use `with_ipc_handler`: wry's WebView2 handler turns the message
    /// source into an `http::Request` URI and unwraps, and `http` refuses `file:///...`
    /// (a scheme with an empty authority). That unwrap panicked inside a COM callback, which
    /// aborts the process on the page's first bridge call.
    #[test]
    fn http_rejects_our_file_page_uri_which_is_why_wry_s_ipc_handler_aborts() {
        assert!(http::Request::builder()
            .uri("file:///C:/x/index_runtime.html#v=1&pf=win32")
            .body(())
            .is_err());
    }
}
