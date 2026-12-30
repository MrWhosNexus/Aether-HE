//! The macOS calls this crate makes, declared by hand: Core Foundation, Core Graphics events, the Accessibility API,
//! Carbon's hotkeys and libdispatch's main queue. Only what is used, as the SDK's headers have it.
#![allow(non_upper_case_globals)]

use std::ffi::{c_char, c_long, c_void, CString};

pub type CFTypeRef = *const c_void;
pub type CFRunLoopRef = *mut c_void;
pub type CFRunLoopSourceRef = *mut c_void;
pub type CFMachPortRef = *mut c_void;
pub type CGEventRef = *mut c_void;
pub type CGEventTapProxy = *mut c_void;
pub type AXError = i32;
pub type OSStatus = i32;

#[repr(C)]
pub struct CFRunLoopSourceContext {
    pub version: c_long,
    pub info: *mut c_void,
    pub retain: *const c_void,
    pub release: *const c_void,
    pub copy_description: *const c_void,
    pub equal: *const c_void,
    pub hash: *const c_void,
    pub schedule: *const c_void,
    pub cancel: *const c_void,
    pub perform: Option<extern "C" fn(*mut c_void)>,
}

pub type TapCallback = extern "C" fn(CGEventTapProxy, u32, CGEventRef, *mut c_void) -> CGEventRef;
pub type AXObserverCallback = extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef, *mut c_void);

#[repr(C)]
#[derive(Default)]
pub struct ProcessSerialNumber {
    high: u32,
    low: u32,
}

#[repr(C)]
pub struct EventTypeSpec {
    pub class: u32,
    pub kind: u32,
}

#[repr(C)]
#[derive(Default)]
pub struct EventHotKeyID {
    pub signature: u32,
    pub id: u32,
}

pub type EventHandler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> OSStatus;

pub const kCFStringEncodingUTF8: u32 = 0x0800_0100;
pub const kCFRunLoopRunHandledSource: i32 = 4;

pub const kCGEventLeftMouseDown: u32 = 1;
pub const kCGEventRightMouseDown: u32 = 3;
pub const kCGEventKeyDown: u32 = 10;
pub const kCGEventKeyUp: u32 = 11;
pub const kCGEventFlagsChanged: u32 = 12;
pub const kCGEventOtherMouseDown: u32 = 25;
pub const kCGEventTapDisabledByTimeout: u32 = 0xFFFF_FFFE;
pub const kCGEventTapDisabledByUserInput: u32 = 0xFFFF_FFFF;
pub const kCGSessionEventTap: u32 = 1;
pub const kCGHeadInsertEventTap: u32 = 0;
pub const kCGEventTapOptionDefault: u32 = 0;
pub const kCGEventTapOptionListenOnly: u32 = 1;
pub const kCGKeyboardEventAutorepeat: u32 = 8;
pub const kCGKeyboardEventKeycode: u32 = 9;
pub const kCGEventSourceUnixProcessID: u32 = 41;
pub const kCGEventSourceUserData: u32 = 42;
pub const kCGEventSourceStatePrivate: i32 = -1;
/// `kCGEventFilterMaskPermitLocal{Mouse,Keyboard,SystemDefined}Events`.
pub const PERMIT_ALL: u32 = 7;

/// `clockid_t`: nanoseconds since startup, not counting sleep, as `mach_absolute_time` counts ticks.
pub const CLOCK_UPTIME_RAW: u32 = 8;

