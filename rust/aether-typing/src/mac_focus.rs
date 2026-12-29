//! The focus watcher on macOS: which field the keys go to, and whether it is a password field. As `win_focus`, it only
//! fills the board (`focus::FocusBoard`) and the tap only reads it.
//!
//! Two threads, neither of them the tap's. One hears that the focus moved (an `AXObserver` on the app with the
//! keyboard, and mouse clicks) and only counts it; another app coming to the front is heard on the main thread
//! (`mac_main`). The other thread looks the focused element up with the Accessibility API, as slow as the app behind
//! it may be. Until its answer is in, or when it failed, the field is unknown and the typist does nothing there. A
//! plain-text answer is looked at again every `focus::RECHECK_MS` while it is used, so a move nobody told of is found.
//!
//! macOS's own word on passwords needs no lookup: while a password field has "secure event input" on, no tap gets a
//! key, and `IsSecureEventInputEnabled` says so at once.
#![allow(non_upper_case_globals)] // Apple's names, matched on

use std::{
    collections::HashMap,
    ffi::{c_long, c_void},
    ptr::null_mut,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant},
};

use objc2::{msg_send, rc::autoreleasepool, runtime::{AnyClass, AnyObject}};

use crate::{
    focus::{FocusBoard, Place},
    mac_hook::Tap,
    mac_main,
    mac_secret::names_a_password,
    mac_sys::*,
    FieldKind, Focus,
};

/// What the watcher knows, for the tap to read.
static BOARD: FocusBoard = FocusBoard::new();
/// The lookup thread, woken when a field needs looking up. Only tried (never waited for) from the tap.
static WORKER: Mutex<Option<Thread>> = Mutex::new(None);
/// A lookup is wanted.
static WANTED: AtomicBool = AtomicBool::new(false);
/// When the last lookup ended (the board's clock).
static LOOKED: AtomicU32 = AtomicU32::new(0);
/// When a key last went to the computer that can move the focus (the board's clock).
static KEY_MOVED: AtomicU32 = AtomicU32::new(0);

/// How long the lookup thread sleeps when nobody wakes it.
const IDLE: Duration = Duration::from_millis(100);
/// An app that does not say what has the focus, or has only now been asked to show its fields, is asked this many
/// times, this far apart.
const ATTEMPTS: u32 = 5;
const RETRY: Duration = Duration::from_millis(100);
/// While keys go to a field that is unknown it is looked at again this often: an app can take seconds to show its
/// fields the first time, and does not always tell when it has.
const UNKNOWN_RECHECK_MS: u32 = 1000;
/// How long after a key that can move the focus the field is looked up. The tap hears of the key before the app does:
/// asked at once, the app could still name the old field, and that answer would stand for the new one.
const KEY_SETTLE_MS: u32 = 150;
/// The longest one question may wait for an app that does not answer.
const AX_TIMEOUT_SECONDS: f32 = 0.5;

/// Milliseconds since the watcher was first used (the board's clock).
fn now_ms() -> u32 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u32
}

/// The keys may go somewhere else now.
pub(crate) fn moved() {
    BOARD.moved();
    ask();
}

/// A key that can move the focus is on its way to the computer. Not every app tells of a move, and none does before the
/// next key can be there, so the field is unknown from now until it has been looked up anew. Never waits: the tap calls
/// it.
pub(crate) fn key_moves() {
    KEY_MOVED.store(now_ms(), Ordering::SeqCst);
    moved();
}

/// How long the lookup thread still has to let the last such key arrive; `None` if it has.
pub fn key_settling(key: u32, now: u32) -> Option<Duration> {
    let since = now.wrapping_sub(key);
    (since < KEY_SETTLE_MS).then(|| Duration::from_millis((KEY_SETTLE_MS - since).into()))
}

/// Ask the lookup thread to look, without waiting for anything.
fn ask() {
    WANTED.store(true, Ordering::SeqCst);
    if let Ok(worker) = WORKER.try_lock() {
        if let Some(worker) = worker.as_ref() {
            worker.unpark();
        }
    }
}

