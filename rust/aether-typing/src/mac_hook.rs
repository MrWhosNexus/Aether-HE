//! The event taps, and the events this app makes.
//!
//! The keyboard's is an active tap: it can keep a key from the computer, and every key waits for it. It exists only
//! while writing mode is on, and never without the user's permission (Accessibility): a tap that is made without it
//! can make macOS ask for it, and one that outlives it can leave the keyboard dead.
#![allow(non_upper_case_globals)] // Apple's names, matched on

use std::{
    cell::Cell,
    ffi::c_void,
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{
    mac_send::{age, wait, Kind, Stroke, Tapped, Wait},
    mac_sys::*,
    Origin,
};

/// `kCGEventSourceUserData` on every key this app makes ("AETH"), as `dwExtraInfo` on Windows.
const OUR_TAG: i64 = 0x4145_5448;
/// On the bell ("AETB").
const BELL_TAG: i64 = 0x4145_5442;
/// The bell's key code: no keyboard has it, and it is only ever let go, never pressed, so it means nothing to a program
/// that gets it because the tap has just gone.
const BELL_CODE: u16 = 0x6C;

const fn bit(event: u32) -> u64 {
    1 << event
}
const KEYS: u64 = bit(kCGEventKeyDown) | bit(kCGEventKeyUp) | bit(kCGEventFlagsChanged);
const CLICKS: u64 = bit(kCGEventLeftMouseDown) | bit(kCGEventRightMouseDown) | bit(kCGEventOtherMouseDown);

/// What a tap can bring.
pub enum Got {
    Key(Tapped),
    Bell,
    Click,
    /// macOS switched the tap off (it was slow, or asked to): keys went by unseen. It is on again, if it may be.
    Disabled,
}

/// Puts events in ahead of the one being handled.
pub struct Ahead<'a> {
    proxy: CGEventTapProxy,
    /// The time of the event being handled: what is put in ahead of it gets the same.
    time: u64,
    maker: &'a Maker,
    port: CFMachPortRef,
}

impl Ahead<'_> {
    /// Whether macOS still waits for the event being handled.
    pub fn wait(&self) -> Wait {
        // SAFETY: the port of the tap whose callback this runs in; the clocks take no pointers.
        let (enabled, ns, ticks) =
            unsafe { (CGEventTapIsEnabled(self.port), clock_gettime_nsec_np(CLOCK_UPTIME_RAW), mach_absolute_time()) };
        wait(enabled, age(self.time, ns, ticks))
    }

    pub fn post(&self, stroke: Stroke) {
        if let Some(event) = self.maker.make(stroke.code, stroke.down, stroke.flags, OUR_TAG) {
            // SAFETY: a live event, and the proxy of the callback this runs in.
            unsafe {
                CGEventSetTimestamp(event.get().cast_mut(), self.time);
                CGEventTapPostEvent(self.proxy, event.get().cast_mut());
            }
        }
    }
}

/// Makes this app's events. Its source has a state of its own, so nothing here counts as a key of the user's, and it
/// never makes macOS ignore the real keyboard for a while (posted events do so by default).
pub struct Maker(Option<Owned>);

impl Maker {
    pub fn new() -> Self {
        // SAFETY: plain calls on the new source.
        unsafe {
            let source = Owned::new(CGEventSourceCreate(kCGEventSourceStatePrivate));
            if let Some(source) = &source {
                CGEventSourceSetLocalEventsSuppressionInterval(source.get(), 0.0);
                for state in [0, 1] {
                    CGEventSourceSetLocalEventsFilterDuringSuppressionState(source.get(), PERMIT_ALL, state);
                }
            }
            Self(source)
        }
    }

    fn make(&self, code: u16, down: bool, flags: u64, tag: i64) -> Option<Owned> {
        let source = self.0.as_ref().map_or(null(), Owned::get);
        // SAFETY: a live source or null, which stands for the default one.
        unsafe {
            let event = Owned::new(CGEventCreateKeyboardEvent(source, code, down).cast_const())?;
            CGEventSetFlags(event.get().cast_mut(), flags);
            CGEventSetIntegerValueField(event.get().cast_mut(), kCGEventSourceUserData, tag);
            Some(event)
        }
    }

    /// Send the bell to our own tap. `flags` are the ones in force, so it changes nothing on its way.
    pub fn ring(&self, flags: u64) {
        if let Some(event) = self.make(BELL_CODE, false, flags, BELL_TAG) {
            // SAFETY: a live event. A new one has no time, and the bell can come too late as a key can.
            unsafe {
                CGEventSetTimestamp(event.get().cast_mut(), clock_gettime_nsec_np(CLOCK_UPTIME_RAW));
                CGEventPost(kCGSessionEventTap, event.get().cast_mut());
            }
        }
    }
}

/// Called on the installing thread, from its run loop. True lets the event through.
type OnEvent = Box<dyn Fn(Got, &Ahead) -> bool>;

struct Handler {
    on_event: OnEvent,
    maker: Maker,
    /// The tap's own port, to switch it on again. Null until it is made.
    port: Cell<CFMachPortRef>,
}

