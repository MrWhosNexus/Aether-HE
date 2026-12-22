//! A safe wrapper over the vendored C core (`keyboard.h`, `model.h`). The declarations are here; the binary that uses
//! this links a build of the core (see the crate docs). The C keeps its state in globals, so one `Engine` exists at a
//! time and it stays on its thread. The C's `int` enums and `kb_out_t` are mirrored by hand: keep them in step with
//! `keyboard.h`.

use std::cell::Cell;
use std::ffi::c_int;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// `rules.h` `KB_MAX_WORD`, plus the space after a fixed word.
const KB_MAX_TEXT: usize = 24 + 1;
/// `model.h`.
const MS_SYMBOLS: usize = 43;
const MS_CONTEXT: u8 = 64;

/// `kb_out_t`.
#[repr(C)]
struct KbOut {
    kind: c_int,
    count: u8,
    text: [u8; KB_MAX_TEXT + 1],
}

extern "C" {
    fn kb_open(packed_model: *const u8, packed_words: *const u8, packed_guard: *const u8) -> bool;
    fn kb_set_mode(mode: c_int);
    fn kb_mode() -> c_int;
    fn kb_enabled() -> bool;
    fn kb_key_char(c: u8, now: u32) -> c_int;
    fn kb_key_backspace(now: u32) -> c_int;
    fn kb_key_tab(now: u32) -> c_int;
    fn kb_key_enter(now: u32) -> c_int;
    fn kb_key_enter_modified(now: u32) -> c_int;
    fn kb_key_other(now: u32) -> c_int;
    fn kb_new_line();
    fn kb_work(now: u32);
    fn kb_output(out: *mut KbOut) -> bool;
    fn kb_light(letters: *mut [f32; 26]);
    fn kb_light_top(letter: *mut [u8; 3], chance: *mut [f32; 3]) -> u8;
    fn kb_holding() -> bool;
    fn kb_showing() -> bool;
    fn kb_offering() -> bool;
    fn ms_length() -> u8;
    fn ms_truncate(length: u8);
    fn ms_step(symbol: u8, next: *mut [f32; MS_SYMBOLS]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    GhostText,
    TabOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Swallow,
}

/// `kb_out_t`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    Text(String),
    SelectBack(u8),
    Right,
    Backspace(u8),
}

fn verdict(raw: c_int) -> Verdict {
    // kb_verdict_t: KB_PASS, KB_SWALLOW.
    if raw == 0 {
        Verdict::Pass
    } else {
        Verdict::Swallow
    }
}

/// Held by the one `Engine` there is.
static CORE: Mutex<()> = Mutex::new(());

thread_local! {
    /// Whether this thread has the `Engine`: waiting for `CORE` here would then never end.
    static HELD: Cell<bool> = const { Cell::new(false) };
}

pub struct Engine {
    _core: MutexGuard<'static, ()>,
    _not_send: std::marker::PhantomData<*const ()>,
    /// Erases what the core has forgotten from its memory: the build of the core provides it.
    scrubber: Option<fn()>,
}

impl Engine {
    /// `kb_open` on a packed model, word list and guard. `None` if the core cannot read one.
    ///
    /// Waits while another thread has an `Engine`; `None` if this thread already has it. The C reads the buffers in
    /// place and, past their headers, trusts them: give it whole files as the packers write them.
    pub fn open(
        model: &'static [u8],
        words: &'static [u8],
        guard: &'static [u8],
    ) -> Option<Engine> {
        // The headers the C reads before it can refuse anything.
        if model.len() < 16 || words.len() < 10 || guard.len() < 20 || HELD.get() {
            return None;
        }
        // A panic elsewhere leaves nothing to mistrust: kb_open starts the core over.
        let core = CORE.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: CORE is held, and the buffers live forever.
        if !unsafe { kb_open(model.as_ptr(), words.as_ptr(), guard.as_ptr()) } {
            return None;
        }
        HELD.set(true);
        Some(Engine {
            _core: core,
            _not_send: std::marker::PhantomData,
            scrubber: None,
        })
    }

    /// `scrubber` erases the text the core has forgotten and nothing else, and queues no output. It is run now and
    /// after every call that can forget something, and when the `Engine` is dropped. The C only resets lengths.
    pub fn set_scrubber(&mut self, scrubber: fn()) {
        self.scrubber = Some(scrubber);
        scrubber();
    }

    fn scrub(&mut self) {
        if let Some(scrubber) = self.scrubber {
            scrubber();
        }
    }

    /// A key's verdict, after erasing what the key made the core forget.
    fn after_key(&mut self, raw: c_int) -> Verdict {
        self.scrub();
        verdict(raw)
    }

    // SAFETY, for every call below: an `Engine` exists only after kb_open succeeded, and it holds CORE, so the
    // core is open and nothing else is in it. Calls that change it take `&mut self`.

