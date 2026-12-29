//! Where the keys go (security review F1): the typed line and message never outlive the field they were typed in,
//! and in a password field, or one whose kind is not known yet, the typist does nothing at all.
//!
//! Nothing here installs a hook or an event hook, asks UI Automation, injects a key or opens a device: the computer
//! says where the focus is through `Computer::focus`, and the board the focus watcher fills is driven by hand.
#![cfg(any(windows, target_os = "macos"))]

mod common;

use aether_typing::focus::{judge, FocusBoard, Judged, Place, Seen, DOCUMENT, EDIT, RECHECK_MS};
use aether_typing::host::Update;
use aether_typing::{FieldId, FieldKind, Focus, STATS_KEY, TOGGLE_KEY};
use common::*;

fn field(n: u64, kind: FieldKind) -> Focus {
    Focus {
        field: FieldId {
            moved: n,
            window: 0,
            control: 0,
        },
        kind,
    }
}

/// Every event the field got was one the user pressed: the typist typed nothing.
fn all_from_the_user(desk: &Desk) -> bool {
    desk.field.log().iter().all(|e| e.vk != 0)
}

// ---- the focus moves: forget, type nothing ------------------------------------------------------------------------

#[test]
fn moving_to_another_field_forgets_the_message_typed_so_far() {
    // A guard that holds any message at all: if what was typed before survived, the Enter after would be held.
    let mut desk = Desk::hostile(Via::Core);
    desk.write("my secret", true);
    desk.pc.focus.set(field(1, FieldKind::Text));
    desk.now += 1000;
    desk.press(ENTER);
    assert!(!desk.holding(), "the message typed in the other field is still in memory");
}

#[test]
fn moving_while_a_suggestion_shows_types_nothing_and_forgets_the_line() {
    let mut desk = Desk::new(Via::Core);
    desk.write("say hel", true);
    desk.settle(1000);
    assert_eq!(desk.text(), "say hello");
    let before = desk.field.log_len();
    desk.pc.focus.set(field(1, FieldKind::Text));
    desk.now += 10;
    desk.press(LEFT);
    desk.release(LEFT);
    assert_eq!(desk.field.log().len(), before + 2, "only the user's own key reached the computer");
    assert!(!desk.showing(), "the core forgot the line");
    desk.settle(1000);
    assert_eq!(desk.field.log_len(), before + 2, "and typed nothing later either");
}

#[test]
fn a_pending_suggestion_is_not_typed_into_the_field_the_focus_moved_to() {
    // The pause that would bring a suggestion is spent in another field: the work between keys notices the move.
    let mut desk = Desk::new(Via::Core);
    desk.write("say hel", true);
    let before = desk.field.log_len();
    desk.pc.focus.set(field(1, FieldKind::Text));
    desk.settle(1000);
    assert_eq!(desk.field.log_len(), before, "nothing was typed");
    assert!(!desk.showing());
}

#[test]
fn a_typo_from_one_field_is_not_fixed_in_the_next() {
    let mut desk = Desk::new(Via::Core);
    desk.write("say teh", true);
    desk.pc.focus.set(field(1, FieldKind::Text));
    desk.field.set_text("");
    desk.write(" ", true);
    desk.settle(1000);
    assert_eq!(desk.text(), " ", "no fix reached the new field");
    assert!(all_from_the_user(&desk));
}

#[test]
fn the_same_field_keeps_the_line() {
    let mut desk = Desk::new(Via::Core);
    desk.pc.focus.set(field(7, FieldKind::Text));
    desk.write("say hel", true);
    desk.settle(1000);
    assert_eq!(desk.text(), "say hello", "a field that does not move is typed in as before");
}

// ---- a password field, or one not known yet: hands off -----------------------------------------------------------

fn hands_off(kind: FieldKind) {
    let mut desk = Desk::hostile(Via::Core);
    desk.pc.focus.set(field(1, kind));
    desk.write("say teh hel", true);
    desk.settle(1000);
    assert_eq!(desk.text(), "say teh hel", "no fix and no suggestion ({kind:?})");
    assert_eq!(desk.selection(), 0);
    desk.now += 1000;
    assert!(desk.press(ENTER), "Enter is not held ({kind:?})");
    desk.release(ENTER);
    desk.now += 200;
    assert!(desk.press(TAB), "Tab passes ({kind:?})");
    desk.release(TAB);
    assert!(desk.press(BACKSPACE), "Backspace passes ({kind:?})");
    desk.release(BACKSPACE);
    assert!(all_from_the_user(&desk), "the typist typed nothing ({kind:?})");
}

