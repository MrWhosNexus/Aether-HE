//! The low-level keyboard hook (`WH_KEYBOARD_LL`) and the computer's own key state. Task 2.

use std::{
    cell::RefCell,
    io,
    panic::catch_unwind,
    ptr::{null, null_mut},
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
};

use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::{
        ErrorReporting::{WerSetFlags, WER_FAULT_REPORTING_FLAG_NOHEAP},
        LibraryLoader::GetModuleHandleW,
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetKeyState, VIRTUAL_KEY, VK_CAPITAL, VK_F13, VK_LCONTROL, VK_LMENU,
            VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
        },
        WindowsAndMessaging::{
            CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK,
            KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, LLKHF_UP, WH_KEYBOARD_LL,
        },
    },
};

use crate::{win_focus, Computer, Focus, KeyEvent, KeyId, Mods, Origin};

/// `dwExtraInfo` on every event this app injects ("AETH").
pub const OUR_TAG: usize = 0x4145_5448;

/// Called for each key event on the installing thread; `true` keeps the event from the computer. It is called
/// again while it runs (`SendInput` runs the hooks before it returns), so it is `Fn`, not `FnMut`: keep state
/// behind a `RefCell` and let go of it before sending. Events tagged `OUR_TAG` never reach it.
pub type OnKey = Box<dyn Fn(KeyEvent, Origin) -> bool>;

/// The installed hook. Dropping it removes it. It stays on the thread that installed it, which must pump messages.
pub struct Hook {
    handle: HHOOK,
    _not_send: std::marker::PhantomData<*const ()>,
}

/// One hook at a time in the process.
static INSTALLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// What the hook procedure calls. Windows calls it on the thread that installed it.
    static ON_KEY: RefCell<Option<Rc<OnKey>>> = const { RefCell::new(None) };
}

/// Install `WH_KEYBOARD_LL` on this thread. One at a time.
pub fn install(on_key: OnKey) -> io::Result<Hook> {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the keyboard hook is already installed",
        ));
    }
    keep_heap_out_of_error_reports();
    ON_KEY.set(Some(Rc::new(on_key)));
    // SAFETY: `hook_proc` has the signature of a HOOKPROC and lives as long as the program.
    let handle =
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), GetModuleHandleW(null()), 0) };
    if handle.is_null() {
        let error = io::Error::last_os_error();
        forget_handler();
        return Err(error);
    }
    Ok(Hook {
        handle,
        _not_send: std::marker::PhantomData,
    })
}

/// With the hook in, typed text is in this program's memory. Ask Windows Error Reporting to leave the heap out of its
/// reports on this process. It lasts as long as the process and changes no setting. It does not stop reports, and it
/// promises nothing about other memory. A failure changes nothing and is ignored.
fn keep_heap_out_of_error_reports() {
    // SAFETY: a flag for this process only.
    unsafe { WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP) };
}

fn forget_handler() {
    // Dropped after the borrow ends: the handler's own drop may do anything.
    drop(ON_KEY.take());
    INSTALLED.store(false, Ordering::SeqCst);
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: the handle came from SetWindowsHookExW on this thread and is removed only here.
        unsafe { UnhookWindowsHookEx(self.handle) };
        forget_handler();
    }
}

/// The event and its origin from the fields of a `KBDLLHOOKSTRUCT`.
pub fn decode(vk: u32, scan: u32, flags: u32, extra_info: usize) -> (KeyEvent, Origin) {
    let origin = if extra_info == OUR_TAG {
        Origin::Ours
    } else if flags & LLKHF_INJECTED != 0 {
        Origin::Injected
    } else {
        Origin::Physical
    };
    let event = KeyEvent {
        // Scan codes and virtual-key codes fit 16 bits.
        id: KeyId::new(scan as u16, flags & LLKHF_EXTENDED != 0),
        vk: vk as u16,
        down: flags & LLKHF_UP == 0,
    };
    (event, origin)
}

/// Ask the handler. `false`, the key passes, if there is none.
fn deliver(event: KeyEvent, origin: Origin) -> bool {
    // Cloned out, so nothing is borrowed while the handler runs: it is reentrant and may drop the hook.
    let on_key = ON_KEY
        .try_with(|on_key| on_key.borrow().clone())
        .ok()
        .flatten();
    on_key.is_some_and(|on_key| on_key(event, origin))
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lParam points to a KBDLLHOOKSTRUCT for the length of this call.
        let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let (event, origin) = decode(info.vkCode, info.scanCode, info.flags, info.dwExtraInfo);
        // A panic must not unwind into Windows: the key passes instead.
        if origin != Origin::Ours && catch_unwind(|| deliver(event, origin)).unwrap_or(false) {
            return 1;
        }
    }
    // SAFETY: passing the call on unchanged. The first argument is ignored.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// The computer as Windows reports it.
pub struct WinComputer;

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: GetAsyncKeyState only reads key state. The top bit (the sign) is "down".
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

impl Computer for WinComputer {
    /// Windows updates this state after the low-level hooks have run, so during a hook call the key being handled
    /// is not in it yet, as in QMK's `get_mods()` in `process_record_user`.
    fn mods(&self) -> Mods {
        Mods {
            left_shift: is_down(VK_LSHIFT),
            right_shift: is_down(VK_RSHIFT),
            left_ctrl: is_down(VK_LCONTROL),
            right_ctrl: is_down(VK_RCONTROL),
            left_alt: is_down(VK_LMENU),
            right_alt: is_down(VK_RMENU),
            left_gui: is_down(VK_LWIN),
            right_gui: is_down(VK_RWIN),
        }
    }

    /// F13 is physically down now (`GetAsyncKeyState`, which follows the keyboard, not what a hook kept back).
    fn toggle_down(&self) -> bool {
        is_down(VK_F13)
    }

    /// From the focus watcher (`win_focus`): reads only, never waits.
    fn focus(&self) -> Focus {
        win_focus::current()
    }

    /// The toggle bit of `GetKeyState` (`GetAsyncKeyState` has none), read on a new thread.
    ///
    /// `GetKeyState` answers from the calling thread's own copy of the key state, which follows the messages the
    /// thread reads, and the typing thread never reads a key message. Seen on Windows 11 build 26200: after that
    /// copy was made to disagree with the system (`SetKeyboardState`), the same thread still read its copy seconds
    /// later, while a thread started then read the system's state. So a new thread is asked each time (about
    /// 0.3 ms). If none can be started this says on, and the line is not followed.
    fn caps_lock(&self) -> bool {
        std::thread::Builder::new()
            // SAFETY: GetKeyState only reads key state.
            .spawn(|| unsafe { GetKeyState(i32::from(VK_CAPITAL)) & 1 != 0 })
            .ok()
            .and_then(|reader| reader.join().ok())
            .unwrap_or(true)
    }
}