/// Whether macOS hides the keys from every tap now (a password field, or a terminal's "Secure Keyboard Entry").
pub fn keys_hidden() -> bool {
    // SAFETY: no arguments.
    unsafe { IsSecureEventInputEnabled() != 0 }
}

/// Where the keys go now, as [`crate::Computer::focus`] reports it. Quick and never waits: the tap calls it. (The one
/// system call takes about 10 microseconds and asks no app.) The board's count of moves is all that tells fields
/// apart: a Mac app's fields are not windows, so there is no place to name.
pub fn current() -> Focus {
    let secure = keys_hidden();
    let now = now_ms();
    let (focus, wanted) = BOARD.read(Place::default(), secure, now);
    let stuck = focus.kind == FieldKind::Unknown
        && now.wrapping_sub(LOOKED.load(Ordering::SeqCst)) >= UNKNOWN_RECHECK_MS;
    if wanted || stuck {
        ask();
    }
    focus
}

// ---- judging -----------------------------------------------------------------------------------------------------

/// One attribute, as an app answered for it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Answer<T> {
    Is(T),
    /// The element has no such attribute, or no value for it.
    None,
    /// The app did not answer.
    #[default]
    Failed,
}

/// What the Accessibility API said about the focused element.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub role: Answer<String>,
    pub subrole: Answer<String>,
    /// `AXProtectedContent`.
    pub protected: Answer<bool>,
    /// Whether its text (`AXValue`), or what is selected in it (`AXSelectedText`), can be set: a field that can be
    /// typed into lets one of them be.
    pub value_settable: Answer<bool>,
    pub selection_settable: Answer<bool>,
    /// `AXDOMClassList`: the classes of a web page's element.
    pub classes: Answer<Vec<String>>,
    /// Something the element says about itself names a password (`mac_secret`): the field shows what is typed, or hides
    /// it in a way macOS is not told of. Only this is kept, never the words. An attribute that could not be read says
    /// nothing: most fields lack most of them.
    pub named_secret: bool,
}

const TEXT_ROLES: [&str; 4] = ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"];
const SECURE: &str = "AXSecureTextField";
/// The hidden text box of a terminal inside an editor (xterm.js): Shift+Left selects nothing there.
const WEB_TERMINAL: &str = "xterm-helper-textarea";

/// Fails closed, as `focus::judge`: any sign of a password field wins whatever else is missing; plain text only for an
/// element positively seen as a text field that can be typed into, by an app that answered every question.
pub fn judge(seen: &Seen) -> FieldKind {
    let is = |answer: &Answer<String>, name: &str| matches!(answer, Answer::Is(text) if text == name);
    if is(&seen.subrole, SECURE) || is(&seen.role, SECURE) || seen.protected == Answer::Is(true) || seen.named_secret {
        return FieldKind::Password;
    }
    let field = TEXT_ROLES.iter().any(|role| is(&seen.role, role));
    let editable = seen.value_settable == Answer::Is(true) || seen.selection_settable == Answer::Is(true);
    let terminal = match &seen.classes {
        Answer::Is(classes) => classes.iter().any(|class| class == WEB_TERMINAL),
        Answer::None => false,
        Answer::Failed => true,
    };
    let answered = seen.subrole != Answer::Failed && seen.protected != Answer::Failed;
    if field && editable && answered && !terminal {
        FieldKind::Text
    } else {
        FieldKind::Unknown
    }
}

/// Terminals: what is typed there is a line of the program in it, which Shift+Left does not select and a Backspace too
/// many can damage. An entry ending in a dot stands for every id that starts with it.
const TERMINALS: [&str; 14] = [
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "dev.warp.",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "io.alacritty",
    "com.github.wez.wezterm",
    "co.zeit.hyper",
    "org.tabby",
    "com.raphaelamorim.rio",
    "dev.commandline.waveterm",
    "com.panic.prompt.",
    "com.termius.",
];

