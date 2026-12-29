//! The guard at Enter as built: the vendored secrets.c and guard.c with the packed classifier, through `Engine`.
//! Every secret here is made up (a test card number, the AWS documentation's example key, zeros).
#![cfg(any(windows, target_os = "macos"))]

use aether_typing::{Engine, Mode, Verdict};

/// Keys are this far apart, as upstream's own tests type.
const KEY_MS: u32 = 120;
/// `keyboard.h` `KB_HOLD_MS`.
const HOLD_MS: u32 = 3000;
const SECRET: &str = "my password is hunter22";
/// Holds no secret: only the classifier can hold it.
const ABUSIVE: &str = "you are so stupid";

struct Keys {
    engine: Engine,
    now: u32,
}

impl Keys {
    fn new() -> Self {
        let engine = aether_typing_c::open().expect("the embedded model, words and guard open");
        Keys {
            engine,
            now: 10_000,
        }
    }

    /// Type `text`, working between keys and taking what the keyboard types, as the glue does.
    fn type_text(&mut self, text: &str) {
        for c in text.bytes() {
            self.now += KEY_MS;
            assert_eq!(self.engine.key_char(c, self.now), Verdict::Pass);
            for _ in 0..2000 {
                self.engine.work(self.now);
                while self.engine.output().is_some() {}
            }
        }
    }

    /// Enter `after` milliseconds from the last key.
    fn enter(&mut self, after: u32) -> Verdict {
        self.now += after;
        self.engine.key_enter(self.now)
    }

    fn modified_enter(&mut self, after: u32) -> Verdict {
        self.now += after;
        self.engine.key_enter_modified(self.now)
    }
}

/// The line's first Enter is swallowed, and a second soon after sends it.
fn assert_held_once(line: &str) {
    let mut keys = Keys::new();
    keys.type_text(line);
    assert_eq!(keys.enter(KEY_MS), Verdict::Swallow, "{line:?} is held");
    assert!(keys.engine.holding());
    assert_eq!(keys.enter(KEY_MS), Verdict::Pass, "{line:?} is sent");
    assert!(!keys.engine.holding());
}

#[test]
fn each_kind_of_secret_holds_enter_once() {
    for line in [
        SECRET,
        "pin: 0000",
        "card 4242 4242 4242 4242",
        "ssn 000-12-3456",
        "sk-test0000000000000000",
        "AKIAIOSFODNN7EXAMPLE",
    ] {
        assert_held_once(line);
    }
}

#[test]
fn ordinary_lines_are_sent() {
    for line in [
        "see you at lunch tomorrow",
        "my password is wrong",
        "card 4242 4242 4242 4241",
    ] {
        let mut keys = Keys::new();
        keys.type_text(line);
        assert_eq!(keys.enter(KEY_MS), Verdict::Pass, "{line:?}");
        assert!(!keys.engine.holding());
    }
}

#[test]
fn a_sent_message_is_forgotten() {
    let mut keys = Keys::new();
    keys.type_text(SECRET);
    assert_eq!(keys.enter(KEY_MS), Verdict::Swallow);
    assert_eq!(keys.enter(KEY_MS), Verdict::Pass);
    keys.type_text("see you");
    assert_eq!(keys.enter(KEY_MS), Verdict::Pass);
}

#[test]
fn a_second_enter_sends_within_3000_ms_and_after_that_it_holds_again() {
    let mut keys = Keys::new();
    keys.type_text(SECRET);
    assert_eq!(keys.enter(KEY_MS), Verdict::Swallow);
    assert_eq!(keys.enter(HOLD_MS - 1), Verdict::Pass);

    keys.type_text(SECRET);
    assert_eq!(keys.enter(KEY_MS), Verdict::Swallow);
    assert_eq!(keys.enter(HOLD_MS), Verdict::Swallow);
    assert!(keys.engine.holding());
    // The new hold has its own 3000 ms.
    assert_eq!(keys.enter(HOLD_MS - 1), Verdict::Pass);
}

#[test]
fn a_key_between_the_two_enters_holds_again() {
    let mut keys = Keys::new();
    keys.type_text(SECRET);
    assert_eq!(keys.enter(KEY_MS), Verdict::Swallow);
    keys.type_text(" ");
    assert!(!keys.engine.holding());
    assert_eq!(keys.enter(KEY_MS), Verdict::Swallow);
}

#[test]
fn a_modified_enter_is_held_and_keeps_the_message() {
    let mut keys = Keys::new();
    keys.type_text(SECRET);
    assert_eq!(keys.modified_enter(KEY_MS), Verdict::Swallow);
    assert!(keys.engine.holding());
    assert_eq!(keys.modified_enter(KEY_MS), Verdict::Pass);
    // Whether that sent the message is unknown, so it may still be on screen.
    assert_eq!(keys.enter(KEY_MS), Verdict::Swallow);
    // Either Enter sends what the other held.
    assert_eq!(keys.modified_enter(KEY_MS), Verdict::Pass);
    assert_eq!(keys.modified_enter(KEY_MS), Verdict::Swallow);
    assert_eq!(keys.enter(KEY_MS), Verdict::Pass);
}

#[test]
fn a_cursor_key_does_not_hide_a_secret() {
    let mut keys = Keys::new();
    keys.type_text(SECRET);
    keys.now += KEY_MS;
    assert_eq!(keys.engine.key_other(keys.now), Verdict::Pass);
    assert_eq!(keys.enter(KEY_MS), Verdict::Swallow);
}

#[test]
fn an_abusive_line_holds_enter_once() {
    assert_held_once(ABUSIVE);
}

#[test]
fn an_abusive_line_is_guarded_at_a_modified_enter_too() {
    let mut keys = Keys::new();
    keys.type_text(ABUSIVE);
    assert_eq!(keys.modified_enter(KEY_MS), Verdict::Swallow);
}

#[test]
fn tab_only_guards_and_off_does_not() {
    for (mode, verdict) in [
        (Mode::TabOnly, Verdict::Swallow),
        (Mode::Off, Verdict::Pass),
    ] {
        let mut keys = Keys::new();
        keys.engine.set_mode(mode);
        keys.type_text(SECRET);
        assert_eq!(keys.enter(KEY_MS), verdict, "{mode:?}");
    }
}
