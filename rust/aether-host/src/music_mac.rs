//! macOS side of the music capture: a Core Audio process tap (macOS 14.2+) on
//! everything the Mac plays. The tap is read through a private aggregate
//! device that holds nothing else, so no input device (a headset's
//! microphone) is ever opened. Samples stay in a small ring in memory.
//!
//! Permission: macOS asks once ("System Audio Recording"). A refused tap still
//! opens and runs but delivers zeros, exactly like a Mac that plays nothing,
//! and there is no public API that tells the two apart. So it is not guessed.

use std::collections::VecDeque;
use std::ffi::{c_char, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::{addr_of, null, null_mut};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::msg_send;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUUID};

use crate::music_capture::{CaptureBackend, CaptureStream};

/// Longest `read()` waits for a block, like the Windows event wait.
const READ_WAIT: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_millis(4);
/// How often `read()` looks for a new sample rate or a dead tap.
const FORMAT_CHECK: Duration = Duration::from_secs(1);
/// Samples kept for a late reader (0.7 s at 48 kHz). A power of two, so the
/// slot of a wrapping counter stays right.
const RING: usize = 1 << 15;

// ----------------------- Core Audio -----------------------

type OsStatus = i32;
type ObjectId = u32;
type IoProcId = *mut c_void;
type CreateTap = unsafe extern "C" fn(*const AnyObject, *mut ObjectId) -> OsStatus;
type DestroyTap = unsafe extern "C" fn(ObjectId) -> OsStatus;
type IoProc = unsafe extern "C" fn(ObjectId, *const c_void, *const BufferList, *const c_void, *mut BufferList, *const c_void, *mut c_void) -> OsStatus;

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct StreamFormat {
    rate: f64,
    id: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}

#[repr(C)]
struct Buffer {
    channels: u32,
    bytes: u32,
    data: *mut c_void,
}

/// `AudioBufferList`: `count` buffers follow, the first one is declared.
#[repr(C)]
struct BufferList {
    count: u32,
    first: [Buffer; 1],
}

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyData(id: ObjectId, addr: *const Address, qual_size: u32, qual: *const c_void, size: *mut u32, data: *mut c_void) -> OsStatus;
    fn AudioHardwareCreateAggregateDevice(desc: *const c_void, id: *mut ObjectId) -> OsStatus;
    fn AudioHardwareDestroyAggregateDevice(id: ObjectId) -> OsStatus;
    fn AudioDeviceCreateIOProcID(dev: ObjectId, f: IoProc, client: *mut c_void, id: *mut IoProcId) -> OsStatus;
    fn AudioDeviceDestroyIOProcID(dev: ObjectId, id: IoProcId) -> OsStatus;
    fn AudioDeviceStart(dev: ObjectId, id: IoProcId) -> OsStatus;
    fn AudioDeviceStop(dev: ObjectId, id: IoProcId) -> OsStatus;
}

extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}
const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;

const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

const SYSTEM_OBJECT: ObjectId = 1;
const SCOPE_GLOBAL: u32 = fourcc(b"glob");
const DEFAULT_OUTPUT: u32 = fourcc(b"dOut");
const DEVICE_UID: u32 = fourcc(b"uid ");
const OBJECT_NAME: u32 = fourcc(b"lnam");
const TAP_FORMAT: u32 = fourcc(b"tfmt");
const FORMAT_LPCM: u32 = fourcc(b"lpcm");
const FLAG_FLOAT: u32 = 1;
const FLAG_BIG_ENDIAN: u32 = 2;

/// An OSStatus as people look it up: the four letters when it has them.
fn check(what: &str, st: OsStatus) -> Result<(), String> {
    if st == 0 {
        return Ok(());
    }
    let b = (st as u32).to_be_bytes();
    if b.iter().all(|c| (0x20..0x7f).contains(c)) {
        Err(format!("{what}: '{}'", String::from_utf8_lossy(&b)))
    } else {
        Err(format!("{what}: {st}"))
    }
}