/// Browsers built on Chromium. They show a page's fields only to a client that says it is an assistive one, by setting
/// `AXEnhancedUserInterface`. (Apps built on Electron have `AXManualAccessibility` for the same.)
const CHROMIUM: [&str; 11] = [
    "com.google.Chrome",
    "com.google.Chrome.",
    "org.chromium.Chromium",
    "com.microsoft.edgemac",
    "com.microsoft.edgemac.",
    "com.brave.Browser",
    "com.brave.Browser.",
    "com.operasoftware.",
    "com.vivaldi.Vivaldi",
    "company.thebrowser.",
    "ai.perplexity.comet",
];

fn listed(list: &[&str], id: &str) -> bool {
    list.iter().any(|entry| id == *entry || (entry.ends_with('.') && id.starts_with(entry)))
}

pub fn is_terminal(bundle_id: &str) -> bool {
    listed(&TERMINALS, bundle_id)
}

pub fn is_chromium(bundle_id: &str) -> bool {
    listed(&CHROMIUM, bundle_id)
}

// ---- asking ------------------------------------------------------------------------------------------------------

fn absent(error: AXError) -> bool {
    matches!(error, kAXErrorAttributeUnsupported | kAXErrorNoValue)
}

fn attribute(element: &Owned, name: &str) -> Answer<Owned> {
    let mut value = std::ptr::null();
    // SAFETY: a live element and name; the value, if any, is ours.
    let (error, value) = unsafe {
        let error = AXUIElementCopyAttributeValue(element.get(), Owned::string(name).get(), &mut value);
        (error, Owned::new(value))
    };
    match value {
        Some(value) if error == kAXErrorSuccess => Answer::Is(value),
        None if error == kAXErrorSuccess => Answer::None,
        _ if absent(error) => Answer::None,
        _ => Answer::Failed,
    }
}

fn element(of: &Owned, name: &str) -> Option<Owned> {
    match attribute(of, name) {
        // SAFETY: a live object.
        Answer::Is(value) if unsafe { CFGetTypeID(value.get()) == AXUIElementGetTypeID() } => Some(value),
        _ => None,
    }
}

fn text(of: &Owned, name: &str) -> Answer<String> {
    match attribute(of, name) {
        Answer::Is(value) => Owned::text(value.get()).map_or(Answer::Failed, Answer::Is),
        Answer::None => Answer::None,
        Answer::Failed => Answer::Failed,
    }
}

fn flag(of: &Owned, name: &str) -> Answer<bool> {
    match attribute(of, name) {
        // SAFETY: both are live.
        Answer::Is(value) => Answer::Is(unsafe { CFEqual(value.get(), kCFBooleanTrue) != 0 }),
        Answer::None => Answer::None,
        Answer::Failed => Answer::Failed,
    }
}

fn settable(of: &Owned, name: &str) -> Answer<bool> {
    let mut yes = 0;
    // SAFETY: a live element and name.
    match unsafe { AXUIElementIsAttributeSettable(of.get(), Owned::string(name).get(), &mut yes) } {
        kAXErrorSuccess => Answer::Is(yes != 0),
        error if absent(error) => Answer::None,
        _ => Answer::Failed,
    }
}

fn texts(of: &Owned, name: &str) -> Answer<Vec<String>> {
    match attribute(of, name) {
        Answer::Is(list) => {
            // SAFETY: checked to be an array; its members live as long as it does.
            unsafe {
                if CFGetTypeID(list.get()) != CFArrayGetTypeID() {
                    return Answer::Failed;
                }
                let count: c_long = CFArrayGetCount(list.get());
                Answer::Is((0..count).filter_map(|at| Owned::text(CFArrayGetValueAtIndex(list.get(), at))).collect())
            }
        }
        Answer::None => Answer::None,
        Answer::Failed => Answer::Failed,
    }
}

/// What an element says about itself, in the app's words or its programmer's. (A placeholder is what an empty field
/// shows, not what was typed.)
const SAYS: [&str; 7] = [
    "AXTitle",
    "AXDescription",
    "AXPlaceholderValue",
    "AXHelp",
    "AXDOMIdentifier",
    "AXIdentifier",
    "AXRoleDescription",
];