#[test]
fn in_a_password_field_every_key_passes_untouched() {
    hands_off(FieldKind::Password);
}

#[test]
fn in_a_field_not_known_yet_every_key_passes_untouched() {
    hands_off(FieldKind::Unknown);
}

#[test]
fn nothing_typed_in_a_password_field_is_remembered_after_it() {
    // The answer comes in for the same field (unknown, then a plain field) and the field moves on too: neither may
    // find what was typed meanwhile.
    for after in [field(1, FieldKind::Text), field(2, FieldKind::Text)] {
        let mut desk = Desk::hostile(Via::Core);
        desk.pc.focus.set(field(1, FieldKind::Unknown));
        desk.write("my secret", true);
        desk.pc.focus.set(after);
        desk.now += 1000;
        desk.press(ENTER);
        assert!(!desk.holding(), "{after:?}: the core heard what was typed before it knew the field");
    }
    let mut desk = Desk::hostile(Via::Core);
    desk.pc.focus.set(field(1, FieldKind::Password));
    desk.write("my secret", true);
    desk.pc.focus.set(field(2, FieldKind::Text));
    desk.now += 1000;
    desk.press(ENTER);
    assert!(!desk.holding(), "the core heard the password");
}

#[test]
fn a_password_field_that_takes_the_focus_mid_line_gets_nothing_typed() {
    let mut desk = Desk::new(Via::Core);
    desk.write("say hel", true);
    desk.settle(1000);
    let before = desk.field.log_len();
    desk.pc.focus.set(field(1, FieldKind::Password));
    desk.write("lo", true);
    desk.settle(1000);
    assert_eq!(desk.field.log_len(), before + 4, "only the user's two taps");
    assert!(!desk.showing());
}

#[test]
fn the_stats_key_types_nothing_into_a_password_field() {
    let mut desk = Desk::new(Via::Core);
    desk.pc.focus.set(field(1, FieldKind::Password));
    desk.now += 1000;
    desk.press(STATS_KEY);
    desk.release(STATS_KEY);
    desk.settle(1000);
    assert!(all_from_the_user(&desk), "no report typed into a password field");
}

#[test]
fn the_shortcut_still_works_in_a_password_field() {
    let mut desk = Desk::new(Via::Core);
    desk.core().borrow_mut().set_shortcut(true);
    desk.pc.focus.set(field(1, FieldKind::Password));
    desk.now += 1000;
    assert!(!desk.press(TOGGLE_KEY), "the toggle key is still the app's");
    desk.release(TOGGLE_KEY);
    let now = desk.now;
    let toggles = desk.core().borrow_mut().updates(now).into_iter().filter(|u| *u == Update::Toggle).count();
    assert_eq!(toggles, 1);
}

#[test]
fn choosing_a_mode_from_the_app_types_nothing_into_a_password_field() {
    let mut desk = Desk::new(Via::Core);
    desk.write("say hel", true);
    desk.settle(1000);
    let before = desk.field.log_len();
    desk.pc.focus.set(field(1, FieldKind::Password));
    let now = desk.now + 10;
    let pc = std::rc::Rc::clone(&desk.pc);
    desk.core().borrow_mut().cycle_mode(now, &*pc);
    desk.settle(1000);
    assert_eq!(desk.field.log_len(), before, "nothing was typed");
}

// ---- the board the focus watcher fills (focus.rs) -----------------------------------------------------------------

const HERE: Place = Place {
    window: 10,
    control: 11,
};
const THERE: Place = Place {
    window: 10,
    control: 12,
};

#[test]
fn without_a_watcher_every_field_is_unknown() {
    let board = FocusBoard::new();
    let (focus, wanted) = board.read(HERE, false, 0);
    assert_eq!(focus.kind, FieldKind::Unknown);
    assert!(!wanted, "nobody to ask");
}

#[test]
fn a_field_is_unknown_and_asked_about_until_its_answer_comes() {
    let board = FocusBoard::new();
    board.start();
    let (focus, wanted) = board.read(HERE, false, 0);
    assert_eq!(focus.kind, FieldKind::Unknown);
    assert!(wanted, "a lookup is asked for");
    let ticket = board.ticket();
    assert!(board.publish(ticket, HERE, FieldKind::Text, 0));
    assert_eq!(board.read(HERE, false, 0), (Focus { field: focus.field, kind: FieldKind::Text }, false));
}

#[test]
fn an_answer_for_another_control_does_not_count() {
    let board = FocusBoard::new();
    board.start();
    let ticket = board.ticket();
    board.publish(ticket, HERE, FieldKind::Text, 0);
    let (focus, wanted) = board.read(THERE, false, 0);
    assert_eq!(focus.kind, FieldKind::Unknown);
    assert!(wanted);
}