    pub fn mode(&self) -> Mode {
        // kb_mode_t: KB_OFF, KB_GHOST_TEXT, KB_TAB_ONLY.
        match unsafe { kb_mode() } {
            1 => Mode::GhostText,
            2 => Mode::TabOnly,
            _ => Mode::Off,
        }
    }
    pub fn set_mode(&mut self, mode: Mode) {
        let raw = match mode {
            Mode::Off => 0,
            Mode::GhostText => 1,
            Mode::TabOnly => 2,
        };
        unsafe { kb_set_mode(raw) };
        self.scrub();
    }
    pub fn enabled(&self) -> bool {
        unsafe { kb_enabled() }
    }
    /// `c` is the printable ASCII character the key types (Shift applied).
    pub fn key_char(&mut self, c: u8, now: u32) -> Verdict {
        let raw = unsafe { kb_key_char(c, now) };
        self.after_key(raw)
    }
    pub fn key_backspace(&mut self, now: u32) -> Verdict {
        let raw = unsafe { kb_key_backspace(now) };
        self.after_key(raw)
    }
    pub fn key_tab(&mut self, now: u32) -> Verdict {
        let raw = unsafe { kb_key_tab(now) };
        self.after_key(raw)
    }
    pub fn key_enter(&mut self, now: u32) -> Verdict {
        let raw = unsafe { kb_key_enter(now) };
        self.after_key(raw)
    }
    pub fn key_enter_modified(&mut self, now: u32) -> Verdict {
        let raw = unsafe { kb_key_enter_modified(now) };
        self.after_key(raw)
    }
    pub fn key_other(&mut self, now: u32) -> Verdict {
        let raw = unsafe { kb_key_other(now) };
        self.after_key(raw)
    }
    pub fn new_line(&mut self) {
        unsafe { kb_new_line() };
        self.scrub();
    }
    /// One small piece of work: at most one model step.
    pub fn work(&mut self, now: u32) {
        unsafe { kb_work(now) };
        self.scrub();
    }
    /// The next thing to type to the computer, if any.
    pub fn output(&mut self) -> Option<Out> {
        let mut out = KbOut {
            kind: 0,
            count: 0,
            text: [0; KB_MAX_TEXT + 1],
        };
        if !unsafe { kb_output(&mut out) } {
            return None;
        }
        self.scrub(); // the slot in the core's queue
        // kb_out_kind_t: KB_OUT_TEXT, KB_OUT_SELECT_BACK, KB_OUT_RIGHT, KB_OUT_BACKSPACE.
        let typed = match out.kind {
            0 => Out::Text(
                out.text
                    .iter()
                    .take_while(|&&b| b != 0)
                    .map(|&b| char::from(b))
                    .collect(),
            ),
            1 => Out::SelectBack(out.count),
            2 => Out::Right,
            3 => Out::Backspace(out.count),
            kind => unreachable!("kb_out_t kind {kind}"),
        };
        wipe(&mut out.text);
        Some(typed)
    }
    /// `kb_light`: the chance of each letter a to z coming next.
    pub fn light(&self) -> [f32; 26] {
        let mut letters = [0.0; 26];
        unsafe { kb_light(&mut letters) };
        letters
    }
    /// `kb_light_top`: (letter, chance), likeliest first, at most three. Letter 0 is a.
    pub fn light_top(&self) -> Vec<(u8, f32)> {
        let (mut letter, mut chance) = ([0; 3], [0.0; 3]);
        let n = unsafe { kb_light_top(&mut letter, &mut chance) };
        letter
            .into_iter()
            .zip(chance)
            .take(usize::from(n))
            .collect()
    }
    pub fn holding(&self) -> bool {
        unsafe { kb_holding() }
    }
    pub fn showing(&self) -> bool {
        unsafe { kb_showing() }
    }
    pub fn offering(&self) -> bool {
        unsafe { kb_offering() }
    }
    /// `ms_truncate`, for the stats line. The keyboard shares the model: call `key_other` before using it, and
    /// truncate to 0 again after, as `type_stats` does.
    pub fn model_truncate(&mut self, length: u8) {
        unsafe { ms_truncate(length) }
    }
    /// `ms_step`, for the stats line: feed one symbol, discard the scores. Does nothing when the model is full or
    /// has no such symbol (the C would write past its arrays).
    pub fn model_step(&mut self, symbol: u8) {
        let mut next = [0.0; MS_SYMBOLS];
        if usize::from(symbol) < MS_SYMBOLS && unsafe { ms_length() } < MS_CONTEXT {
            unsafe { ms_step(symbol, &mut next) }
        }
    }
}

/// Zero a copy of typed or suggested text, in a way the compiler may not leave out.
pub(crate) fn wipe<T: Copy + Default>(buffer: &mut [T]) {
    for item in buffer {
        // SAFETY: a live, exclusive reference.
        unsafe { std::ptr::write_volatile(item, T::default()) };
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Off forgets the line and the message; what that queues is never sent.
        if self.scrubber.is_some() {
            self.set_mode(Mode::Off);
            while self.output().is_some() {}
        }
        // try_with: an Engine kept in a thread_local may be dropped after HELD is gone.
        let _ = HELD.try_with(|held| held.set(false));
    }
}