/// # Safety
/// `T` must be the plain C type Core Audio documents for `selector`.
unsafe fn property<T: Copy>(id: ObjectId, selector: u32, zero: T) -> Result<T, String> {
    let addr = Address { selector, scope: SCOPE_GLOBAL, element: 0 };
    let want = size_of::<T>() as u32;
    let (mut out, mut size) = (zero, want);
    check("property", AudioObjectGetPropertyData(id, &addr, 0, null(), &mut size, (&raw mut out).cast()))?;
    if size == want { Ok(out) } else { Err("property: wrong size".into()) }
}

fn string_property(id: ObjectId, selector: u32) -> Option<String> {
    // SAFETY: both selectors used here return a CFString the caller owns;
    // CFString and NSString are the same object.
    let s = unsafe { Retained::from_raw(property::<*mut NSString>(id, selector, null_mut()).ok()?) }?;
    Some(s.to_string())
}

/// What macOS 14.2 added, looked up at run time: linking it directly would
/// keep the whole app from starting on an older macOS.
struct TapApi {
    create: CreateTap,
    destroy: DestroyTap,
    description: &'static AnyClass,
}

fn tap_api() -> Option<TapApi> {
    let sym = |name: &CStr| {
        // SAFETY: a lookup by name in the libraries already loaded.
        let p = unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) };
        (!p.is_null()).then_some(p)
    };
    let create = sym(c"AudioHardwareCreateProcessTap")?;
    let destroy = sym(c"AudioHardwareDestroyProcessTap")?;
    let description = AnyClass::get(c"CATapDescription")?;
    // SAFETY: the signatures in CoreAudio/AudioHardwareTapping.h.
    unsafe { Some(TapApi { create: std::mem::transmute::<*mut c_void, CreateTap>(create), destroy: std::mem::transmute::<*mut c_void, DestroyTap>(destroy), description }) }
}

/// Whether this macOS has process taps. Opens nothing, asks nothing.
pub fn supported() -> bool {
    tap_api().is_some()
}

// ----------------------- samples -----------------------

/// Calls `f` with the mean of all channels, frame by frame. Works for one
/// interleaved buffer, one buffer per channel, or a mix. Runs on the audio
/// thread: no allocation, no lock.
///
/// # Safety
/// `list` is null or points at `count` buffers of float32 samples.
unsafe fn each_mono(list: *const BufferList, mut f: impl FnMut(f32)) {
    if list.is_null() {
        return;
    }
    let bufs = std::slice::from_raw_parts(addr_of!((*list).first).cast::<Buffer>(), (*list).count as usize);
    let usable = || bufs.iter().filter(|b| b.channels > 0 && !b.data.is_null());
    let frames = usable().map(|b| b.bytes as usize / size_of::<f32>() / b.channels as usize).min().unwrap_or(0);
    let channels: usize = usable().map(|b| b.channels as usize).sum();
    for i in 0..frames {
        let mut sum = 0.0f32;
        for b in usable() {
            let n = b.channels as usize;
            let p = b.data.cast::<f32>().add(i * n);
            for c in 0..n {
                sum += p.add(c).read_unaligned();
            }
        }
        let v = sum / channels as f32;
        // One NaN would stay in the analyser's running averages for good.
        f(if v.is_finite() { v } else { 0.0 });
    }
}

/// One writer (the audio thread), one reader. The writer never waits: when the
/// reader is late the oldest samples are lost, which is right for lights.
struct Ring {
    slots: Box<[AtomicU32]>,
    written: AtomicUsize,
}

impl Ring {
    fn new() -> Self {
        Ring { slots: (0..RING).map(|_| AtomicU32::new(0)).collect(), written: AtomicUsize::new(0) }
    }

    /// # Safety
    /// As [`each_mono`]; only one thread may push.
    unsafe fn push(&self, list: *const BufferList) {
        let mut w = self.written.load(Ordering::Relaxed);
        each_mono(list, |v| {
            self.slots[w % RING].store(v.to_bits(), Ordering::Relaxed);
            w = w.wrapping_add(1);
        });
        self.written.store(w, Ordering::Release);
    }

    /// Everything since `read`, at most `RING` samples.
    fn drain(&self, read: &mut usize, mut f: impl FnMut(f32)) {
        let w = self.written.load(Ordering::Acquire);
        let n = w.wrapping_sub(*read).min(RING);
        for i in (1..=n).rev() {
            f(f32::from_bits(self.slots[w.wrapping_sub(i) % RING].load(Ordering::Relaxed)));
        }
        *read = w;
    }
}