#[test]
fn an_answer_that_started_before_the_focus_moved_is_thrown_away() {
    let board = FocusBoard::new();
    board.start();
    let ticket = board.ticket();
    board.moved();
    assert!(!board.publish(ticket, HERE, FieldKind::Text, 0), "stale");
    assert_eq!(board.read(HERE, false, 0).0.kind, FieldKind::Unknown);
}

#[test]
fn a_move_inside_one_window_is_a_new_field() {
    // A browser's fields share one window: only the focus event tells them apart.
    let board = FocusBoard::new();
    board.start();
    board.publish(board.ticket(), HERE, FieldKind::Text, 0);
    let before = board.read(HERE, false, 0).0;
    board.moved();
    let after = board.read(HERE, false, 0).0;
    assert_ne!(before.field, after.field);
    assert_eq!(after.kind, FieldKind::Unknown);
}

#[test]
fn a_failed_lookup_is_unknown_and_not_asked_again_for_the_same_field() {
    let board = FocusBoard::new();
    board.start();
    board.publish(board.ticket(), HERE, FieldKind::Unknown, 0);
    assert_eq!(board.read(HERE, false, 0).0.kind, FieldKind::Unknown);
    assert!(!board.read(HERE, false, 0).1, "no storm of lookups");
}

#[test]
fn a_win32_password_edit_is_a_password_field_without_waiting() {
    let board = FocusBoard::new();
    assert_eq!(board.read(HERE, true, 0).0.kind, FieldKind::Password, "even with no watcher");
    board.start();
    board.publish(board.ticket(), HERE, FieldKind::Text, 0);
    assert_eq!(board.read(HERE, true, 0).0.kind, FieldKind::Password, "the style wins over an older answer");
}

#[test]
fn stopping_the_watcher_forgets_the_answers() {
    let board = FocusBoard::new();
    board.start();
    let ticket = board.ticket();
    board.publish(ticket, HERE, FieldKind::Text, 0);
    board.stop();
    assert_eq!(board.read(HERE, false, 0).0.kind, FieldKind::Unknown);
    board.start();
    assert_eq!(board.read(HERE, false, 0).0.kind, FieldKind::Unknown, "an answer from before is not reused");
    assert!(!board.publish(ticket, HERE, FieldKind::Text, 0), "nor can a lookup from before land");
}

#[test]
fn a_text_answer_is_rechecked_after_a_while_and_holds_meanwhile() {
    // A focus event Windows never sent must not leave a field counted as plain text for good.
    let board = FocusBoard::new();
    board.start();
    board.publish(board.ticket(), HERE, FieldKind::Text, 1000);
    assert_eq!(board.read(HERE, false, 1000 + RECHECK_MS - 1), (board.read(HERE, false, 1000).0, false));
    let (focus, wanted) = board.read(HERE, false, 1000 + RECHECK_MS);
    assert_eq!(focus.kind, FieldKind::Text, "typing is not interrupted while it is rechecked");
    assert!(wanted, "a recheck is asked for");
    assert!(board.publish(board.ticket(), HERE, FieldKind::Password, 1000 + RECHECK_MS + 5));
    assert_eq!(board.read(HERE, false, 1000 + RECHECK_MS + 6).0.kind, FieldKind::Password, "the recheck wins");
}

#[test]
fn a_password_or_unknown_answer_is_not_rechecked_on_a_timer() {
    let board = FocusBoard::new();
    board.start();
    board.publish(board.ticket(), HERE, FieldKind::Unknown, 0);
    assert!(!board.read(HERE, false, 60_000).1);
}

#[test]
fn the_clock_wrapping_does_not_stop_rechecks() {
    let board = FocusBoard::new();
    board.start();
    board.publish(board.ticket(), HERE, FieldKind::Text, u32::MAX - 10);
    assert!(board.read(HERE, false, RECHECK_MS).1);
}

// ---- judging what UI Automation saw (focus.rs `judge`) ------------------------------------------------------------

fn edit_box() -> Seen {
    Seen {
        class: Some("Edit".into()),
        control: Some(EDIT),
        keyboard_focus: Some(true),
        password: Some(false),
        read_only: Some(false),
        text_pattern: false,
    }
}

#[test]
fn an_editable_box_with_the_focus_is_text() {
    assert_eq!(judge(&edit_box()), Judged::Text);
    let document = Seen { control: Some(DOCUMENT), read_only: None, text_pattern: true, ..edit_box() };
    assert_eq!(judge(&document), Judged::Text, "a document with a text pattern (a word processor)");
}

