//! What the tap does with one event, and how the typist's keys get out. No system call here: `mac_host` posts.
//!
//! On Windows `SendInput` puts a whole batch in at once, from anywhere. On a Mac only the tap itself can do that: what
//! it posts from inside its callback (`CGEventTapPostEvent`) goes in ahead of the event being handled, and the next
//! event waits until the callback returns. So every batch is sent from inside the callback. When the typist makes one
//! between keys, the thread posts one event that means nothing, the bell, and the batch goes out as the tap sees it
//! come by (the bell itself is kept). If a key of the user's comes first, the batch goes out ahead of that key.
//!
//! No key of the user's is ever held back or sent again: it passes as the event it was, after whatever had to go
//! before it, or it is swallowed. A bell that gets lost costs a suggestion, never a key.
//!
//! macOS waits only so long for the tap: then it switches the tap off and delivers the waiting key itself. What the
//! callback still did for that key would come on top of it, so nothing is posted for a key that may be gone ([`Wait`]).

use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    time::Duration,
};

use crate::{
    host::{after, flush, hook_key, Core},
    mac_keys::{code_of, flags_changed, flags_of, key_of, mods_of, event, CAPS, PLAIN},
    Batch, Computer, KeyEvent, Mods, Origin, TOGGLE_KEY,
};

/// How long the thread waits for its bell. After that the tap is not getting events (a password prompt has the
/// keyboard, or another tap took it).
pub const BELL_MS: u32 = 250;

/// What to do about the bell now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BellStep {
    Nothing,
    Ring,
    /// It never came by: what was queued is stale, forget it and the line.
    Lost,
}

/// Whether a bell is on its way.
#[derive(Debug, Default)]
pub struct Bell {
    rung: Cell<Option<u32>>,
}

impl Bell {
    /// `pending`: something is queued.
    pub fn step(&self, pending: bool, now: u32) -> BellStep {
        if !pending {
            self.rung.set(None);
            return BellStep::Nothing;
        }
        match self.rung.get() {
            None => {
                self.rung.set(Some(now));
                BellStep::Ring
            }
            Some(at) if now.wrapping_sub(at) >= BELL_MS => {
                self.rung.set(None);
                BellStep::Lost
            }
            Some(_) => BellStep::Nothing,
        }
    }
}

/// The flags of the user's last event: which modifiers are held, and whether Caps Lock is on. While an event is being
/// handled they are from before it if it changes them, as QMK's `get_mods()`. Every key event carries them, so one
/// that went unseen puts them wrong only until the next key.
///
/// Also the keys whose press was kept from the computer. The typist has a list of its own, but forgets it whenever the
/// field changes; this one holds until the key comes up. A release goes where its press went: one passed for a kept
/// press means nothing to a program, but one kept for a passed press leaves the key stuck down.
#[derive(Debug)]
pub struct Held {
    flags: Cell<u64>,
    kept: RefCell<BTreeSet<u16>>,
}

impl Default for Held {
    fn default() -> Self {
        Self { flags: Cell::new(PLAIN), kept: RefCell::default() }
    }
}

impl Held {
    pub fn flags(&self) -> u64 {
        self.flags.get()
    }
    pub fn mods(&self) -> Mods {
        mods_of(self.flags.get())
    }
    pub fn caps_lock(&self) -> bool {
        self.flags.get() & CAPS != 0
    }

    /// The hotkey took the toggle key's press: the computer did not get it, so it gets no repeat and no release.
    pub fn hotkey_took_the_press(&self) {
        self.kept.borrow_mut().extend(code_of(TOGGLE_KEY));
    }

    /// Keys go by unseen, or did: a kept key may have come up and gone down again since. Its release passes.
    pub fn forget_kept(&self) {
        self.kept.borrow_mut().clear();
    }

    fn is_kept(&self, code: u16) -> bool {
        self.kept.borrow().contains(&code)
    }

    /// Whether the user's event passes, now that its press alone would (`pass`): repeats and releases follow the press.
    fn follow(&self, got: &Tapped, pass: bool) -> bool {
        let mut kept = self.kept.borrow_mut();
        match got.kind {
            Kind::Flags => pass,
            Kind::Up => !kept.remove(&got.code),
            Kind::Down if got.repeat => !kept.contains(&got.code),
            Kind::Down => {
                if pass {
                    kept.remove(&got.code);
                } else {
                    kept.insert(got.code);
                }
                pass
            }
        }
    }
}

