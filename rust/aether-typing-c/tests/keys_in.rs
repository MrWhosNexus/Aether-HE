//! `ms_qmk_key` through `Typist::key`, with the real model, made-up key events and a made-up computer. No hook is
//! installed and no key is injected.
//!
//! What the other jobs send (`drain`, `toggle`, the stats line) is theirs to test: here only what the core knows,
//! what is kept from the computer, and that a key sent again is the last event.
#![cfg(any(windows, target_os = "macos"))]

use aether_typing::{
    Computer, KeyEvent, KeyId, Mode, Mods, Origin, Reaction, Typist, STATS_KEY,
    TOGGLE_KEY,
};

const BACKSPACE: KeyId = KeyId::new(0x0E, false);
const TAB: KeyId = KeyId::new(0x0F, false);
const ENTER: KeyId = KeyId::new(0x1C, false);
const NUMPAD_ENTER: KeyId = KeyId::new(0x1C, true);
const LEFT_SHIFT: KeyId = KeyId::new(0x2A, false);
const RIGHT_SHIFT: KeyId = KeyId::new(0x36, true);
const LEFT_CTRL: KeyId = KeyId::new(0x1D, false);
const LEFT_ALT: KeyId = KeyId::new(0x38, false);
const LEFT_GUI: KeyId = KeyId::new(0x5B, true);
const CAPS_LOCK: KeyId = KeyId::new(0x3A, false);
const LEFT_ARROW: KeyId = KeyId::new(0x4B, true);
const ESCAPE: KeyId = KeyId::new(0x01, false);
const NUMPAD_7: KeyId = KeyId::new(0x47, false);
const KEY_A: KeyId = KeyId::new(0x1E, false);
const KEY_B: KeyId = KeyId::new(0x30, false);

/// Longer than the glue's `HELD_MS` (300).
const HELD: u32 = 400;
/// Longer than `KB_PAUSE_MS` (350).
const PAUSE: u32 = 400;

const PASS: Reaction = Reaction {
    swallow: false,
    send: Vec::new(),
};
const KEPT: Reaction = Reaction {
    swallow: true,
    send: Vec::new(),
};

#[derive(Default)]
struct Pc {
    mods: Mods,
    caps_lock: bool,
}

impl Computer for Pc {
    fn mods(&self) -> Mods {
        self.mods
    }
    fn caps_lock(&self) -> bool {
        self.caps_lock
    }
}

fn event(id: KeyId, down: bool) -> KeyEvent {
    // Any virtual key: the typist reads positions, and must hand back the event it was given.
    KeyEvent { id, vk: 0x87, down }
}

/// The position that types `c`, and whether Shift is held for it.
fn key_of(c: u8) -> (KeyId, bool) {
    for shift in [false, true] {
        for scan in 0..0x40 {
            let id = KeyId::new(scan, false);
            if Typist::typed_char(id, shift) == Some(c) {
                return (id, shift);
            }
        }
    }
    panic!("no key types {c:?}");
}

struct Rig {
    typist: Typist,
    pc: Pc,
    now: u32,
}

impl Rig {
    fn new() -> Self {
        let engine = aether_typing_c::open().expect("the embedded model, words and guard open");
        Self::with(Typist::new(Some(engine)))
    }

    fn with(typist: Typist) -> Self {
        Rig {
            typist,
            pc: Pc::default(),
            now: 10_000,
        }
    }

    fn send(&mut self, id: KeyId, down: bool) -> Reaction {
        self.typist
            .key(event(id, down), Origin::Physical, self.now, &self.pc)
    }

    fn down(&mut self, id: KeyId) -> Reaction {
        self.now += 60;
        self.send(id, true)
    }

    fn up(&mut self, id: KeyId) -> Reaction {
        self.now += 60;
        self.send(id, false)
    }

    /// Press and release; what happened at the press.
    fn tap(&mut self, id: KeyId) -> Reaction {
        let reaction = self.down(id);
        self.up(id);
        reaction
    }

    /// Let the core work, and take what it typed as if it had reached the screen.
    fn settle(&mut self) {
        let engine = self.typist.engine_mut().expect("an engine");
        for _ in 0..2000 {
            engine.work(self.now);
            while engine.output().is_some() {}
        }
    }

    /// Type `text`, each key passing untouched.
    fn text(&mut self, text: &str) {
        for c in text.bytes() {
            let (id, shift) = key_of(c);
            self.pc.mods.left_shift = shift;
            assert_eq!(self.tap(id), PASS, "typing {:?}", char::from(c));
            self.pc.mods.left_shift = false;
            self.settle();
        }
    }

