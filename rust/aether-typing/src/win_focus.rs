//! The focus watcher (security review F1): which field the keys go to, and whether it is a password field.
//!
//! Two threads, neither of them the hook's. One holds two out-of-context event hooks (foreground window, keyboard
//! focus) and only counts the events on [`BOARD`]. The other looks the focused field up with UI Automation
//! (`IsPassword`, which also covers browsers and modern apps), as slow as the app behind the field may be, and
//! publishes the answer. The hook only reads: `GetGUIThreadInfo`, the focused window's class and style (a Win32 edit
//! with `ES_PASSWORD` needs no lookup), and the board, without waiting. Until the answer for the field the keys go to
//! is in, or when the lookup failed, the field is unknown and the typist does nothing there. Plain text is only an
//! element positively seen as an editable field (`focus::judge`). Every focus event counts as a move, and a plain-text
//! answer is looked at again every `RECHECK_MS` while it is used: if the focused element is not the one it was about,
//! a move was missed and the field starts over.

use std::{
    cell::Cell,
    mem::{size_of, zeroed},
    ptr::null_mut,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    sync::OnceLock,
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant},
};

use windows::{
    core::Interface,
    Win32::{
        System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
        UI::Accessibility::{
            CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
            IUIAutomationValuePattern, UIA_TextPatternId, UIA_ValuePatternId,
        },
    },
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::GetCurrentThreadId,
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        WindowsAndMessaging::{
            GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetMessageW, GetWindowLongW, PeekMessageW,
            PostThreadMessageW, ES_PASSWORD, EVENT_OBJECT_FOCUS, EVENT_SYSTEM_FOREGROUND, GUITHREADINFO, GWL_STYLE,
            MSG, PM_NOREMOVE, WINEVENT_OUTOFCONTEXT, WM_QUIT, WM_USER,
        },
    },
};

use crate::{
    focus::{judge, FocusBoard, Judged, Place, Seen},
    FieldId, FieldKind, Focus,
};

/// What the watcher knows, for the hook to read.
pub static BOARD: FocusBoard = FocusBoard::new();
/// The lookup thread, woken when a field needs looking up. Only tried (never waited for) from the hook.
static WORKER: Mutex<Option<Thread>> = Mutex::new(None);
/// A lookup is wanted.
static WANTED: AtomicBool = AtomicBool::new(false);

/// How long the lookup thread sleeps when nobody wakes it (a wake-up lost to a busy lock is found this late).
const IDLE: Duration = Duration::from_millis(100);
/// A lookup that fails, or finds a browser that has not shown its fields yet, is tried this many times, this far
/// apart, before the field is called unknown for good (until the focus moves).
const ATTEMPTS: u32 = 5;
const RETRY: Duration = Duration::from_millis(100);
/// The longest UI Automation may wait for an app that does not answer.
const UIA_TIMEOUT_MS: u32 = 1000;

/// Milliseconds since the watcher was first used (the board's clock; wraps after 49 days, which it allows for).
fn now_ms() -> u32 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u32
}

/// Where the keyboard focus is: `None` when Windows will not say (no foreground window, a secure desktop).
fn place() -> Option<Place> {
    // SAFETY: GUITHREADINFO is plain data with its size set; thread 0 is the foreground thread.
    unsafe {
        let mut info: GUITHREADINFO = zeroed();
        info.cbSize = size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(0, &mut info) == 0 {
            return None;
        }
        Some(Place {
            window: GetForegroundWindow() as usize,
            control: info.hwndFocus as usize,
        })
    }
}

thread_local! {
    /// The last control asked about, and whether its class is an edit's (the class of a window never changes).
    static EDIT_CLASS: Cell<(usize, bool)> = const { Cell::new((0, false)) };
}