/// Whether the element, or the label it points to, names a password.
fn named_secret(field: &Owned) -> bool {
    let says = |of: &Owned, name: &str| matches!(text(of, name), Answer::Is(words) if names_a_password(&words));
    SAYS.iter().any(|name| says(field, name))
        || element(field, "AXTitleUIElement").is_some_and(|label| {
            says(&label, "AXTitle")
                || says(&label, "AXDescription")
                // A label's own text. Never another field's, which somebody typed.
                || matches!(text(&label, "AXRole"), Answer::Is(role) if role == "AXStaticText")
                    && says(&label, "AXValue")
        })
}

/// Never the text itself: only what kind of element it is.
fn see(field: &Owned) -> Seen {
    let role = text(field, "AXRole");
    let subrole = text(field, "AXSubrole");
    if !matches!(&role, Answer::Is(role) if TEXT_ROLES.contains(&role.as_str())) {
        // Not a text field: nothing more to ask.
        return Seen { role, subrole, ..Seen::default() };
    }
    let mut seen = Seen {
        role,
        subrole,
        protected: flag(field, "AXProtectedContent"),
        value_settable: settable(field, "AXValue"),
        selection_settable: settable(field, "AXSelectedText"),
        classes: texts(field, "AXDOMClassList"),
        named_secret: false,
    };
    // Only a field that would be acted in: each question can take as long as the app likes.
    if judge(&seen) == FieldKind::Text {
        seen.named_secret = matches!(&seen.classes, Answer::Is(classes) if classes.iter().any(|c| names_a_password(c)))
            || named_secret(field);
    }
    seen
}

fn pid_of(element: &Owned) -> Option<i32> {
    let mut pid = 0;
    // SAFETY: a live element.
    (unsafe { AXUIElementGetPid(element.get(), &mut pid) } == kAXErrorSuccess && pid > 0).then_some(pid)
}

/// The app the keys go to: the one with the keyboard focus (which a panel like Spotlight takes without coming to the
/// front), or if macOS will not say, the one in front. While this program is in front no question is asked: it could
/// be answered on this thread, where its own window must not be touched.
fn focused_app(everything: &Owned) -> Option<i32> {
    let (mut front, mut pid) = (ProcessSerialNumber::default(), 0);
    // SAFETY: plain values filled in.
    let ok = unsafe { GetFrontProcess(&mut front) == 0 && GetProcessPID(&front, &mut pid) == 0 };
    let front = (ok && pid > 0).then_some(pid);
    if front == Some(this_program()) {
        return front;
    }
    element(everything, "AXFocusedApplication").as_ref().and_then(pid_of).or(front)
}

fn this_program() -> i32 {
    std::process::id() as i32
}

/// An app's bundle id; `None` for a program that is not an app bundle.
fn bundle_id(pid: i32) -> Option<String> {
    autoreleasepool(|_| {
        let class = AnyClass::get(c"NSRunningApplication")?;
        // SAFETY: documented methods with these types; the objects live until the pool ends, and an NSString is a
        // CFString.
        unsafe {
            let app: *mut AnyObject = msg_send![class, runningApplicationWithProcessIdentifier: pid];
            if app.is_null() {
                return None;
            }
            let id: *mut AnyObject = msg_send![app, bundleIdentifier];
            (!id.is_null()).then(|| Owned::text(id.cast_const().cast())).flatten()
        }
    })
}

// ---- the lookup thread -------------------------------------------------------------------------------------------

/// The app being looked at.
struct App {
    pid: i32,
    element: Owned,
    terminal: bool,
    chromium: bool,
    /// Tells of moves inside it. Without one its fields stay unknown.
    observer: Option<Observer>,
}

/// An `AXObserver` on an app, heard on the event thread's run loop. Dropping it ends it.
struct Observer {
    source: Owned,
    _observer: Owned,
}

