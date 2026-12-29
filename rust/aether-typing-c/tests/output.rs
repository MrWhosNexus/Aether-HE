//! What the typist types (`drain`, `ms_qmk_work`) and how the typing thread sends it. No Win32 input call: the
//! computer and `SendInput` are fakes.
#![cfg(any(windows, target_os = "macos"))]

use std::cell::{Cell, RefCell};

use aether_typing::{
    host::{flush, hook_key, Core, Update},
    send_string, Batch, Computer, KeyEvent, KeyId, Mode, Mods, Origin, Typist,
};

const ESC: KeyId = KeyId::new(0x01, false);
const BACKSPACE: KeyId = KeyId::new(0x0E, false);
const ENTER: KeyId = KeyId::new(0x1C, false);
const LSHIFT: KeyId = KeyId::new(0x2A, false);
const RSHIFT: KeyId = KeyId::new(0x36, false);
const RCTRL: KeyId = KeyId::new(0x1D, true);
const X: KeyId = KeyId::new(0x2D, false);
const LEFT: KeyId = KeyId::new(0x4B, true);
const RIGHT: KeyId = KeyId::new(0x4D, true);

const VK_RETURN: u16 = 0x0D;

/// Keys are this far apart, as upstream's own tests type.
const KEY_MS: u32 = 120;
/// Longer than `KB_PAUSE_MS`.
const PAUSE_MS: u32 = 400;

#[derive(Default)]
struct Pc(Cell<Mods>);

impl Computer for Pc {
    fn mods(&self) -> Mods {
        self.0.get()
    }
    fn caps_lock(&self) -> bool {
        false
    }
}

fn down(id: KeyId) -> KeyEvent {
    KeyEvent {
        id,
        vk: 0,
        down: true,
    }
}

fn up(id: KeyId) -> KeyEvent {
    KeyEvent {
        id,
        vk: 0,
        down: false,
    }
}

fn taps(id: KeyId, count: usize) -> Batch {
    [down(id), up(id)].repeat(count)
}