/// The window's own style says password: an edit control (`Edit`, `RichEdit…`, `WindowsForms10.EDIT…`) with
/// `ES_PASSWORD`. No message is sent: class and style are read from the window, so this is quick enough for the hook.
fn password_edit(control: usize) -> bool {
    if control == 0 {
        return false;
    }
    let hwnd = control as HWND;
    let edit = EDIT_CLASS.with(|cache| {
        let (last, edit) = cache.get();
        if last == control {
            return edit;
        }
        let mut name = [0u16; 64];
        // SAFETY: the buffer and its length match; a window that is gone gives 0.
        let len = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
        let name = String::from_utf16_lossy(&name[..len.max(0) as usize]).to_ascii_lowercase();
        let edit = name.contains("edit");
        cache.set((control, edit));
        edit
    });
    // SAFETY: reads the window's style; a window that is gone gives 0.
    edit && unsafe { GetWindowLongW(hwnd, GWL_STYLE) } & ES_PASSWORD != 0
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

/// Where the keys go now, as [`crate::Computer::focus`] reports it. Quick and never waits: the hook calls it.
pub fn current() -> Focus {
    let Some(place) = place() else {
        return Focus {
            field: FieldId {
                moved: BOARD.ticket(),
                window: 0,
                control: 0,
            },
            kind: FieldKind::Unknown,
        };
    };
    let (focus, wanted) = BOARD.read(place, password_edit(place.control), now_ms());
    if wanted {
        ask();
    }
    focus
}

/// The watcher's two threads. Dropping it stops them; every answer is forgotten.
pub struct FocusWatch {
    stop: Arc<AtomicBool>,
    events: Option<(JoinHandle<()>, u32)>,
}

impl FocusWatch {
    /// `None` if a thread or an event hook could not be had: then every field stays unknown and the typist acts
    /// nowhere, which is the safe side.
    pub fn start() -> Option<FocusWatch> {
        let mut watch = FocusWatch {
            stop: Arc::new(AtomicBool::new(false)),
            events: None,
        };
        BOARD.start();
        let stop = Arc::clone(&watch.stop);
        let worker = thread::Builder::new()
            .name("aether-focus-lookup".into())
            .spawn(move || lookups(&stop))
            .ok()?;
        *WORKER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(worker.thread().clone());
        // The lookup thread is never joined: it may be waiting on an app that does not answer. It ends on its own,
        // and an answer it finds after the stop cannot land (`FocusBoard::publish`).
        drop(worker);
        let (ready, started) = mpsc::channel();
        let events = thread::Builder::new()
            .name("aether-focus-events".into())
            .spawn(move || events(&ready))
            .ok()?;
        match started.recv() {
            Ok(Some(thread_id)) => watch.events = Some((events, thread_id)),
            _ => {
                let _ = events.join();
                return None;
            }
        }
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
        if let Some((events, thread_id)) = self.events.take() {
            // SAFETY: a plain message to a thread that has its queue (it said so before `start` returned).
            unsafe { PostThreadMessageW(thread_id, WM_QUIT, 0, 0) };
            let _ = events.join();
        }
    }
}

/// The event thread: hooks the two events, says its id (`None` if Windows refused), and pumps until `WM_QUIT`.
fn events(ready: &mpsc::Sender<Option<u32>>) {
    // SAFETY: plain Windows calls on this thread; the hooks are removed on this thread before it ends.
    unsafe {
        let mut message: MSG = zeroed();
        // Gives the thread its queue, so the stop can be posted to it.
        PeekMessageW(&mut message, null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
        let hook = |event| SetWinEventHook(event, event, null_mut(), Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT);
        let hooks = [hook(EVENT_SYSTEM_FOREGROUND), hook(EVENT_OBJECT_FOCUS)];
        let ok = hooks.iter().all(|h| !h.is_null());
        if ok && ready.send(Some(GetCurrentThreadId())).is_ok() {
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {}
        } else {
            let _ = ready.send(None);
        }
        for h in hooks.into_iter().filter(|h| !h.is_null()) {
            UnhookWinEvent(h);
        }
    }
}

/// A focus or foreground event, on the event thread (out of context). Counts it and asks for a lookup; nothing else.
/// Every event counts, the same one again included: an element can be reused for another field.
unsafe extern "system" fn on_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    BOARD.moved();
    ask();
}

/// UI Automation on the lookup thread (COM, multithreaded).
struct Uia {
    automation: IUIAutomation,
    // Dropped after `automation`.
    _com: Com,
}

struct Com;

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: pairs the CoInitializeEx that made this value, on the same thread.
        unsafe { CoUninitialize() };
    }
}