impl Observer {
    fn new(pid: i32, app: &Owned, run_loop: &Owned) -> Option<Observer> {
        let mut observer = std::ptr::null();
        // SAFETY: `on_moved` lives as long as the program and takes no context; the objects are live, and adding a
        // source to another thread's run loop is allowed.
        unsafe {
            if AXObserverCreate(pid, on_moved, &mut observer) != kAXErrorSuccess {
                return None;
            }
            let observer = Owned::new(observer)?;
            // The focused element is the one that must be heard; the others only help.
            for (name, needed) in [
                ("AXFocusedUIElementChanged", true),
                ("AXFocusedWindowChanged", false),
                ("AXApplicationDeactivated", false),
                ("AXApplicationActivated", false),
            ] {
                let error =
                    AXObserverAddNotification(observer.get(), app.get(), Owned::string(name).get(), null_mut());
                if needed && !matches!(error, kAXErrorSuccess | kAXErrorNotificationAlreadyRegistered) {
                    return None;
                }
            }
            let source = Owned::retained(AXObserverGetRunLoopSource(observer.get()).cast_const());
            CFRunLoopAddSource(run_loop.get().cast_mut(), source.get().cast_mut(), kCFRunLoopDefaultMode);
            Some(Observer { source, _observer: observer })
        }
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        // SAFETY: our own source; this also takes it off its run loop.
        unsafe { CFRunLoopSourceInvalidate(self.source.get().cast_mut()) };
    }
}

/// On the event thread. Every one counts, the same element again included: it can be reused for another field.
extern "C" fn on_moved(_observer: CFTypeRef, _element: CFTypeRef, _name: CFTypeRef, _info: *mut c_void) {
    moved();
}

struct Lookup {
    everything: Owned,
    /// The event thread's.
    run_loop: Owned,
    app: Option<App>,
    /// The attribute each app was asked to show its fields with, to be taken back (`None`: it knew neither).
    opened: HashMap<i32, Option<&'static str>>,
}

impl Lookup {
    /// Make `self.app` the app `pid`, watched.
    fn watch(&mut self, pid: i32) {
        if self.app.as_ref().is_none_or(|app| app.pid != pid) {
            // SAFETY: plain object creation.
            let Some(element) = (unsafe { Owned::new(AXUIElementCreateApplication(pid)) }) else {
                self.app = None;
                return;
            };
            let id = bundle_id(pid);
            self.app = Some(App {
                pid,
                element,
                terminal: id.as_deref().is_some_and(is_terminal),
                chromium: id.as_deref().is_some_and(is_chromium),
                observer: None,
            });
        }
        let run_loop = &self.run_loop;
        if let Some(app) = self.app.as_mut().filter(|app| app.observer.is_none() && !app.terminal) {
            app.observer = Observer::new(app.pid, &app.element, run_loop);
        }
    }

    /// Ask an app that shows no field to show them, once. True if it took it. `AXEnhancedUserInterface` goes to
    /// Chromium browsers only: window managers find that an app with it set moves its windows slowly or wrongly.
    fn open(&mut self) -> bool {
        let Some(app) = &self.app else { return false };
        if self.opened.contains_key(&app.pid) {
            return false;
        }
        let names: &[&'static str] = if app.chromium {
            &["AXManualAccessibility", "AXEnhancedUserInterface"]
        } else {
            &["AXManualAccessibility"]
        };
        let took = names.iter().copied().find(|name| {
            // One that is on already was somebody else's wish: not ours to take back.
            flag(&app.element, name) != Answer::Is(true)
                // SAFETY: live objects.
                && unsafe {
                    AXUIElementSetAttributeValue(app.element.get(), Owned::string(name).get(), kCFBooleanTrue)
                } == kAXErrorSuccess
        });
        self.opened.insert(app.pid, took);
        took.is_some()
    }

    /// What kind of field has the focus in the app `pid`, and the element it was judged by.
    fn look(&mut self, pid: i32, stop: &AtomicBool) -> (FieldKind, Option<Owned>) {
        // Never asked about itself (see `focused_app`).
        if pid == this_program() {
            self.app = None;
            return (FieldKind::Unknown, None);
        }
        self.watch(pid);
        let mut opened = false;
        for attempt in 0..ATTEMPTS {
            let Some(app) = self.app.as_ref().filter(|app| app.observer.is_some()) else {
                break;
            };
            let field = element(&app.element, "AXFocusedUIElement");
            let kind = field.as_ref().map(|field| judge(&see(field)));
            if let Some(kind) = kind.filter(|kind| *kind != FieldKind::Unknown) {
                return (kind, field);
            }
            opened |= self.open();
            if !opened && field.is_some() {
                return (FieldKind::Unknown, field);
            }
            if stop.load(Ordering::SeqCst) || attempt + 1 == ATTEMPTS {
                break;
            }
            thread::sleep(RETRY);
        }
        (FieldKind::Unknown, None)
    }
}