/// Streaming rate conversion: whole multiples are averaged away first (96 and
/// 192 kHz), the rest is linear. Enough for a spectrum that drives lights.
struct Resampler {
    from: f64,
    to: f64,
    group: u32,
    step: f64,
    sum: f32,
    n: u32,
    prev: f32,
    pos: f64,
}

impl Resampler {
    fn new(from: f64, to: f64) -> Self {
        let group = (from / to).floor().max(1.0);
        Resampler { from, to, group: group as u32, step: from / group / to, sum: 0.0, n: 0, prev: 0.0, pos: 0.0 }
    }

    fn feed(&mut self, x: f32, out: &mut VecDeque<f32>) {
        if self.from == self.to {
            out.push_back(x);
            return;
        }
        self.sum += x;
        self.n += 1;
        if self.n < self.group {
            return;
        }
        let x = self.sum / self.n as f32;
        (self.sum, self.n) = (0.0, 0);
        while self.pos < 1.0 {
            out.push_back(self.prev + (x - self.prev) * self.pos as f32);
            self.pos += self.step;
        }
        self.pos -= 1.0;
        self.prev = x;
    }
}

/// The rate of a format we can read. Taps are float32; anything else would be
/// read as noise.
fn usable_rate(f: &StreamFormat) -> Result<f64, String> {
    let float32 = f.id == FORMAT_LPCM && f.bits == 32 && f.flags & FLAG_FLOAT != 0 && f.flags & FLAG_BIG_ENDIAN == 0;
    if float32 && (4_000.0..=1_000_000.0).contains(&f.rate) {
        Ok(f.rate)
    } else {
        Err("unexpected audio format".into())
    }
}

unsafe extern "C" fn io_proc(_: ObjectId, _: *const c_void, input: *const BufferList, _: *const c_void, _: *mut BufferList, _: *const c_void, client: *mut c_void) -> OsStatus {
    // A panic must not cross into Core Audio.
    let _ = catch_unwind(AssertUnwindSafe(|| (*client.cast::<Ring>()).push(input)));
    0
}

// ----------------------- backend -----------------------

pub struct MacBackend;

impl CaptureBackend for MacBackend {
    fn enter(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn leave(&mut self) {}

    fn default_device(&mut self) -> Option<(String, String)> {
        autoreleasepool(|_| {
            // SAFETY: an AudioObjectID; 0 means there is no output.
            let id = unsafe { property::<ObjectId>(SYSTEM_OBJECT, DEFAULT_OUTPUT, 0) }.ok().filter(|id| *id != 0)?;
            Some((string_property(id, DEVICE_UID)?, string_property(id, OBJECT_NAME).unwrap_or_default()))
        })
    }

    /// The tap covers every output, so `dev_id` only decides when to reopen.
    fn open(&mut self, _dev_id: &str, rate: u32, frames: usize) -> Result<Box<dyn CaptureStream>, String> {
        autoreleasepool(|_| Ok(Box::new(MacStream::open(rate, frames)?) as Box<dyn CaptureStream>))
    }
}

/// The three Core Audio objects, filled in as they are made. Dropping it at
/// any point undoes what exists, last made first.
struct Tap {
    api: TapApi,
    tap: ObjectId,
    device: ObjectId,
    proc_id: IoProcId,
    ring: Arc<Ring>,
}

impl Tap {
    fn open(ring: Arc<Ring>) -> Result<Self, String> {
        let api = tap_api().ok_or(crate::music_capture::MSG_MACOS_TOO_OLD)?;
        let mut t = Tap { api, tap: 0, device: 0, proc_id: null_mut(), ring };
        let none = NSArray::<NSNumber>::new();
        // SAFETY: selectors and types from CoreAudio/CATapDescription.h.
        let (desc, uid) = unsafe {
            let desc: Allocated<AnyObject> = msg_send![t.api.description, alloc];
            let desc: Option<Retained<AnyObject>> = msg_send![desc, initStereoGlobalTapButExcludeProcesses: &*none];
            let desc = desc.ok_or("no tap description")?;
            let _: () = msg_send![&*desc, setName: &*NSString::from_str("AETHER HE music lights")];
            let _: () = msg_send![&*desc, setPrivate: true];
            let _: () = msg_send![&*desc, setMuteBehavior: 0isize]; // CATapUnmuted: the music stays audible
            let uuid: Retained<NSUUID> = msg_send![&*desc, UUID];
            (desc, uuid.UUIDString())
        };
        // SAFETY: a live description and a place for the new id.
        check("create tap", unsafe { (t.api.create)(&*desc, &mut t.tap) })?;

        let key = NSString::from_str;
        let yes = NSNumber::new_i32(1);
        let sub_tap = NSDictionary::<NSString, AnyObject>::from_slices(&[&*key("uid")], &[&**uid as &AnyObject]);
        let taps = NSArray::from_slice(&[&*sub_tap]);
        // No "subdevices": the output device would bring a headset's
        // microphone with it. The tap itself keeps the time.
        let desc = NSDictionary::<NSString, AnyObject>::from_slices(
            &[&*key("uid"), &*key("name"), &*key("private"), &*key("taps")],
            &[
                &**key(&format!("io.github.mrwhosnexus.AetherHE.music.{}", NSUUID::new().UUIDString())) as &AnyObject,
                &**key("AETHER HE music lights"),
                &**yes,
                &**taps,
            ],
        );
        // SAFETY: NSDictionary is a CFDictionary; the ring outlives the IOProc (see Drop).
        unsafe {
            check("create device", AudioHardwareCreateAggregateDevice((&raw const *desc).cast(), &mut t.device))?;
            check("create callback", AudioDeviceCreateIOProcID(t.device, io_proc, Arc::as_ptr(&t.ring).cast_mut().cast(), &mut t.proc_id))?;
            check("start", AudioDeviceStart(t.device, t.proc_id))?;
        }
        Ok(t)
    }

