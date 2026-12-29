//! What macOS wants done on the main thread: the hotkey (F13, while the tap is out) and hearing that another app came
//! to the front. Both are Carbon events, which the app's own event loop delivers there.
//!
//! Nobody waits for the main thread here: it may be waiting for the typing thread, or for a lock its caller holds. What
//! should be is written down, and the main thread makes it so when it gets to it (at once, if the caller is on it).

use std::{
    cell::Cell,
    ffi::c_void,
    mem::size_of,
    panic::{catch_unwind, AssertUnwindSafe},
    ptr::null_mut,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

use crate::{mac_focus, mac_sys::*};

/// `kVK_F13`.
const F13: u32 = 0x69;
const KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const APPLICATION: u32 = u32::from_be_bytes(*b"appl");
const HOT_KEY_PRESSED: u32 = 5;
const APP_FRONT_SWITCHED: u32 = 7;
const HANDLED: OSStatus = 0;
/// `kEventParamDirectObject` and `typeEventHotKeyID`: which hotkey a hotkey event is about.
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
/// What our hotkey was registered as.
const OUR_SIGNATURE: u32 = u32::from_be_bytes(*b"AETH");
const OUR_ID: u32 = 1;
/// `eventNotHandledErr`: the next handler gets it.
const NOT_HANDLED: OSStatus = -9874;

/// The hotkey should be registered.
static HOTKEY: AtomicBool = AtomicBool::new(false);
/// Something here is wanted at all: until then not even the event handler goes in.
static WANTED: AtomicBool = AtomicBool::new(false);
/// Told of each press of the hotkey.
static ON_PRESS: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);

thread_local! {
    /// The main thread's: the event handler is in, and the registered hotkey (or null).
    static HANDLER: Cell<bool> = const { Cell::new(false) };
    static REGISTERED: Cell<*mut c_void> = const { Cell::new(null_mut()) };
}

/// Who hears of a press. `None` for nobody.
pub fn on_press(told: Option<Box<dyn Fn() + Send>>) {
    *ON_PRESS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = told;
}

/// Register the hotkey, or let go of it.
pub fn set_hotkey(on: bool) {
    HOTKEY.store(on, Ordering::SeqCst);
    want();
}

/// Have the main thread's event handler put in, if it is not (for the front-app events).
pub fn want() {
    WANTED.store(true, Ordering::SeqCst);
    if on_main_thread() {
        settle();
    } else {
        // SAFETY: the main queue lives as long as the program; the work takes no context.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, null_mut(), settle_later) };
    }
}

/// Called by whoever may be on the main thread, once the typing thread has said what should be: it is so on return.
pub fn settle_now() {
    if WANTED.load(Ordering::SeqCst) && on_main_thread() {
        settle();
    }
}

extern "C" fn settle_later(_: *mut c_void) {
    settle();
}

/// On the main thread only.
fn settle() {
    // SAFETY: Carbon calls on the main thread, with values that live as long as the program.
    unsafe {
        if !HANDLER.get() {
            let kinds = [
                EventTypeSpec { class: KEYBOARD, kind: HOT_KEY_PRESSED },
                EventTypeSpec { class: APPLICATION, kind: APP_FRONT_SWITCHED },
            ];
            let ok = InstallEventHandler(
                GetApplicationEventTarget(),
                on_event,
                kinds.len(),
                kinds.as_ptr(),
                null_mut(),
                null_mut(),
            );
            HANDLER.set(ok == 0);
        }
        let on = HOTKEY.load(Ordering::SeqCst);
        if on && REGISTERED.get().is_null() {
            let mut registered = null_mut();
            let id = EventHotKeyID { signature: OUR_SIGNATURE, id: OUR_ID };
            // Refused (another program has the key): the shortcut does nothing until it is armed again.
            if RegisterEventHotKey(F13, 0, id, GetApplicationEventTarget(), 0, &mut registered) == 0 {
                REGISTERED.set(registered);
            }
        } else if !on && !REGISTERED.get().is_null() {
            UnregisterEventHotKey(REGISTERED.replace(null_mut()));
        }
    }
}

/// Whether a hotkey event is about F13. The rest of this program can have hotkeys of its own, and their events come to
/// the same handler. `status`: what macOS said when asked for the hotkey's `signature` and `id`.
pub fn is_our_hotkey(status: i32, signature: u32, id: u32) -> bool {
    status == HANDLED && signature == OUR_SIGNATURE && id == OUR_ID
}

/// # Safety
/// A live event of the keyboard class.
unsafe fn is_ours(event: *mut c_void) -> bool {
    let mut id = EventHotKeyID::default();
    let status = GetEventParameter(
        event,
        DIRECT_OBJECT,
        HOT_KEY_ID,
        null_mut(),
        size_of::<EventHotKeyID>(),
        null_mut(),
        (&raw mut id).cast(),
    );
    is_our_hotkey(status, id.signature, id.id)
}

extern "C" fn on_event(_call: *mut c_void, event: *mut c_void, _data: *mut c_void) -> OSStatus {
    // A panic must not unwind into macOS.
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: a live event for the length of this call.
        if unsafe { GetEventClass(event) } == KEYBOARD {
            // SAFETY: as above.
            if !unsafe { is_ours(event) } {
                return NOT_HANDLED;
            }
            if let Some(told) = &*ON_PRESS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) {
                told();
            }
            return HANDLED;
        }
        mac_focus::moved();
        // AppKit listens for this one too.
        NOT_HANDLED
    }))
    .unwrap_or(NOT_HANDLED)
}