impl Drop for Lookup {
    fn drop(&mut self) {
        // The apps go back to how they were: showing their fields costs them some speed.
        for (pid, name) in self.opened.drain() {
            let Some(name) = name else { continue };
            // SAFETY: live objects; an app that is gone answers with an error.
            unsafe {
                if let Some(app) = Owned::new(AXUIElementCreateApplication(pid)) {
                    AXUIElementSetAttributeValue(app.get(), Owned::string(name).get(), kCFBooleanFalse);
                }
            }
        }
    }
}

/// The lookup thread: looks up the field whenever asked, and publishes the answer if the focus is still there.
fn lookups(run_loop: Owned, stop: &AtomicBool) {
    // SAFETY: plain object creation; the timeout set on this one holds for every question this program asks.
    let everything = unsafe {
        let Some(everything) = Owned::new(AXUIElementCreateSystemWide()) else { return };
        AXUIElementSetMessagingTimeout(everything.get(), AX_TIMEOUT_SECONDS);
        everything
    };
    let mut lookup = Lookup { everything, run_loop, app: None, opened: HashMap::new() };
    // The element behind the last answer published, and the ticket it was published under.
    let mut last: Option<(u64, Owned)> = None;
    while !stop.load(Ordering::SeqCst) {
        if !WANTED.swap(false, Ordering::SeqCst) {
            thread::park_timeout(IDLE);
            continue;
        }
        if let Some(rest) = key_settling(KEY_MOVED.load(Ordering::SeqCst), now_ms()) {
            WANTED.store(true, Ordering::SeqCst);
            thread::sleep(rest);
            continue;
        }
        let ticket = BOARD.ticket();
        let pid = focused_app(&lookup.everything);
        let (kind, field) = pid.map_or((FieldKind::Unknown, None), |pid| lookup.look(pid, stop));
        LOOKED.store(now_ms(), Ordering::SeqCst);
        if stop.load(Ordering::SeqCst) {
            break;
        }
        // A recheck (no event since the last answer) that finds another element: a move nobody told of.
        if let (Some((at, old)), Some(new)) = (&last, &field) {
            if *at == ticket && !old.same(new) {
                last = None;
                moved();
                continue;
            }
        }
        // The focus moved while looking: look again.
        if focused_app(&lookup.everything) != pid || !BOARD.publish(ticket, Place::default(), kind, now_ms()) {
            WANTED.store(true, Ordering::SeqCst);
            continue;
        }
        last = field.map(|field| (ticket, field));
    }
}

/// For the live test: the lookup thread's own questions, asked now of whatever app has the keys. Everything but the
/// board and the clicks; moves are heard by nobody, as the run loop never runs.
#[doc(hidden)]
pub fn look_once() -> Option<(Option<String>, FieldKind)> {
    // SAFETY: plain object creation; the run loop is this thread's.
    let (everything, run_loop) = unsafe {
        let everything = Owned::new(AXUIElementCreateSystemWide())?;
        AXUIElementSetMessagingTimeout(everything.get(), AX_TIMEOUT_SECONDS);
        (everything, Owned::retained(CFRunLoopGetCurrent().cast_const()))
    };
    let mut lookup = Lookup { everything, run_loop, app: None, opened: HashMap::new() };
    let pid = focused_app(&lookup.everything)?;
    let (kind, _) = lookup.look(pid, &AtomicBool::new(false));
    Some((bundle_id(pid), kind))
}

/// The watcher's two threads. Dropping it stops them; every answer is forgotten.
pub(crate) struct FocusWatch {
    stop: Arc<AtomicBool>,
    events: Option<(JoinHandle<()>, Owned)>,
}