    fn rate(&self) -> Result<f64, String> {
        // SAFETY: kAudioTapPropertyFormat is an AudioStreamBasicDescription.
        usable_rate(&unsafe { property(self.tap, TAP_FORMAT, StreamFormat::default()) }?)
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: each id is one we made and still own.
        unsafe {
            if !self.proc_id.is_null() {
                AudioDeviceStop(self.device, self.proc_id);
                if AudioDeviceDestroyIOProcID(self.device, self.proc_id) != 0 {
                    // The callback may still be registered: leak the ring
                    // rather than let it write into freed memory.
                    std::mem::forget(self.ring.clone());
                }
            }
            if self.device != 0 {
                AudioHardwareDestroyAggregateDevice(self.device);
            }
            if self.tap != 0 {
                (self.api.destroy)(self.tap);
            }
        }
    }
}

struct MacStream {
    tap: Option<Tap>,
    ring: Arc<Ring>,
    read: usize,
    resampler: Resampler,
    mono: VecDeque<f32>,
    hop: usize,
    next_check: Instant,
}

impl MacStream {
    fn open(rate: u32, hop: usize) -> Result<Self, String> {
        let ring = Arc::new(Ring::new());
        let tap = Tap::open(ring.clone())?;
        let resampler = Resampler::new(tap.rate()?, rate as f64);
        Ok(MacStream { tap: Some(tap), ring, read: 0, resampler, mono: VecDeque::new(), hop, next_check: Instant::now() + FORMAT_CHECK })
    }
}

impl CaptureStream for MacStream {
    fn read(&mut self) -> Result<Vec<f32>, String> {
        let tap = self.tap.as_ref().ok_or("closed")?;
        let start = Instant::now();
        if start >= self.next_check {
            // The rate can change under the same device (Audio MIDI Setup, a
            // headset going into a call). An error here = the tap is gone.
            self.next_check = start + FORMAT_CHECK;
            let rate = tap.rate()?;
            if rate != self.resampler.from {
                self.resampler = Resampler::new(rate, self.resampler.to);
            }
        }
        loop {
            if self.mono.len() < self.hop {
                let (resampler, mono) = (&mut self.resampler, &mut self.mono);
                self.ring.drain(&mut self.read, |v| resampler.feed(v, mono));
            }
            if self.mono.len() >= self.hop {
                return Ok(self.mono.drain(..self.hop).collect());
            }
            if start.elapsed() >= READ_WAIT {
                return Ok(Vec::new());
            }
            // Polled, because waking a thread is not safe on the audio thread.
            thread::sleep(POLL);
        }
    }