pub const kAXErrorSuccess: AXError = 0;
pub const kAXErrorAttributeUnsupported: AXError = -25205;
pub const kAXErrorNoValue: AXError = -25212;
pub const kAXErrorNotificationAlreadyRegistered: AXError = -25209;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub static kCFRunLoopDefaultMode: CFTypeRef;
    pub static kCFRunLoopCommonModes: CFTypeRef;
    pub static kCFBooleanTrue: CFTypeRef;
    pub static kCFBooleanFalse: CFTypeRef;
    pub static kCFTypeDictionaryKeyCallBacks: c_void;
    pub static kCFTypeDictionaryValueCallBacks: c_void;

    pub fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    pub fn CFGetTypeID(cf: CFTypeRef) -> usize;
    pub fn CFStringGetTypeID() -> usize;
    pub fn CFArrayGetTypeID() -> usize;
    pub fn CFArrayGetCount(array: CFTypeRef) -> c_long;
    pub fn CFArrayGetValueAtIndex(array: CFTypeRef, index: c_long) -> CFTypeRef;
    pub fn CFStringCreateWithCString(allocator: CFTypeRef, text: *const c_char, encoding: u32) -> CFTypeRef;
    pub fn CFStringGetLength(string: CFTypeRef) -> c_long;
    pub fn CFStringGetMaximumSizeForEncoding(length: c_long, encoding: u32) -> c_long;
    pub fn CFStringGetCString(string: CFTypeRef, buffer: *mut c_char, size: c_long, encoding: u32) -> u8;
    pub fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        count: c_long,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;

    pub fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    pub fn CFRunLoopRun();
    pub fn CFRunLoopStop(run_loop: CFRunLoopRef);
    pub fn CFRunLoopRunInMode(mode: CFTypeRef, seconds: f64, return_after_source: u8) -> i32;
    pub fn CFRunLoopWakeUp(run_loop: CFRunLoopRef);
    pub fn CFRunLoopAddSource(run_loop: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFTypeRef);
    pub fn CFRunLoopSourceCreate(
        allocator: CFTypeRef,
        order: c_long,
        context: *mut CFRunLoopSourceContext,
    ) -> CFRunLoopSourceRef;
    pub fn CFRunLoopSourceSignal(source: CFRunLoopSourceRef);
    pub fn CFRunLoopSourceInvalidate(source: CFRunLoopSourceRef);
    pub fn CFMachPortCreateRunLoopSource(
        allocator: CFTypeRef,
        port: CFMachPortRef,
        order: c_long,
    ) -> CFRunLoopSourceRef;
    pub fn CFMachPortInvalidate(port: CFMachPortRef);
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    pub fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events: u64,
        callback: TapCallback,
        info: *mut c_void,
    ) -> CFMachPortRef;
    pub fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    pub fn CGEventTapIsEnabled(tap: CFMachPortRef) -> bool;
    pub fn CGEventTapPostEvent(proxy: CGEventTapProxy, event: CGEventRef);
    pub fn CGEventPost(tap: u32, event: CGEventRef);
    pub fn CGEventCreateKeyboardEvent(source: CFTypeRef, code: u16, down: bool) -> CGEventRef;
    pub fn CGEventGetFlags(event: CGEventRef) -> u64;
    pub fn CGEventSetFlags(event: CGEventRef, flags: u64);
    pub fn CGEventGetTimestamp(event: CGEventRef) -> u64;
    pub fn CGEventSetTimestamp(event: CGEventRef, timestamp: u64);
    pub fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
    pub fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
    pub fn CGEventSourceCreate(state: i32) -> CFTypeRef;
    pub fn CGEventSourceSetLocalEventsSuppressionInterval(source: CFTypeRef, seconds: f64);
    pub fn CGEventSourceSetLocalEventsFilterDuringSuppressionState(source: CFTypeRef, filter: u32, state: u32);

    pub static kAXTrustedCheckOptionPrompt: CFTypeRef;
    pub fn AXIsProcessTrusted() -> u8;
    pub fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> u8;
    pub fn AXUIElementGetTypeID() -> usize;
    pub fn AXUIElementCreateSystemWide() -> CFTypeRef;
    pub fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    pub fn AXUIElementGetPid(element: CFTypeRef, pid: *mut i32) -> AXError;
    pub fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> AXError;
    pub fn AXUIElementCopyAttributeValue(element: CFTypeRef, name: CFTypeRef, value: *mut CFTypeRef) -> AXError;
    pub fn AXUIElementIsAttributeSettable(element: CFTypeRef, name: CFTypeRef, settable: *mut u8) -> AXError;
    pub fn AXUIElementSetAttributeValue(element: CFTypeRef, name: CFTypeRef, value: CFTypeRef) -> AXError;
    pub fn AXObserverCreate(pid: i32, callback: AXObserverCallback, observer: *mut CFTypeRef) -> AXError;
    pub fn AXObserverAddNotification(
        observer: CFTypeRef,
        element: CFTypeRef,
        name: CFTypeRef,
        info: *mut c_void,
    ) -> AXError;
    pub fn AXObserverGetRunLoopSource(observer: CFTypeRef) -> CFRunLoopSourceRef;

    pub fn GetFrontProcess(psn: *mut ProcessSerialNumber) -> OSStatus;
    pub fn GetProcessPID(psn: *const ProcessSerialNumber, pid: *mut i32) -> OSStatus;
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    pub fn IsSecureEventInputEnabled() -> u8;
    pub fn GetApplicationEventTarget() -> *mut c_void;
    pub fn InstallEventHandler(
        target: *mut c_void,
        handler: EventHandler,
        count: usize,
        types: *const EventTypeSpec,
        data: *mut c_void,
        installed: *mut *mut c_void,
    ) -> OSStatus;
    pub fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        wanted: u32,
        actual: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> OSStatus;
    pub fn GetEventClass(event: *mut c_void) -> u32;
    pub fn RegisterEventHotKey(
        code: u32,
        modifiers: u32,
        id: EventHotKeyID,
        target: *mut c_void,
        options: u32,
        registered: *mut *mut c_void,
    ) -> OSStatus;
    pub fn UnregisterEventHotKey(registered: *mut c_void) -> OSStatus;
}