impl FocusWatch {
    /// `None` if a thread or the mouse tap could not be had: then every field stays unknown and the typist acts
    /// nowhere, which is the safe side.
    pub fn start() -> Option<FocusWatch> {
        let mut watch = FocusWatch { stop: Arc::new(AtomicBool::new(false)), events: None };
        BOARD.start();
        let (ready, started) = mpsc::channel();
        let events = thread::Builder::new().name("aether-focus-events".into()).spawn(move || events(&ready)).ok()?;
        let Ok(Some(run_loop)) = started.recv() else {
            let _ = events.join();
            return None;
        };
        // SAFETY: a live run loop, held by `run_loop`.
        let theirs = unsafe { Owned::retained(run_loop.get()) };
        watch.events = Some((events, run_loop));
        let stop = Arc::clone(&watch.stop);
        // Never joined: it may be waiting on an app that does not answer. It ends on its own, and an answer it finds
        // after the stop cannot land (`FocusBoard::publish`).
        let worker =
            thread::Builder::new().name("aether-focus-lookup".into()).spawn(move || lookups(theirs, &stop)).ok()?;
        *WORKER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(worker.thread().clone());
        mac_main::want();
        ask();
        Some(watch)
    }
}

impl Drop for FocusWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        BOARD.stop();
        if let Some(worker) = WORKER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take() {
            worker.unpark();
        }
        if let Some((events, run_loop)) = self.events.take() {
            // SAFETY: a live run loop, which was running before `start` returned (see `events`).
            unsafe { CFRunLoopStop(run_loop.get().cast_mut()) };
            let _ = events.join();
        }
    }
}

/// The event thread: hears clicks, says its run loop once that runs (`None` if macOS refused), and runs until it is
/// stopped.
fn events(ready: &mpsc::Sender<Option<Owned>>) {
    let clicks = Tap::clicks(Box::new(|_, _| {
        moved();
        true
    }));
    if clicks.is_err() {
        let _ = ready.send(None);
        return;
    }
    // Said from inside the run loop: a stop that comes before it runs would be lost.
    extern "C" fn running(info: *mut c_void) {
        // SAFETY: `ready`, which outlives the run.
        let ready = unsafe { &*info.cast::<mpsc::Sender<Option<Owned>>>() };
        // SAFETY: this thread's own run loop.
        let run_loop = unsafe { Owned::retained(CFRunLoopGetCurrent().cast_const()) };
        let _ = ready.send(Some(run_loop));
    }
    let Some(started) = Source::new(running, std::ptr::from_ref(ready).cast_mut().cast()) else {
        let _ = ready.send(None);
        return;
    };
    started.signal();
    // SAFETY: this thread's run loop, which has the sources above.
    unsafe { CFRunLoopRun() };
}

/// A run loop source this program signals itself, on the run loop of the thread that made it. Dropping it takes it off.
pub(crate) struct Source {
    source: Owned,
    run_loop: Owned,
}

impl Source {
    /// `info` must stay good until the source is dropped.
    pub fn new(perform: extern "C" fn(*mut c_void), info: *mut c_void) -> Option<Source> {
        let mut context = CFRunLoopSourceContext {
            version: 0,
            info,
            retain: std::ptr::null(),
            release: std::ptr::null(),
            copy_description: std::ptr::null(),
            equal: std::ptr::null(),
            hash: std::ptr::null(),
            schedule: std::ptr::null(),
            cancel: std::ptr::null(),
            perform: Some(perform),
        };
        // SAFETY: a version 0 context, copied by the call; the run loop is this thread's.
        unsafe {
            let source = Owned::new(CFRunLoopSourceCreate(std::ptr::null(), 0, &mut context).cast_const())?;
            let run_loop = Owned::retained(CFRunLoopGetCurrent().cast_const());
            CFRunLoopAddSource(run_loop.get().cast_mut(), source.get().cast_mut(), kCFRunLoopDefaultMode);
            Some(Source { source, run_loop })
        }
    }

    /// Have it performed, from any thread.
    pub fn signal(&self) {
        // SAFETY: live objects; both calls may be made from any thread.
        unsafe {
            CFRunLoopSourceSignal(self.source.get().cast_mut());
            CFRunLoopWakeUp(self.run_loop.get().cast_mut());
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: our own source.
        unsafe { CFRunLoopSourceInvalidate(self.source.get().cast_mut()) };
    }
}