/// Whether macOS still waits for the tap's word on the event being handled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Waiting,
    /// Old enough that macOS may have given up on it by the time anything is posted.
    Late,
    /// The tap is off: macOS has delivered the event itself, and maybe others after it.
    Gone,
}

/// An event this old is late. macOS gives a tap about a second (not documented); a key normally gets here within a few
/// milliseconds.
pub const LATE: Duration = Duration::from_millis(500);

/// `age`: how long ago the event was made; `None` if it does not say.
pub fn wait(tap_enabled: bool, age: Option<Duration>) -> Wait {
    match age {
        _ if !tap_enabled => Wait::Gone,
        Some(age) if age >= LATE => Wait::Late,
        _ => Wait::Waiting,
    }
}

/// How old an event is by its `CGEventTimestamp`, given the same moment in nanoseconds since startup
/// (`CLOCK_UPTIME_RAW`) and in ticks (`mach_absolute_time`). `None` for an event without a time.
///
/// `CGEventTypes.h` says nanoseconds, and AppKit reads it so. On Apple Silicon a tick is about 42 of them, and an event
/// that came with ticks would look as old as the computer's last start: every key would be late. So a time no later than
/// the ticks now is taken for ticks. In nanoseconds it would be older than nearly the whole time since startup.
pub fn age(stamp: u64, now_ns: u64, now_ticks: u64) -> Option<Duration> {
    if stamp == 0 {
        return None;
    }
    let ns = if stamp <= now_ticks {
        (u128::from(now_ticks - stamp) * u128::from(now_ns) / u128::from(now_ticks)) as u64
    } else {
        now_ns.saturating_sub(stamp)
    };
    Some(Duration::from_nanos(ns))
}

const TAB: u16 = 0x30;
const RETURN: u16 = 0x24;
const NUMPAD_ENTER: u16 = 0x4C;
const ESCAPE: u16 = 0x35;
/// A, X, C, V: with Command alone they edit. (By position. Z is left out: on a French keyboard Command + W is there.)
const EDITS: [u16; 4] = [0x00, 0x07, 0x08, 0x09];
/// Left, Right, Backspace and forward Delete: with Command, and Shift or not, they stay in the field.
const EDITS_ANY_SHIFT: [u16; 4] = [0x7B, 0x7C, 0x33, 0x75];

/// Whether a key that reaches the computer can take the focus to another field: Tab, Return, Enter and Escape, and
/// every Command or Control shortcut but the ones above.
pub fn can_move_focus(got: &Tapped) -> bool {
    if got.kind != Kind::Down {
        return false;
    }
    if matches!(got.code, TAB | RETURN | NUMPAD_ENTER | ESCAPE) {
        return true;
    }
    let mods = mods_of(got.flags);
    let command = mods.left_gui || mods.right_gui;
    let control = mods.left_ctrl || mods.right_ctrl;
    let option = mods.left_alt || mods.right_alt;
    let edits =
        EDITS_ANY_SHIFT.contains(&got.code) || (EDITS.contains(&got.code) && !mods.shift());
    (command || control) && !(edits && !control && !option)
}

/// What handling an event does outside: `mac_hook` and `mac_focus`, or a test.
pub struct Out<'a> {
    /// Asked before anything is decided, and again before each batch: making one can take a while.
    pub wait: &'a dyn Fn() -> Wait,
    pub post: &'a dyn Fn(Stroke),
    /// A key goes to the computer that can move the focus.
    pub moves: &'a dyn Fn(),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Down,
    Up,
    /// `flagsChanged`.
    Flags,
}

/// One keyboard event as the tap got it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tapped {
    pub kind: Kind,
    /// The virtual key code.
    pub code: u16,
    /// `CGEventFlags`.
    pub flags: u64,
    /// The computer made it because the key is held.
    pub repeat: bool,
    pub origin: Origin,
}

/// One key event to post.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub code: u16,
    pub down: bool,
    pub flags: u64,
}