impl Uia {
    fn new() -> Option<Uia> {
        // SAFETY: COM for this thread only; undone by `Com`'s drop.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().ok()?;
        let com = Com;
        // SAFETY: plain object creation; the interfaces are released when dropped.
        let automation: IUIAutomation = unsafe {
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
        }
        .ok()?;
        if let Ok(timeouts) = automation.cast::<IUIAutomation2>() {
            // SAFETY: setters on a live interface.
            unsafe {
                let _ = timeouts.SetConnectionTimeout(UIA_TIMEOUT_MS);
                let _ = timeouts.SetTransactionTimeout(UIA_TIMEOUT_MS);
            }
        }
        Some(Uia {
            automation,
            _com: com,
        })
    }

    /// The focused element and what can be read of it; `None` if there is no focused element to be had.
    fn see(&self) -> Option<(IUIAutomationElement, Seen)> {
        // SAFETY: calls on live interfaces; the results are owned and released when dropped.
        unsafe {
            let element = self.automation.GetFocusedElement().ok()?;
            let seen = Seen {
                class: element.CurrentClassName().ok().map(|c| c.to_string()),
                control: element.CurrentControlType().ok().map(|c| c.0),
                keyboard_focus: element.CurrentHasKeyboardFocus().ok().map(|b| b.as_bool()),
                password: element.CurrentIsPassword().ok().map(|b| b.as_bool()),
                read_only: element
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok()
                    .and_then(|value| value.CurrentIsReadOnly().ok())
                    .map(|b| b.as_bool()),
                text_pattern: element.GetCurrentPattern(UIA_TextPatternId).is_ok(),
            };
            Some((element, seen))
        }
    }

    /// Whether two elements are the same one; false if UI Automation cannot say.
    fn same(&self, a: &IUIAutomationElement, b: &IUIAutomationElement) -> bool {
        // SAFETY: a call on live interfaces.
        unsafe { self.automation.CompareElements(a, b) }.is_ok_and(|same| same.as_bool())
    }
}

/// What kind of field is at `place`, and the element it was judged by: tried a few times, then unknown.
fn look_up(uia: Option<&Uia>, place: Place, stop: &AtomicBool) -> (FieldKind, Option<IUIAutomationElement>) {
    for attempt in 0..ATTEMPTS {
        if password_edit(place.control) {
            return (FieldKind::Password, None);
        }
        let Some(uia) = uia else {
            return (FieldKind::Unknown, None);
        };
        if let Some((element, seen)) = uia.see() {
            match judge(&seen) {
                Judged::Password => return (FieldKind::Password, Some(element)),
                Judged::Text => return (FieldKind::Text, Some(element)),
                Judged::Unknown => return (FieldKind::Unknown, Some(element)),
                Judged::NotReady => {}
            }
        }
        if stop.load(Ordering::SeqCst) || attempt + 1 == ATTEMPTS {
            break;
        }
        thread::sleep(RETRY);
    }
    (FieldKind::Unknown, None)
}

/// The lookup thread: looks up the field whenever asked, and publishes the answer if the focus is still there.
fn lookups(stop: &AtomicBool) {
    let uia = Uia::new();
    // The element behind the last answer published, and the ticket it was published under.
    let mut last: Option<(u64, IUIAutomationElement)> = None;
    while !stop.load(Ordering::SeqCst) {
        if !WANTED.swap(false, Ordering::SeqCst) {
            thread::park_timeout(IDLE);
            continue;
        }
        let ticket = BOARD.ticket();
        let Some(before) = place() else {
            continue;
        };
        let (kind, element) = look_up(uia.as_ref(), before, stop);
        if stop.load(Ordering::SeqCst) {
            break;
        }
        // A recheck (no event since the last answer) that finds another element: a move Windows never told of.
        if let (Some((at, old)), Some(new), Some(uia)) = (&last, &element, uia.as_ref()) {
            if *at == ticket && !uia.same(old, new) {
                BOARD.moved();
                WANTED.store(true, Ordering::SeqCst);
                continue;
            }
        }
        // The focus moved while looking: look again (the event, if one came, asked already).
        if place() != Some(before) || !BOARD.publish(ticket, before, kind, now_ms()) {
            WANTED.store(true, Ordering::SeqCst);
            continue;
        }
        last = element.map(|element| (ticket, element));
    }
}