/// What a text field on a US layout would show for these events.
fn on_screen(batch: &[KeyEvent]) -> String {
    let rows = [
        (0x02, "1234567890-=", "!@#$%^&*()_+"),
        (0x10, "qwertyuiop[]", "QWERTYUIOP{}"),
        (0x1E, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (0x2B, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
    ];
    let mut shift = false;
    let mut text = String::new();
    for event in batch {
        assert_eq!((event.vk, event.id.extended), (0, false), "{event:?}");
        if event.id == LSHIFT {
            shift = event.down;
        } else if event.down {
            text.push(match event.id.scan {
                0x39 => ' ',
                0x1C => '\n',
                scan => rows
                    .iter()
                    .find_map(|&(first, plain, shifted)| {
                        let row = if shift { shifted } else { plain };
                        row.chars().nth(usize::from(scan.checked_sub(first)?))
                    })
                    .expect("a key that types"),
            });
        }
    }
    assert!(!shift, "Shift is left up");
    let downs = batch.iter().filter(|event| event.down).count();
    assert_eq!(downs * 2, batch.len(), "every press is released");
    text
}

fn typist() -> Typist {
    Typist::new(Some(aether_typing_c::open().expect("the core opens")))
}

/// Feed the core `text` as typed, without the hook. The time of the last key.
fn type_into(typist: &mut Typist, text: &str) -> u32 {
    let pc = Pc::default();
    let mut now = 10_000;
    for c in text.bytes() {
        now += KEY_MS;
        let engine = typist.engine_mut().unwrap();
        engine.key_char(c, now);
        for _ in 0..500 {
            assert!(typist.work(now, &pc).is_empty(), "nothing before a pause");
        }
    }
    now
}

/// `work` until it types something.
fn work_until_typing(typist: &mut Typist, now: u32, pc: &Pc) -> Batch {
    (0..2000)
        .map(|_| typist.work(now, pc))
        .find(|batch| !batch.is_empty())
        .expect("work types something")
}

/// A typist whose suggestion "orrow" is on screen.
fn showing() -> (Typist, u32) {
    let mut typist = typist();
    let now = type_into(&mut typist, "i will see you tom") + PAUSE_MS;
    work_until_typing(&mut typist, now, &Pc::default());
    (typist, now)
}

#[test]
fn a_suggestion_is_typed_and_selected_backwards() {
    let mut typist = typist();
    let last = type_into(&mut typist, "i will see you tom");
    let pc = Pc::default();
    assert!((0..500).all(|_| typist.work(last + KEY_MS, &pc).is_empty()));

    let mut calls = 0;
    let batch = loop {
        calls += 1;
        let batch = typist.work(last + PAUSE_MS, &pc);
        if !batch.is_empty() {
            break batch;
        }
        assert!(calls < 2000, "no suggestion");
    };
    assert!(
        calls > 5,
        "one model step per call, not the whole suggestion"
    );

    // Both outputs, in order: the text, then Shift+Left over all of it, with the arrow block's Left.
    let (text, select) = batch.split_at(10);
    assert_eq!(on_screen(text), "orrow");
    assert_eq!(
        select,
        [vec![down(LSHIFT)], taps(LEFT, 5), vec![up(LSHIFT)]].concat()
    );
    assert!((0..500).all(|_| typist.work(last + PAUSE_MS, &pc).is_empty()));
}

#[test]
fn accepting_is_one_right_arrow_and_removing_one_backspace() {
    let pc = Pc::default();
    let (mut showing_now, now) = showing();
    showing_now.engine_mut().unwrap().key_tab(now + KEY_MS);
    assert_eq!(showing_now.drain(&pc), taps(RIGHT, 1));
    assert_eq!(showing_now.drain(&pc), []);
    drop(showing_now);

    let (mut typist, now) = showing();
    typist.engine_mut().unwrap().set_mode(Mode::Off);
    assert_eq!(typist.drain(&pc), taps(BACKSPACE, 1));
    assert_eq!(typist.work(now + PAUSE_MS, &pc), []);
}

#[test]
fn a_fix_backspaces_over_the_word_and_types_it_with_shift_where_needed() {
    let mut typist = typist();
    let pc = Pc::default();
    let mut now = 10_000;
    for c in *b"Teh " {
        now += KEY_MS;
        typist.engine_mut().unwrap().key_char(c, now);
    }
    let batch = work_until_typing(&mut typist, now, &pc);
    let (erase, text) = batch.split_at(8);
    assert_eq!(erase, taps(BACKSPACE, 4));
    assert_eq!(on_screen(text), "The ");
    assert_eq!(
        text[..4],
        [
            down(LSHIFT),
            down(KeyId::new(0x14, false)),
            up(KeyId::new(0x14, false)),
            up(LSHIFT)
        ]
    );
}

#[test]
fn every_printable_character_and_enter_are_typed() {
    let text: String = (' '..='~').chain(['\n']).collect();
    let mut batch = Batch::new();
    send_string(&mut batch, &text);
    assert_eq!(on_screen(&batch), text);

    let mut batch = Batch::new();
    send_string(&mut batch, "\u{e9}\u{2014}");
    assert_eq!(batch, []);
}

#[test]
fn held_modifiers_are_released_around_each_output_and_pressed_again() {
    let mut typist = typist();
    let pc = Pc(Cell::new(Mods {
        right_ctrl: true,
        right_shift: true,
        ..Mods::default()
    }));
    let mut now = 10_000;
    for c in *b"Teh " {
        now += KEY_MS;
        typist.engine_mut().unwrap().key_char(c, now);
    }
    let batch = work_until_typing(&mut typist, now, &pc);

    let release = [up(RCTRL), up(RSHIFT)];
    let restore = [down(RCTRL), down(RSHIFT)];
    let mut text = Batch::new();
    send_string(&mut text, "The ");
    let expected = [
        release.to_vec(),
        taps(BACKSPACE, 4),
        restore.to_vec(),
        release.to_vec(),
        text,
        restore.to_vec(),
    ]
    .concat();
    assert_eq!(batch, expected);
}

#[test]
fn without_an_engine_nothing_is_typed() {
    let mut typist = Typist::new(None);
    assert_eq!(typist.work(1000, &Pc::default()), []);
    assert_eq!(typist.drain(&Pc::default()), []);
}

#[cfg(windows)]
#[test]
fn events_are_tagged_ours_and_sent_by_scan_code() {
    use aether_typing::{win_hook, win_send};
    let fields = |event: KeyEvent| {
        // SAFETY: input_of makes keyboard inputs.
        let key = unsafe { win_send::input_of(&event).Anonymous.ki };
        assert_eq!(key.dwExtraInfo, win_hook::OUR_TAG);
        assert_eq!(key.time, 0);
        (key.wVk, key.wScan, key.dwFlags)
    };
    // KEYEVENTF_EXTENDEDKEY 1, KEYUP 2, SCANCODE 8.
    assert_eq!(fields(down(X)), (0, 0x2D, 8));
    assert_eq!(fields(up(LEFT)), (0, 0x4B, 8 | 1 | 2));
    // A key sent on keeps the virtual key Windows gave it.
    let kept = KeyEvent {
        id: ENTER,
        vk: VK_RETURN,
        down: true,
    };
    assert_eq!(fields(kept), (0x0D, 0x1C, 0));
}

/// The thread's core with the hook in, and the time of the last key.
fn active_core(text: &str) -> (RefCell<Core>, u32) {
    let mut typist = typist();
    let now = type_into(&mut typist, text);
    let mut core = Core::new(typist);
    core.set_active(true, now, &Pc::default());
    (RefCell::new(core), now)
}

/// Work as the thread does until something is sent; `during` runs inside that send, as hook calls do.
fn work_and_send(core: &RefCell<Core>, now: u32, pc: &Pc, during: &dyn Fn()) -> Vec<Batch> {
    let sent = RefCell::new(Vec::new());
    let send = |batch: &[KeyEvent]| {
        let first = sent.borrow().is_empty();
        sent.borrow_mut().push(batch.to_vec());
        if first {
            during();
        }
    };
    for _ in 0..2000 {
        core.borrow_mut().work(now, pc);
        flush(core, now, pc, &send);
        if !sent.borrow().is_empty() {
            break;
        }
    }
    sent.into_inner()
}

/// A key from the keyboard, as the hook hands it over. Panics if it sends anything itself.
fn press_during_send(core: &RefCell<Core>, event: KeyEvent, now: u32, pc: &Pc) -> bool {
    hook_key(core, event, Origin::Physical, now, pc, &|batch| {
        panic!("sent from inside a send: {batch:?}")
    })
}

#[test]
fn enter_reaches_the_computer_after_the_suggestion_it_removes_is_gone() {
    let (core, now) = active_core("i will see you tom");
    let pc = Pc::default();
    let now = now + PAUSE_MS;
    assert_eq!(work_and_send(&core, now, &pc, &|| {}).len(), 1);

    let enter = KeyEvent {
        id: ENTER,
        vk: VK_RETURN,
        down: true,
    };
    let sent = RefCell::new(Vec::new());
    let swallowed = hook_key(
        &core,
        enter,
        Origin::Physical,
        now + KEY_MS,
        &pc,
        &|batch| sent.borrow_mut().push(batch.to_vec()),
    );
    assert!(swallowed);
    assert_eq!(
        sent.into_inner(),
        [[taps(BACKSPACE, 1), vec![enter]].concat()],
        "one batch, Backspace first"
    );
}

#[test]
fn keys_that_come_while_a_batch_is_being_sent_follow_it() {
    let (core, now) = active_core("i will see you tom");
    let pc = Pc::default();
    let now = now + PAUSE_MS;
    let sent = work_and_send(&core, now, &pc, &|| {
        for event in [down(X), up(X)] {
            assert!(
                press_during_send(&core, event, now + KEY_MS, &pc),
                "held back"
            );
        }
    });
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1], taps(X, 1));
}