#[test]
fn a_password_flag_wins_even_when_nothing_else_could_be_read() {
    let seen = Seen { class: None, control: None, keyboard_focus: None, password: Some(true), read_only: None, text_pattern: false };
    assert_eq!(judge(&seen), Judged::Password);
}

#[test]
fn anything_not_positively_an_editable_field_is_unknown() {
    let cases = [
        ("class unreadable", Seen { class: None, ..edit_box() }),
        ("password flag unreadable", Seen { password: None, ..edit_box() }),
        ("not an edit or document", Seen { control: Some(50033), ..edit_box() }),
        ("control type unreadable", Seen { control: None, ..edit_box() }),
        ("no keyboard focus", Seen { keyboard_focus: Some(false), ..edit_box() }),
        ("keyboard focus unreadable", Seen { keyboard_focus: None, ..edit_box() }),
        ("read only", Seen { read_only: Some(true), ..edit_box() }),
        ("neither value nor text pattern", Seen { read_only: None, text_pattern: false, ..edit_box() }),
    ];
    for (why, seen) in cases {
        assert_eq!(judge(&seen), Judged::Unknown, "{why}");
    }
}

#[test]
fn a_browser_that_has_not_shown_its_fields_is_not_ready() {
    for class in ["Chrome_RenderWidgetHostHWND", "MozillaWindowClass"] {
        let seen = Seen { class: Some(class.into()), control: Some(DOCUMENT), ..edit_box() };
        assert_eq!(judge(&seen), Judged::NotReady, "{class}");
    }
}

// ---- the focus moves while a batch is being sent (win_host.rs) -----------------------------------------------------

/// The suggestion is being typed; inside that send the user presses Enter in the old field (which queues the
/// suggestion's removal and the Enter), then the focus moves, and (`then_key`) the user presses x in the new field.
/// The removal was made for the old field: it must not reach the new one. The user's own keys still arrive, in order.
fn focus_moves_during_a_send(then_key: bool) {
    use aether_typing::host::{flush, hook_key, Core};
    use aether_typing::{KeyEvent, Origin, Typist};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    let (pc, text) = (Rc::new(Pc::default()), Rc::new(Field::default()));
    let mut core = Core::new(Typist::new(Some(open_engine(quiet_guard()))));
    core.set_active(true, 0, &*pc);
    let core = RefCell::new(core);
    let now = Cell::new(0u32);
    let inside = Cell::new(false);
    let mark = Cell::new(None::<usize>);
    let send = |batch: &[KeyEvent]| {
        for &ev in batch {
            text.apply(ev);
        }
        if inside.replace(false) {
            mark.set(Some(text.log_len()));
            let none = |b: &[KeyEvent]| panic!("a nested flush must not send: {b:?}");
            for down in [true, false] {
                hook_key(&core, physical(ENTER, down), Origin::Physical, now.get(), &*pc, &none);
            }
            pc.focus.set(field(1, FieldKind::Text));
            if then_key {
                for down in [true, false] {
                    hook_key(&core, physical(key_for('x').0, down), Origin::Physical, now.get(), &*pc, &none);
                }
            }
        }
    };
    let press = |id, down| {
        let ev = physical(id, down);
        if !hook_key(&core, ev, Origin::Physical, now.get(), &*pc, &send) {
            text.apply(ev);
        }
    };
    for c in "say hel".chars() {
        now.set(now.get() + KEY_MS);
        press(key_for(c).0, true);
        press(key_for(c).0, false);
    }
    now.set(now.get() + 1000);
    inside.set(true);
    for _ in 0..SETTLE_CALLS {
        core.borrow_mut().work(now.get(), &*pc);
        flush(&core, now.get(), &*pc, &send);
    }
    let mark = mark.get().expect("the suggestion was typed");
    let after: Vec<KeyEvent> = text.log()[mark..].to_vec();
    assert!(after.iter().all(|e| e.vk != 0), "nothing made for the old field reached the new one: {after:?}");
    let mut expected = vec![physical(ENTER, true), physical(ENTER, false)];
    if then_key {
        expected.extend([physical(key_for('x').0, true), physical(key_for('x').0, false)]);
    }
    assert_eq!(after, expected, "the user's own keys arrive, in order");
    assert!(text.held().is_empty(), "no modifier is left held");
}

#[test]
fn a_move_seen_by_a_key_during_a_send_drops_what_was_made_for_the_old_field() {
    focus_moves_during_a_send(true);
}

#[test]
fn a_move_with_no_key_during_a_send_is_seen_before_the_next_batch() {
    focus_moves_during_a_send(false);
}