/// Post what the typist made, in order. Its modifiers are not posted: they only set the flags of the keys after them,
/// so the real modifier keys are never touched and none can be left down. It starts from none held: a batch says itself
/// which it needs, and the ones the user holds must not turn its letters into shortcuts.
///
/// True if the user's own event is in the batch: it is then let through itself instead.
fn post_all(batch: &[KeyEvent], post: &dyn Fn(Stroke)) -> bool {
    let mut mods = Mods::default();
    let mut users = false;
    for &made in batch {
        if made.vk != 0 {
            users = true;
        } else if is_modifier(made) {
            mods = after(mods, made);
        } else if let Some(code) = code_of(made.id) {
            post(Stroke { code, down: made.down, flags: flags_of(mods, made.id) });
        }
    }
    users
}

fn is_modifier(made: KeyEvent) -> bool {
    crate::output::MODIFIERS.iter().any(|(id, _)| *id == made.id)
}

/// The tap got a keyboard event: decide, and post what has to go before it. True lets it through, unchanged.
pub fn tapped(core: &RefCell<Core>, held: &Held, got: &Tapped, now: u32, pc: &dyn Computer, out: &Out) -> bool {
    if got.origin == Origin::Ours {
        return true;
    }
    let physical = got.origin == Origin::Physical;
    let ask = || match (out.wait)() {
        // Other software dates its events as it likes.
        Wait::Late if !physical => Wait::Waiting,
        wait => wait,
    };
    if physical && got.kind != Kind::Flags {
        held.flags.set(got.flags);
    }
    let wait = Cell::new(ask());
    let mut pass = wait.get() != Wait::Waiting
        || decide(core, held, got, now, pc, &|batch| {
            if wait.get() == Wait::Waiting {
                wait.set(ask());
            }
            wait.get() == Wait::Waiting && post_all(batch, out.post)
        });
    if physical && got.kind == Kind::Flags {
        held.flags.set(got.flags);
    }
    if wait.get() != Wait::Waiting {
        // Whatever was made for it is not sent, and it passes: it may be on the computer already.
        core.borrow_mut().lost_track(now, pc);
        if wait.get() == Wait::Gone {
            held.forget_kept();
        }
        pass = true;
    }
    if physical {
        pass = held.follow(got, pass);
    }
    if pass && can_move_focus(got) {
        (out.moves)();
    }
    pass
}

/// What the core wants done with an event that is in time. `send` says whether the user's own event was in the batch.
fn decide(
    core: &RefCell<Core>,
    held: &Held,
    got: &Tapped,
    now: u32,
    pc: &dyn Computer,
    send: &dyn Fn(&[KeyEvent]) -> bool,
) -> bool {
    if got.origin == Origin::Physical && got.repeat {
        let heard = core.borrow_mut().repeating(key_of(got.code), now);
        if held.is_kept(got.code) {
            return false; // held: not a press, even if the press went to the hotkey
        }
        if !heard {
            // The computer has the press and the typist does not know of it. This is no press either (F14 would type
            // its report), but it may put text on screen.
            core.borrow_mut().lost_track(now, pc);
            return true;
        }
    }
    let events: Batch = match got.kind {
        Kind::Down | Kind::Up => vec![event(got.code, got.kind == Kind::Down)],
        Kind::Flags => flags_changed(got.code, got.flags),
    };
    // The event goes where the first key it stands for goes (the second is Caps Lock coming up).
    let mut pass = None;
    for made in events {
        let users = Cell::new(false);
        let swallow = hook_key(core, made, got.origin, now, pc, &|batch| {
            users.set(users.get() | send(batch));
        });
        pass.get_or_insert(!swallow || users.get());
    }
    pass.unwrap_or(true)
}

/// The tap got the bell (which it keeps): send what is queued.
pub fn bell_came(core: &RefCell<Core>, now: u32, pc: &dyn Computer, out: &Out) {
    let wait = Cell::new((out.wait)());
    if wait.get() == Wait::Waiting {
        flush(core, now, pc, &|batch| {
            if wait.get() == Wait::Waiting {
                wait.set((out.wait)());
            }
            if wait.get() == Wait::Waiting {
                post_all(batch, out.post);
            }
        });
    }
    // Keys may have overtaken it: what it was rung for is stale.
    if wait.get() != Wait::Waiting {
        core.borrow_mut().lost_track(now, pc);
    }
}