#[test]
fn what_other_software_injects_during_a_send_is_left_alone() {
    let (core, now) = active_core("i will see you tom");
    let pc = Pc::default();
    let now = now + PAUSE_MS;
    let sent = work_and_send(&core, now, &pc, &|| {
        let never = |batch: &[KeyEvent]| panic!("sent {batch:?}");
        assert!(!hook_key(
            &core,
            down(X),
            Origin::Injected,
            now,
            &pc,
            &never
        ));
    });
    assert_eq!(sent.len(), 1);
}

#[test]
fn during_a_send_the_modifiers_are_the_users_not_the_batchs() {
    let (core, now) = active_core("i will see you tom");
    let pc = Pc::default();
    let now = now + PAUSE_MS;
    let sent = work_and_send(&core, now, &pc, &|| {
        // Half way through the batch Windows says Shift is held: the batch's own, to select the suggestion.
        pc.0.set(Mods {
            left_shift: true,
            ..Mods::default()
        });
        assert!(press_during_send(&core, down(ESC), now + KEY_MS, &pc));
    });
    assert_eq!(sent[1], [taps(BACKSPACE, 1), vec![down(ESC)]].concat());
    drop(core);

    // The user's own Shift, pressed during the send, is released around what Escape removes.
    let (core, now) = active_core("i will see you tom");
    let pc = Pc::default();
    let now = now + PAUSE_MS;
    let sent = work_and_send(&core, now, &pc, &|| {
        for event in [down(LSHIFT), down(ESC)] {
            assert!(press_during_send(&core, event, now + KEY_MS, &pc));
        }
    });
    let expected = [
        vec![down(LSHIFT), up(LSHIFT)],
        taps(BACKSPACE, 1),
        vec![down(LSHIFT), down(ESC)],
    ];
    assert_eq!(sent[1], expected.concat());
}