/// An event tap. Dropping it removes it. It stays on the thread that made it, whose run loop calls the handler.
pub struct Tap {
    port: Owned,
    source: Owned,
    /// Owned; freed after the tap is gone.
    handler: *mut Handler,
    keys: bool,
}

/// One keyboard tap at a time in the process.
static INSTALLED: AtomicBool = AtomicBool::new(false);

impl Tap {
    /// The active keyboard tap, ahead of the ones already there.
    pub fn keys(on_event: OnEvent) -> io::Result<Tap> {
        if !trusted() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if INSTALLED.swap(true, Ordering::SeqCst) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Tap::new(KEYS, kCGEventTapOptionDefault, on_event, true).inspect_err(|_| INSTALLED.store(false, Ordering::SeqCst))
    }

    /// Hears of mouse buttons going down. Listens only: no click waits for it.
    pub fn clicks(on_event: OnEvent) -> io::Result<Tap> {
        if !trusted() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Tap::new(CLICKS, kCGEventTapOptionListenOnly, on_event, false)
    }

    fn new(events: u64, options: u32, on_event: OnEvent, keys: bool) -> io::Result<Tap> {
        let handler = Box::into_raw(Box::new(Handler { on_event, maker: Maker::new(), port: Cell::new(null_mut()) }));
        // SAFETY: `tap_proc` lives as long as the program, `handler` until the tap is gone.
        unsafe {
            let port = Owned::new(
                CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, options, events, tap_proc, handler.cast())
                    .cast_const(),
            );
            let source = port.as_ref().and_then(|port| {
                Owned::new(CFMachPortCreateRunLoopSource(null(), port.get().cast_mut(), 0).cast_const())
            });
            let (Some(port), Some(source)) = (port, source) else {
                drop(Box::from_raw(handler));
                return Err(io::Error::other("macOS did not allow the event tap"));
            };
            (*handler).port.set(port.get().cast_mut());
            CFRunLoopAddSource(CFRunLoopGetCurrent(), source.get().cast_mut(), kCFRunLoopCommonModes);
            Ok(Tap { port, source, handler, keys })
        }
    }

    pub fn is_enabled(&self) -> bool {
        // SAFETY: a live port.
        unsafe { CGEventTapIsEnabled(self.port.get().cast_mut()) }
    }

    pub fn maker(&self) -> &Maker {
        // SAFETY: ours until the drop; the callback only ever shares it too.
        unsafe { &(*self.handler).maker }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: our own port and source, on the thread whose run loop has them: no callback is running, and none
        // comes once they are invalid, so the handler can go.
        unsafe {
            CGEventTapEnable(self.port.get().cast_mut(), false);
            CFMachPortInvalidate(self.port.get().cast_mut());
            CFRunLoopSourceInvalidate(self.source.get().cast_mut());
            drop(Box::from_raw(self.handler));
        }
        if self.keys {
            INSTALLED.store(false, Ordering::SeqCst);
        }
    }
}

/// What an event is. `None` for one no tap here asked for.
fn read(kind: u32, event: CGEventRef) -> Option<Got> {
    // SAFETY: the event is live for the length of the callback.
    let field = |field| unsafe { CGEventGetIntegerValueField(event, field) };
    let kind = match kind {
        kCGEventTapDisabledByTimeout | kCGEventTapDisabledByUserInput => return Some(Got::Disabled),
        kCGEventLeftMouseDown | kCGEventRightMouseDown | kCGEventOtherMouseDown => return Some(Got::Click),
        kCGEventKeyDown => Kind::Down,
        kCGEventKeyUp => Kind::Up,
        kCGEventFlagsChanged => Kind::Flags,
        _ => return None,
    };
    let origin = match field(kCGEventSourceUserData) {
        BELL_TAG => return Some(Got::Bell),
        OUR_TAG => Origin::Ours,
        // A keyboard's events come from no process.
        _ if field(kCGEventSourceUnixProcessID) != 0 => Origin::Injected,
        _ => Origin::Physical,
    };
    Some(Got::Key(Tapped {
        kind,
        code: field(kCGKeyboardEventKeycode) as u16,
        // SAFETY: as above.
        flags: unsafe { CGEventGetFlags(event) },
        repeat: field(kCGKeyboardEventAutorepeat) != 0,
        origin,
    }))
}

extern "C" fn tap_proc(proxy: CGEventTapProxy, kind: u32, event: CGEventRef, info: *mut c_void) -> CGEventRef {
    // A panic must not unwind into macOS: the event passes instead.
    let pass = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the handler lives until the tap is gone, on this thread.
        let handler = unsafe { &*info.cast::<Handler>() };
        let Some(got) = read(kind, event) else {
            return true;
        };
        // Never without the permission: a tap macOS no longer serves would hold every key up.
        if matches!(got, Got::Disabled) && trusted() {
            // SAFETY: the port lives as long as the handler.
            unsafe { CGEventTapEnable(handler.port.get(), true) };
        }
        // SAFETY: a "disabled" call may come without an event.
        let time = if event.is_null() { 0 } else { unsafe { CGEventGetTimestamp(event) } };
        (handler.on_event)(got, &Ahead { proxy, time, maker: &handler.maker, port: handler.port.get() })
    }))
    .unwrap_or(true);
    if pass {
        event
    } else {
        null_mut()
    }
}