    fn pause(&mut self) {
        self.now += PAUSE;
        self.settle();
    }

    /// Type until a suggestion is on the screen.
    fn suggestion(&mut self) {
        self.text("i will see you tom");
        self.pause();
        assert!(self.engine().showing());
    }

    fn engine(&self) -> &aether_typing::Engine {
        self.typist.engine().expect("an engine")
    }

    /// The letter lights: zero once the line is forgotten.
    fn light(&mut self) -> [f32; 26] {
        self.settle();
        self.engine().light()
    }

    fn knows_the_line(&mut self) -> bool {
        self.light() != [0.0; 26]
    }
}

/// The lights of a fresh core fed `text` directly: what the core knows if the keys reached it as that.
fn light_after(text: &str) -> [f32; 26] {
    let mut engine = aether_typing_c::open().expect("the embedded model, words and guard open");
    let mut now = 10_000;
    for c in text.bytes() {
        now += 120;
        engine.key_char(c, now);
        for _ in 0..2000 {
            engine.work(now);
        }
    }
    engine.light()
}

#[test]
fn typed_char_is_the_us_layout_by_position() {
    let rows: [(u16, &str, &str); 5] = [
        (0x02, "1234567890-=", "!@#$%^&*()_+"),
        (0x10, "qwertyuiop[]", "QWERTYUIOP{}"),
        (0x1E, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (0x2B, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
        (0x39, " ", " "),
    ];
    let mut typing = Vec::new();
    for (first, plain, shifted) in rows {
        for (at, (p, s)) in plain.bytes().zip(shifted.bytes()).enumerate() {
            let id = KeyId::new(first + at as u16, false);
            assert_eq!(Typist::typed_char(id, false), Some(p), "{id:?}");
            assert_eq!(Typist::typed_char(id, true), Some(s), "{id:?} with Shift");
            typing.push(id);
        }
    }
    // Nothing else types: not one other key, numpad / and numpad Enter included.
    for extended in [false, true] {
        for scan in 0..0x300 {
            let id = KeyId::new(scan, extended);
            if !typing.contains(&id) {
                assert_eq!(Typist::typed_char(id, false), None, "{id:?}");
                assert_eq!(Typist::typed_char(id, true), None, "{id:?}");
            }
        }
    }
}

#[test]
fn typing_passes_and_the_core_reads_the_characters() {
    let expected = light_after("Hi, how are y");
    assert_ne!(expected, [0.0; 26]);
    let mut rig = Rig::new();
    rig.text("Hi, how are y");
    assert_eq!(rig.light(), expected);
}

#[test]
fn injected_keys_are_unseen() {
    let mut rig = Rig::new();
    rig.suggestion();
    let light = rig.light();
    for origin in [Origin::Injected, Origin::Ours] {
        for id in [KEY_A, TAB, ENTER, LEFT_ARROW, TOGGLE_KEY, STATS_KEY] {
            for down in [true, false] {
                let reaction = rig
                    .typist
                    .key(event(id, down), origin, rig.now + HELD, &rig.pc);
                assert_eq!(reaction, PASS, "{origin:?} {id:?}");
            }
        }
    }
    assert!(rig.engine().showing());
    assert_eq!(rig.engine().mode(), Mode::GhostText);
    assert_eq!(rig.light(), light);
}

#[test]
fn tab_accepts_and_its_repeats_and_release_are_kept() {
    let mut rig = Rig::new();
    rig.suggestion();
    let accept = rig.down(TAB);
    assert!(accept.swallow && !accept.send.is_empty());
    // Events the typist makes have no virtual key, so this is the pressed Tab itself: it is not sent on.
    assert!(!accept.send.contains(&event(TAB, true)));
    assert!(!rig.engine().showing());
    assert_eq!(rig.down(TAB), KEPT);
    assert_eq!(rig.down(TAB), KEPT);
    assert_eq!(rig.up(TAB), KEPT);
    // The next Tab has nothing to accept and is the computer's, release and all.
    assert_eq!(rig.down(TAB), PASS);
    assert_eq!(rig.down(TAB), PASS);
    assert_eq!(rig.up(TAB), PASS);
}

#[test]
fn shift_tab_is_never_an_accept_and_goes_after_what_removes_the_suggestion() {
    let mut rig = Rig::new();
    rig.suggestion();
    rig.pc.mods.right_shift = true;
    let reaction = rig.down(TAB);
    assert!(reaction.swallow);
    assert!(reaction.send.len() > 1);
    assert_eq!(reaction.send.last(), Some(&event(TAB, true)));
    assert!(!rig.engine().showing());
    // The computer got the Tab (we sent it), so its repeats and release are the computer's too.
    assert_eq!(rig.down(TAB), PASS);
    assert_eq!(rig.up(TAB), PASS);
    assert!(!rig.knows_the_line());
}

#[test]
fn enter_goes_after_what_removes_the_suggestion() {
    let mut rig = Rig::new();
    rig.suggestion();
    let reaction = rig.down(ENTER);
    assert!(reaction.swallow && reaction.send.len() > 1);
    assert_eq!(reaction.send.last(), Some(&event(ENTER, true)));
    assert!(!rig.engine().showing() && !rig.engine().holding());
    assert_eq!(rig.up(ENTER), PASS);
}

#[test]
fn enter_is_held_once() {
    let mut rig = Rig::new();
    rig.text("my password is hunter22");
    assert_eq!(rig.down(ENTER), KEPT);
    assert!(rig.engine().holding());
    assert_eq!(rig.down(ENTER), KEPT);
    assert!(rig.engine().holding(), "a repeat is not a second Enter");
    assert_eq!(rig.up(ENTER), KEPT);
    assert_eq!(rig.down(ENTER), PASS);
    assert!(!rig.engine().holding());
    assert_eq!(rig.up(ENTER), PASS);
}

#[test]
fn modified_enter_is_guarded_and_caps_lock_does_not_stop_the_guard() {
    for (mods, caps_lock) in [
        (
            Mods {
                left_ctrl: true,
                ..Mods::default()
            },
            false,
        ),
        (
            Mods {
                right_alt: true,
                ..Mods::default()
            },
            false,
        ),
        (Mods::default(), true),
        (
            Mods {
                left_shift: true,
                ..Mods::default()
            },
            false,
        ),
    ] {
        let mut rig = Rig::new();
        rig.text("my password is hunter22");
        (rig.pc.mods, rig.pc.caps_lock) = (mods, caps_lock);
        assert_eq!(rig.tap(ENTER), KEPT, "{mods:?} {caps_lock}");
        assert!(rig.engine().holding());
        assert_eq!(rig.tap(ENTER), PASS, "{mods:?} {caps_lock}");
        assert!(!rig.engine().holding());
    }
}

#[test]
fn numpad_enter_is_any_other_key() {
    let mut rig = Rig::new();
    rig.text("my password is hunter22");
    assert_eq!(rig.tap(NUMPAD_ENTER), PASS);
    assert!(!rig.engine().holding());
    assert!(!rig.knows_the_line());
}

#[test]
fn shift_is_part_of_typing() {
    for shift in [LEFT_SHIFT, RIGHT_SHIFT, KeyId::new(0x36, false)] {
        let mut rig = Rig::new();
        rig.suggestion();
        assert_eq!(rig.tap(shift), PASS);
        assert!(rig.engine().showing(), "{shift:?}");
        assert!(rig.knows_the_line(), "{shift:?}");
    }
}

#[test]
fn other_keys_lose_the_line() {
    for id in [
        LEFT_CTRL, LEFT_ALT, LEFT_GUI, CAPS_LOCK, LEFT_ARROW, ESCAPE, NUMPAD_7,
    ] {
        let mut rig = Rig::new();
        rig.text("how are y");
        assert!(rig.knows_the_line());
        assert_eq!(rig.tap(id), PASS, "{id:?}");
        assert!(!rig.knows_the_line(), "{id:?}");
    }
}

#[test]
fn shortcuts_and_caps_lock_lose_the_line() {
    let held = [
        Mods {
            left_ctrl: true,
            ..Mods::default()
        },
        Mods {
            right_ctrl: true,
            ..Mods::default()
        },
        Mods {
            left_alt: true,
            ..Mods::default()
        },
        Mods {
            right_alt: true,
            ..Mods::default()
        },
        Mods {
            left_gui: true,
            ..Mods::default()
        },
        Mods {
            right_gui: true,
            ..Mods::default()
        },
    ];
    let with_mods = held.map(|mods| (mods, false));
    for (mods, caps_lock) in with_mods.into_iter().chain([(Mods::default(), true)]) {
        for id in [KEY_A, BACKSPACE, TAB] {
            let mut rig = Rig::new();
            rig.text("how are y");
            (rig.pc.mods, rig.pc.caps_lock) = (mods, caps_lock);
            assert_eq!(rig.tap(id), PASS);
            assert!(!rig.knows_the_line(), "{mods:?} {caps_lock} {id:?}");
        }
    }
}

#[test]
fn backspace_takes_a_character_back() {
    let expected = light_after("how are ");
    let mut rig = Rig::new();
    rig.text("how are y");
    assert_eq!(rig.tap(BACKSPACE), PASS);
    let light = rig.light();
    assert_ne!(light, [0.0; 26]);
    assert_eq!(light, expected);
}

/// Tab-only: Tab types the suggestion, and Backspace right after takes it all back.
fn accepted_in_tab_only() -> Rig {
    let mut rig = Rig::new();
    rig.typist.engine_mut().unwrap().set_mode(Mode::TabOnly);
    rig.text("how are y");
    rig.pause();
    assert!(rig.engine().offering() && !rig.engine().showing());
    assert!(rig.tap(TAB).swallow);
    rig.settle();
    rig
}

#[test]
fn an_undoing_backspace_is_kept_with_its_repeats_and_release() {
    let mut rig = accepted_in_tab_only();
    let undo = rig.down(BACKSPACE);
    assert!(undo.swallow && !undo.send.is_empty());
    // Backspaces are typed, but the pressed one is not sent on.
    assert!(!undo.send.contains(&event(BACKSPACE, true)));
    // Soon repeats the computer never gets put nothing on its screen: the line is still known.
    assert_eq!(rig.down(BACKSPACE), KEPT);
    assert_eq!(rig.up(BACKSPACE), KEPT);
    assert!(rig.knows_the_line());
}

#[test]
fn a_repeat_is_not_a_press() {
    let expected = light_after("how are y");
    let mut rig = Rig::new();
    rig.text("how are ");
    let (y, _) = key_of(b'y');
    assert_eq!(rig.down(y), PASS);
    assert_eq!(rig.down(y), PASS);
    assert_eq!(rig.down(y), PASS);
    assert_eq!(rig.light(), expected);
}

#[test]
fn a_release_the_hook_never_saw_does_not_swallow_the_next_press() {
    // The lock screen or an elevated window takes a release. Tab was accepting, so its press was kept.
    let mut rig = Rig::new();
    assert!(rig.down(TOGGLE_KEY).swallow);
    rig.up(TOGGLE_KEY);
    assert_eq!(rig.engine().mode(), Mode::TabOnly);
    rig.down(TOGGLE_KEY);
    assert_eq!(rig.engine().mode(), Mode::Off);
    // No release. Much later the same key is a press again.
    rig.now += 5_000;
    rig.down(TOGGLE_KEY);
    assert_eq!(rig.engine().mode(), Mode::GhostText);

    // Another key in between: the computer only repeats the last key pressed, so this is a press too.
    drop(rig);
    let mut rig = Rig::new();
    rig.down(TOGGLE_KEY);
    rig.tap(KEY_A);
    rig.down(TOGGLE_KEY);
    assert_eq!(rig.engine().mode(), Mode::Off);
}

#[test]
fn a_long_repeat_stays_a_repeat() {
    let mut rig = Rig::new();
    rig.down(TOGGLE_KEY);
    for _ in 0..100 {
        rig.down(TOGGLE_KEY);
    }
    assert_eq!(rig.engine().mode(), Mode::TabOnly);
}

#[test]
fn a_key_held_long_loses_the_line_at_its_release() {
    for (id, held, kept) in [
        (KEY_A, 100, true),
        (KEY_A, HELD, false),
        (BACKSPACE, HELD, false),
        (LEFT_SHIFT, HELD, true),
        (RIGHT_SHIFT, HELD, true),
    ] {
        let mut rig = Rig::new();
        rig.text("how are y");
        rig.down(id);
        rig.now += held;
        assert_eq!(rig.send(id, false), PASS);
        assert_eq!(rig.knows_the_line(), kept, "{id:?} held {held}");
    }
}

#[test]
fn a_key_held_long_is_found_out_at_the_next_press() {
    let mut rig = Rig::new();
    rig.text("how are y");
    rig.down(KEY_A);
    rig.now += HELD;
    // Shift returns before anything is read: the line was forgotten before that.
    assert_eq!(rig.down(LEFT_SHIFT), PASS);
    assert!(!rig.knows_the_line());
}

#[test]
fn the_held_check_comes_before_the_keyboards_own_keys() {
    for (held, kept) in [(100, true), (HELD, false)] {
        let mut rig = Rig::new();
        rig.text("how are y");
        rig.down(KEY_A);
        rig.settle();
        rig.now += held;
        assert!(rig.send(TOGGLE_KEY, true).swallow);
        assert_eq!(rig.engine().mode(), Mode::TabOnly);
        assert_eq!(rig.knows_the_line(), kept);
    }
}

#[test]
fn a_repeat_sooner_than_300_ms_still_counts() {
    let mut rig = Rig::new();
    rig.text("how are y");
    rig.down(KEY_A);
    assert_eq!(rig.down(KEY_A), PASS);
    assert!(rig.knows_the_line(), "not before the key comes up");
    rig.up(KEY_A);
    assert!(!rig.knows_the_line());

    // Found out at the next press too.
    drop(rig);
    let mut rig = Rig::new();
    rig.text("how are y");
    rig.down(KEY_A);
    rig.down(KEY_A);
    rig.down(LEFT_SHIFT);
    assert!(!rig.knows_the_line());

    // Only the last key pressed is being repeated, and the next press starts over.
    drop(rig);
    let mut rig = Rig::new();
    rig.text("how are y");
    rig.down(KEY_A);
    rig.down(KEY_B);
    rig.down(KEY_A);
    rig.up(KEY_B);
    rig.up(KEY_A);
    assert!(rig.knows_the_line());
}

#[test]
fn the_keyboards_own_keys_are_kept() {
    for mut rig in [Rig::new(), Rig::with(Typist::new(None))] {
        for id in [TOGGLE_KEY, STATS_KEY] {
            assert!(rig.down(id).swallow, "{id:?}");
            assert_eq!(rig.down(id), KEPT, "{id:?}");
            assert_eq!(rig.up(id), KEPT, "{id:?}");
            // A release whose press the hook never saw.
            assert_eq!(rig.up(id), KEPT, "{id:?}");
        }
    }
}

#[test]
fn without_a_core_every_other_key_passes() {
    let mut rig = Rig::with(Typist::new(None));
    for id in [KEY_A, TAB, ENTER, BACKSPACE, LEFT_SHIFT, LEFT_CTRL] {
        assert_eq!(rig.down(id), PASS, "{id:?}");
        rig.now += HELD;
        assert_eq!(rig.up(id), PASS, "{id:?}");
    }
    rig.typist.reset_keys(rig.now);
}

#[test]
fn off_every_key_passes() {
    let mut rig = Rig::new();
    rig.typist.engine_mut().unwrap().set_mode(Mode::Off);
    for id in [KEY_A, TAB, ENTER, BACKSPACE, LEFT_CTRL] {
        assert_eq!(rig.tap(id), PASS, "{id:?}");
    }
}

#[test]
fn resetting_forgets_the_keys_and_the_line_and_types_nothing() {
    let mut rig = Rig::new();
    rig.suggestion();
    rig.typist.reset_keys(rig.now);
    assert_eq!(rig.typist.engine_mut().unwrap().output(), None);
    assert!(!rig.engine().showing() && !rig.engine().offering());
    assert!(!rig.knows_the_line());

    // A key down across the reset: its next down is a press, and a swallowed one is no longer kept.
    drop(rig);
    let mut rig = Rig::new();
    rig.suggestion();
    assert!(rig.down(TAB).swallow);
    rig.typist.reset_keys(rig.now);
    assert_eq!(rig.up(TAB), PASS);
    rig.tap(ENTER);
    rig.down(KEY_A);
    rig.typist.reset_keys(rig.now);
    rig.tap(ENTER);
    assert_eq!(rig.down(KEY_A), PASS);
    assert!(rig.knows_the_line(), "the core read it");
}

#[cfg(windows)]
#[test]
fn the_hook_tells_whose_key_it_is() {
    use aether_typing::win_hook;
    // KBDLLHOOKSTRUCT flags: LLKHF_EXTENDED, LLKHF_INJECTED, LLKHF_UP.
    const EXTENDED: u32 = 0x01;
    const INJECTED: u32 = 0x10;
    const UP: u32 = 0x80;
    let (got, origin) = win_hook::decode(0x41, 0x1E, 0, 0);
    assert_eq!(origin, Origin::Physical);
    assert_eq!(
        got,
        KeyEvent {
            id: KEY_A,
            vk: 0x41,
            down: true
        }
    );
    let (got, origin) = win_hook::decode(0x25, 0x4B, EXTENDED | UP, 0x1234);
    assert_eq!(origin, Origin::Physical);
    assert_eq!((got.id, got.down), (LEFT_ARROW, false));
    assert_eq!(
        win_hook::decode(0x41, 0x1E, INJECTED, 0).1,
        Origin::Injected
    );
    assert_eq!(
        win_hook::decode(0x41, 0x1E, INJECTED, win_hook::OUR_TAG).1,
        Origin::Ours
    );
}