#[test]
fn a_key_with_nothing_to_type_passes_untouched() {
    let (core, now) = active_core("");
    let pc = Pc::default();
    for event in [down(X), up(X)] {
        assert!(!press_during_send(&core, event, now + KEY_MS, &pc));
    }
}

#[test]
fn taking_the_hook_out_types_nothing() {
    let (core, now) = active_core("i will see you tom");
    let pc = Pc::default();
    let now = now + PAUSE_MS;
    work_and_send(&core, now, &pc, &|| {});

    core.borrow_mut().set_active(false, now, &pc);
    let never = |batch: &[KeyEvent]| panic!("sent {batch:?}");
    flush(&core, now, &pc, &never);
    assert!(!core.borrow_mut().typist().engine().unwrap().showing());

    // Nor do the app's commands, with the hook out.
    core.borrow_mut().cycle_mode(now, &pc);
    core.borrow_mut().set_mode(Mode::Off, now, &pc);
    core.borrow_mut().work(now + PAUSE_MS, &pc);
    flush(&core, now, &pc, &never);
    assert!(!core.borrow().settling(now));
}

#[test]
fn the_thread_works_for_a_while_after_a_key_and_then_sleeps() {
    let (core, now) = active_core("");
    assert!(!core.borrow().settling(now), "nothing has happened");
    press_during_send(&core, down(X), now, &Pc::default());
    assert!(core.borrow().settling(now));
    assert!(core.borrow().settling(now + PAUSE_MS + 600));
    assert!(!core.borrow().settling(now + 60_000));
}

#[test]
fn the_app_hears_the_mode_at_the_start_and_only_changes_after() {
    let mut core = Core::new(typist());
    assert_eq!(core.updates(0), [Update::Mode(Mode::GhostText)]);
    assert_eq!(core.updates(1), []);
    core.set_mode(Mode::TabOnly, 2, &Pc::default());
    assert_eq!(core.updates(3), [Update::Mode(Mode::TabOnly)]);
}

#[test]
fn the_flash_starts_and_ends_with_no_key_pressed() {
    let mut core = Core::new(typist());
    let pc = Pc::default();
    core.set_active(true, 0, &pc);
    core.updates(0);

    core.cycle_mode(1000, &pc);
    let updates = core.updates(1000);
    assert_eq!(updates[0], Update::Mode(Mode::TabOnly));
    let [_, Update::Lights(flash)] = &updates[..] else {
        panic!("no flash: {updates:?}");
    };
    assert!(!flash.0.is_empty());

    // Still ticking when it is due to end.
    assert!(core.settling(1599));
    assert_eq!(core.updates(1599), []);
    assert!(core.settling(1600));
    assert_eq!(core.updates(1600), [Update::Lights(Default::default())]);
}