    fn close(&mut self) {
        self.tap = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real `AudioBufferList` in memory: `(channels, samples)` per buffer.
    fn with_list<R>(bufs: &mut [(u32, Vec<f32>)], f: impl FnOnce(*const BufferList) -> R) -> R {
        #[repr(C)]
        struct Many {
            count: u32,
            bufs: [Buffer; 8],
        }
        let mut m = Many { count: bufs.len() as u32, bufs: std::array::from_fn(|_| Buffer { channels: 0, bytes: 0, data: null_mut() }) };
        for (b, (channels, data)) in m.bufs.iter_mut().zip(bufs) {
            *b = Buffer { channels: *channels, bytes: (data.len() * 4) as u32, data: data.as_mut_ptr().cast() };
        }
        f((&raw const m).cast())
    }

    fn mono(mut bufs: Vec<(u32, Vec<f32>)>) -> Vec<f32> {
        let mut out = Vec::new();
        with_list(&mut bufs, |l| unsafe { each_mono(l, |v| out.push(v)) });
        out
    }

    #[test]
    fn downmix_is_the_mean_in_every_layout() {
        assert_eq!(mono(vec![(1, vec![0.5, -0.5])]), [0.5, -0.5]);
        assert_eq!(mono(vec![(2, vec![1.0, 0.0, 0.5, -0.5])]), [0.5, 0.0]);
        assert_eq!(mono(vec![(1, vec![1.0, 0.5]), (1, vec![0.0, -0.5])]), [0.5, 0.0]);
        assert_eq!(mono(vec![(6, vec![6.0, 0.0, 0.0, 0.0, 0.0, 0.0])]), [1.0]);
        // mixed: three channels in two buffers
        assert_eq!(mono(vec![(2, vec![3.0, 0.0]), (1, vec![3.0])]), [2.0]);
    }

    #[test]
    fn odd_buffers_are_harmless() {
        assert!(mono(vec![]).is_empty());
        assert!(mono(vec![(0, vec![1.0])]).is_empty());
        assert_eq!(mono(vec![(1, vec![1.0, 1.0, 1.0]), (1, vec![1.0])]), [1.0], "the shortest buffer decides");
        assert_eq!(mono(vec![(2, vec![1.0, 1.0, 9.0])]), [1.0], "half a frame is dropped");
        assert_eq!(mono(vec![(1, vec![f32::NAN, f32::INFINITY, 0.25])]), [0.0, 0.0, 0.25]);
        let mut n = 0;
        unsafe { each_mono(null(), |_| n += 1) };
        with_list(&mut [], |l| unsafe {
            let mut one = std::ptr::read(l);
            one.count = 1;
            one.first[0] = Buffer { channels: 2, bytes: 64, data: null_mut() };
            each_mono(&one, |_| n += 1);
        });
        assert_eq!(n, 0);
    }

    fn drain(r: &Ring, read: &mut usize) -> Vec<f32> {
        let mut out = Vec::new();
        r.drain(read, |v| out.push(v));
        out
    }

    #[test]
    fn ring_keeps_order_and_only_the_newest() {
        let r = Ring::new();
        let mut read = 0;
        let push = |data: Vec<f32>| with_list(&mut [(1, data)], |l| unsafe { r.push(l) });
        assert!(drain(&r, &mut read).is_empty());
        push(vec![1.0, 2.0]);
        push(vec![3.0]);
        assert_eq!(drain(&r, &mut read), [1.0, 2.0, 3.0]);
        assert!(drain(&r, &mut read).is_empty());
        for k in 0..5 {
            push((0..RING / 2).map(|i| (k * RING / 2 + i) as f32).collect());
        }
        let got = drain(&r, &mut read);
        assert_eq!(got.len(), RING);
        assert!(got.iter().enumerate().all(|(i, v)| *v == (RING * 3 / 2 + i) as f32));
        assert!(drain(&r, &mut read).is_empty());
    }

    #[test]
    fn ring_counter_may_wrap() {
        let r = Ring::new();
        r.written.store(usize::MAX - 1, Ordering::Relaxed);
        let mut read = usize::MAX - 1;
        with_list(&mut [(1, vec![1.0, 2.0, 3.0, 4.0])], |l| unsafe { r.push(l) });
        assert_eq!(drain(&r, &mut read), [1.0, 2.0, 3.0, 4.0]);
    }

    /// One second of a sine through the resampler, as (samples, rising zero crossings, peak).
    fn sine(from: f64, hz: f64) -> (usize, usize, f32) {
        let mut rs = Resampler::new(from, 48_000.0);
        let mut out = VecDeque::new();
        for i in 0..from as usize {
            rs.feed((i as f64 * hz * std::f64::consts::TAU / from).sin() as f32, &mut out);
        }
        let v: Vec<f32> = out.into();
        (v.len(), v.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count(), v.iter().fold(0.0, |a, x| a.max(x.abs())))
    }

    #[test]
    fn resampling_keeps_length_pitch_and_level() {
        for from in [8_000.0, 16_000.0, 24_000.0, 44_100.0, 48_000.0, 88_200.0, 96_000.0, 176_400.0, 192_000.0] {
            let (len, crossings, peak) = sine(from, 440.0);
            assert!((47_990..=48_010).contains(&len), "{from}: {len}");
            assert!((438..=440).contains(&crossings), "{from}: {crossings}");
            assert!((0.98..=1.001).contains(&peak), "{from}: {peak}");
        }
        let mut rs = Resampler::new(48_000.0, 48_000.0);
        let mut out = VecDeque::new();
        [0.1, 0.2, 0.3].iter().for_each(|x| rs.feed(*x, &mut out));
        assert_eq!(out, [0.1, 0.2, 0.3], "the same rate passes through");
    }

    #[test]
    fn only_float32_is_read() {
        let ok = StreamFormat { rate: 44_100.0, id: FORMAT_LPCM, flags: FLAG_FLOAT, bits: 32, channels: 2, ..Default::default() };
        assert_eq!(usable_rate(&ok), Ok(44_100.0));
        assert!(usable_rate(&StreamFormat { flags: 4, ..ok }).is_err());
        assert!(usable_rate(&StreamFormat { bits: 64, ..ok }).is_err());
        assert!(usable_rate(&StreamFormat { rate: 0.0, ..ok }).is_err());
        assert!(usable_rate(&StreamFormat { rate: f64::NAN, ..ok }).is_err());
    }

    #[test]
    fn status_text_and_c_layout() {
        assert_eq!(check("x", 0), Ok(()));
        assert_eq!(check("x", i32::from_be_bytes(*b"nope")), Err("x: 'nope'".into()));
        assert_eq!(check("x", -50), Err("x: -50".into()));
        assert_eq!(size_of::<StreamFormat>(), 40);
        assert_eq!(std::mem::offset_of!(BufferList, first), 8);
    }

    /// Opens the real tap for 3 s and prints the level, never the sound. macOS
    /// may ask for permission in the name of the app that runs the test.
    #[test]
    #[ignore = "captures this Mac's sound output; run by hand with --ignored --nocapture"]
    fn live_tap() {
        let mut b = MacBackend;
        let dev = b.default_device().expect("an output device");
        println!("supported: {}, output: {}", supported(), dev.1);
        for round in 1..=2 {
            let t0 = Instant::now();
            let mut s = MacStream::open(48_000, 480).expect("open");
            println!("round {round}: opened in {:?}, tap rate {}", t0.elapsed(), s.resampler.from);
            let (t0, mut samples, mut empty, mut peak) = (Instant::now(), 0, 0, 0.0f32);
            while t0.elapsed() < Duration::from_secs(3) {
                let block = s.read().expect("read");
                samples += block.len();
                empty += block.is_empty() as u32;
                peak = block.iter().fold(peak, |a, v| a.max(v.abs()));
            }
            let frames = s.ring.written.load(Ordering::Relaxed);
            let t0 = Instant::now();
            s.close();
            println!("  {frames} frames from the callback, {samples} samples read, {empty} empty reads, peak {peak:.6}, closed in {:?}", t0.elapsed());
            assert_eq!(s.ring.written.load(Ordering::Relaxed), { thread::sleep(Duration::from_millis(100)); s.ring.written.load(Ordering::Relaxed) }, "no callback after close");
            assert!(s.read().is_err());
        }
    }
}