// So that its classes are there to be asked for by name.
#[link(name = "AppKit", kind = "framework")]
extern "C" {}

extern "C" {
    pub static _dispatch_main_q: c_void;
    pub fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    pub fn pthread_main_np() -> i32;
    pub fn mach_absolute_time() -> u64;
    pub fn clock_gettime_nsec_np(clock: u32) -> u64;
}

/// A Core Foundation object this program owns one count of.
pub struct Owned(CFTypeRef);

// SAFETY: the objects kept in one (strings, run loops and their sources, accessibility elements) are documented or, for
// elements, plainly immutable values that may be used and released on any thread.
unsafe impl Send for Owned {}
unsafe impl Sync for Owned {}

impl Owned {
    /// Takes over the count a `Create` or `Copy` call gave. `None` for null.
    ///
    /// # Safety
    /// `cf` is null or an object whose count is the caller's to give away.
    pub unsafe fn new(cf: CFTypeRef) -> Option<Owned> {
        // Not `then_some`: that makes the `Owned` first, and dropping one of null ends the program.
        (!cf.is_null()).then(|| Owned(cf))
    }

    /// Takes a count of its own.
    ///
    /// # Safety
    /// `cf` is a live object.
    pub unsafe fn retained(cf: CFTypeRef) -> Owned {
        Owned(CFRetain(cf))
    }

    pub fn get(&self) -> CFTypeRef {
        self.0
    }

    pub fn string(text: &str) -> Owned {
        let text = CString::new(text).expect("no NUL in a name");
        // SAFETY: a NUL-terminated UTF-8 string.
        unsafe { Owned::new(CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), kCFStringEncodingUTF8)) }
            .expect("a short string can be made")
    }

    /// The text of a string; `None` for anything else.
    pub fn text(cf: CFTypeRef) -> Option<String> {
        // SAFETY: `cf` is live (the caller holds it) and checked to be a string; the buffer and its size match.
        let (ok, buffer) = unsafe {
            if CFGetTypeID(cf) != CFStringGetTypeID() {
                return None;
            }
            let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(cf), kCFStringEncodingUTF8);
            let mut buffer = vec![0u8; usize::try_from(size).ok()? + 1];
            let ok = CFStringGetCString(cf, buffer.as_mut_ptr().cast(), size + 1, kCFStringEncodingUTF8) != 0;
            (ok, buffer)
        };
        let end = buffer.iter().position(|&b| b == 0)?;
        ok.then(|| String::from_utf8_lossy(&buffer[..end]).into_owned())
    }

    pub fn same(&self, other: &Owned) -> bool {
        // SAFETY: both are live.
        unsafe { CFEqual(self.0, other.0) != 0 }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: our count, given up once.
        unsafe { CFRelease(self.0) }
    }
}

/// Whether the user has allowed this program under Privacy & Security > Accessibility. Never asks them.
pub fn trusted() -> bool {
    // SAFETY: no arguments.
    unsafe { AXIsProcessTrusted() != 0 }
}

pub fn on_main_thread() -> bool {
    // SAFETY: no arguments.
    unsafe { pthread_main_np() != 0 }
}
