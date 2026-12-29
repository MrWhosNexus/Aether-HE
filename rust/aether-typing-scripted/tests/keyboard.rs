//! Every case of upstream's `tests/test_keyboard.py` (commit 197ccdf), run end to end through the Rust port: key
//! events in, the batches and passed keys applied in order to a text field that behaves like `keyboard/desk.c`.
//!
//! The C is upstream's, built with its scripted model (`fake_model.c`) and the small word list of the Python test.
//! Each case runs twice, `through_typist` (`Typist::key` and `work`) and `through_core` (`win_host::Core`, `hook_key`
//! and `flush`, with the sending calling the hook back as `SendInput` does): the same result both ways.
//!
//! Where a case says `desk.key("enter_modified")`, the Ctrl key is pressed, then Enter, as a person does; the
//! Ctrl press is a key the keyboard calls `kb_key_other` for, which leaves the same state upstream's direct
//! `kb_key_enter_modified` call does.
#![cfg(any(windows, target_os = "macos"))]

mod common;

use aether_typing::{Mode, Verdict};
use common::{Desk, Named::*, Via, ENTER, KEY_MS, LEFT_CTRL};

const PASS: Verdict = Verdict::Pass;
const SWALLOW: Verdict = Verdict::Swallow;

/// One test per case, twice: `<case>::through_typist` and `<case>::through_core`; on a Mac also `through_tap`, with
/// what its event tap does around the core (`mac_send`).
macro_rules! cases {
    ($(fn $name:ident($d:ident) $body:block)*) => {$(
        mod $name {
            use super::*;
            fn run($d: &mut Desk) $body
            #[test]
            fn through_typist() { run(&mut Desk::new(Via::Typist)) }
            #[test]
            fn through_core() { run(&mut Desk::new(Via::Core)) }
            #[cfg(target_os = "macos")]
            #[test]
            fn through_tap() { run(&mut Desk::new(Via::Tap)) }
        }
    )*};
}

/// The cases that use `dict(QUIET_GUARD, bias=5.0)` packed at 0.9.
macro_rules! hostile_cases {
    ($(fn $name:ident($d:ident) $body:block)*) => {$(
        mod $name {
            use super::*;
            fn run($d: &mut Desk) $body
            #[test]
            fn through_typist() { run(&mut Desk::hostile(Via::Typist)) }
            #[test]
            fn through_core() { run(&mut Desk::hostile(Via::Core)) }
            #[cfg(target_os = "macos")]
            #[test]
            fn through_tap() { run(&mut Desk::hostile(Via::Tap)) }
        }
    )*};
}

cases! {
    // test_a_pause_shows_the_suggestion_selected_and_tab_accepts_it
    fn a_pause_shows_the_suggestion_selected_and_tab_accepts_it(desk) {
        desk.write("say hel", true);
        desk.settle(1000);
        assert_eq!(desk.text(), "say hello");
        assert_eq!(desk.selection(), 2);
        assert!(desk.showing());
        assert_eq!(desk.key(Tab), SWALLOW);
        assert_eq!(desk.text(), "say hello");
        assert_eq!(desk.selection(), 0);
        assert!(!desk.showing());
    }

    // test_typing_over_a_suggestion_replaces_it
    fn typing_over_a_suggestion_replaces_it(desk) {
        desk.write("say hel", true);
        desk.settle(1000);
        desk.write("p", true);
        assert_eq!(desk.text(), "say help");
        assert!(!desk.showing());
    }

    // test_backspace_removes_only_the_suggestion
    fn backspace_removes_only_the_suggestion(desk) {
        desk.write("say hel", true);
        desk.settle(1000);
        desk.key(Backspace);
        assert_eq!(desk.text(), "say hel");
    }

    // test_no_suggestion_when_the_model_is_unsure_or_a_sentence_starts
    fn no_suggestion_when_the_model_is_unsure_or_a_sentence_starts(desk) {
        desk.write("say goo", true);
        desk.settle(1000);
        assert_eq!(desk.text(), "say goo");
        desk.key(Enter);
        desk.write("Done. ", true);
        desk.settle(1000);
        assert!(desk.text().ends_with("Done. "));
    }

    // test_the_word_in_progress_is_finished_as_the_one_listed_word_that_starts_like_it
    fn the_word_in_progress_is_finished_as_the_one_listed_word_that_starts_like_it(desk) {
        // the model leans to "e" at 0.6; only "soon" is listed after "so"
        desk.write("see you so", true);
        desk.settle(1000);
        assert_eq!(desk.text(), "see you soon");
        assert_eq!(desk.selection(), 2);
        assert!(desk.showing());
    }

    // test_no_suggestion_when_no_listed_word_starts_like_the_word_in_progress
    fn no_suggestion_when_no_listed_word_starts_like_the_word_in_progress(desk) {
        // after "t" the model is sure of "he ", but no listed word starts with "xt"
        desk.write("say xt", true);
        desk.settle(1000);
        assert_eq!(desk.text(), "say xt");
    }

    // test_after_a_cursor_key_the_keyboard_waits_for_a_space_and_reads_on_from_there
    fn after_a_cursor_key_the_keyboard_waits_for_a_space_and_reads_on_from_there(desk) {
        desk.write("say ", true);
        desk.key(Other);
        desk.write("hel", true);
        desk.settle(1000);
        // the cursor may sit inside a word it never saw
        assert_eq!(desk.text(), "say hel");
        assert!(!desk.showing());
        desk.write(" say hel", true);
        desk.settle(1000);
        assert_eq!(desk.text(), "say hel say hello");
        assert!(desk.showing());
    }

    // test_after_a_cursor_key_a_word_is_fixed_once_the_model_has_read_a_word_before_it
    fn after_a_cursor_key_a_word_is_fixed_once_the_model_has_read_a_word_before_it(desk) {
        desk.key(Other);
        desk.write("teh teh teh ", true);
        // The first may end a word the keyboard never saw; the second starts the model's window, with nothing before
        // it to score it by (a window that is not the start of the text never predicts its first word).
        assert_eq!(desk.text(), "teh teh the ");
    }

    // test_a_double_space_after_a_cursor_key_does_not_start_the_window_on_a_space
    fn a_double_space_after_a_cursor_key_does_not_start_the_window_on_a_space(desk) {
        desk.key(Other);
        desk.write("a  teh ", true);
        assert_eq!(desk.text(), "a  teh ");
    }

    // test_backspace_past_the_start_of_a_moved_line_makes_it_unknown_again
    fn backspace_past_the_start_of_a_moved_line_makes_it_unknown_again(desk) {
        desk.key(Other);
        desk.write("x hel", true);
        for _ in 0..4 {
            desk.key(Backspace);
        }
        desk.write("hel", true);
        desk.settle(1000);
        assert!(!desk.showing());
    }

    // test_the_keyboard_typing_enter_itself_starts_a_known_line
    fn the_keyboard_typing_enter_itself_starts_a_known_line(desk) {
        desk.key(Other);
        desk.engine(|e| e.new_line());
        desk.write("hel", true);
        desk.settle(1000);
        assert_eq!(desk.text(), "hello");
        assert!(desk.showing());
    }

    // test_enter_holds_a_secret_once_and_a_second_enter_sends_it
    fn enter_holds_a_secret_once_and_a_second_enter_sends_it(desk) {
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Enter), SWALLOW);
        assert!(desk.holding());
        assert!(!desk.text().contains('\n'));
        assert_eq!(desk.key(Enter), PASS);
        assert!(desk.text().ends_with("4821\n"));
        desk.write("see you soon", true);
        assert_eq!(desk.key(Enter), PASS);
    }

    // test_enter_holds_a_secret_on_a_line_the_keyboard_did_not_see_start
    fn enter_holds_a_secret_on_a_line_the_keyboard_did_not_see_start(desk) {
        desk.key(Other);
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Enter), SWALLOW);
    }

    // test_a_secret_typed_before_a_cursor_key_still_holds_enter_until_it_is_sent
    fn a_secret_typed_before_a_cursor_key_still_holds_enter_until_it_is_sent(desk) {
        desk.write("my pin is 4821", true);
        desk.key(Other);
        desk.write(" see you", true);
        assert_eq!(desk.key(Enter), SWALLOW);
        assert_eq!(desk.key(Enter), PASS);
        desk.write("see you soon", true);
        assert_eq!(desk.key(Enter), PASS);
    }

    // test_enter_holds_a_secret_that_a_cursor_key_or_the_space_after_it_splits[name-then-value-after-a-move]
    fn enter_holds_a_secret_split_by_a_move_name_then_value_after_a_move(desk) {
        desk.key(Other);
        desk.write("pin 4821", true);
        assert_eq!(desk.key(Enter), SWALLOW);
    }

    // ... [card-after-a-move]
    fn enter_holds_a_secret_split_by_a_move_card_after_a_move(desk) {
        desk.key(Other);
        desk.write("4111 1111 1111 1111", true);
        assert_eq!(desk.key(Enter), SWALLOW);
    }

    // ... [split-by-a-move]
    fn enter_holds_a_secret_split_by_a_move_split_by_a_move(desk) {
        desk.write("my pin is ", true);
        desk.key(Other);
        desk.write("4821", true);
        assert_eq!(desk.key(Enter), SWALLOW);
    }

    // test_backspace_after_a_cursor_key_cannot_take_back_what_was_typed_before_it
    fn backspace_after_a_cursor_key_cannot_take_back_what_was_typed_before_it(desk) {
        desk.write("my pin is 4821", true);
        desk.key(Other);
        for _ in 0..14 {
            desk.key(Backspace);
        }
        desk.write("hello", true);
        // the guard cannot tell what those deleted, so it keeps the secret
        assert_eq!(desk.key(Enter), SWALLOW);
    }

    // test_backspace_takes_back_a_secret_typed_since_the_last_cursor_key
    fn backspace_takes_back_a_secret_typed_since_the_last_cursor_key(desk) {
        desk.key(Other);
        desk.write("my pin is 4821", true);
        for _ in 0..4 {
            desk.key(Backspace);
        }
        assert_eq!(desk.key(Enter), PASS);
    }

    // test_the_keyboard_typing_enter_itself_starts_a_new_message
    fn the_keyboard_typing_enter_itself_starts_a_new_message(desk) {
        desk.write("my pin is 4821", true);
        desk.engine(|e| e.new_line());
        assert_eq!(desk.key(Enter), PASS);
    }

    // test_a_secret_in_the_half_of_a_long_message_it_lets_go_still_holds_enter
    fn a_secret_in_the_half_of_a_long_message_it_lets_go_still_holds_enter(desk) {
        desk.write(&format!("my pin is 4821 {}", "word ".repeat(110)), false);
        assert_eq!(desk.key(Enter), SWALLOW);
    }

    // test_a_modified_enter_is_guarded_but_does_not_start_a_new_line_or_message
    //
    // Upstream calls kb_key_enter_modified twice. On a keyboard the Ctrl key is held between the two: pressed again,
    // it would be a key of its own (see `a_ctrl_pressed_again_between_two_modified_enters_is_a_key_in_between`).
    fn a_modified_enter_is_guarded_but_does_not_start_a_new_line_or_message(desk) {
        desk.write("my pin is 4821", true);
        desk.now += KEY_MS;
        desk.press(LEFT_CTRL);
        assert_eq!(desk.tap(ENTER), SWALLOW);
        desk.now += KEY_MS;
        // sent anyway, or not sent at all: the keyboard cannot tell
        assert_eq!(desk.tap(ENTER), PASS);
        desk.release(LEFT_CTRL);
        desk.write("hel", true);
        desk.settle(1000);
        assert!(desk.text().ends_with("4821hel"));
        // the line is unknown until the next space
        assert!(!desk.showing());
        // the message may still be on screen
        assert_eq!(desk.key(Enter), SWALLOW);
    }

    // Not a case of test_keyboard.py: what the glue does that upstream's test leaves out. ms_qmk.c passes the Ctrl key
    // itself to kb_key_other (a key that is not text), and that lets go of a held message.
    fn a_ctrl_pressed_again_between_two_modified_enters_is_a_key_in_between(desk) {
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(EnterModified), SWALLOW);
        assert!(desk.holding());
        desk.now += KEY_MS;
        desk.press(LEFT_CTRL);
        assert!(!desk.holding());
        desk.release(LEFT_CTRL);
        assert_eq!(desk.key(EnterModified), SWALLOW);
    }

    // test_turning_the_keyboard_off_forgets_a_secret
    fn turning_the_keyboard_off_forgets_a_secret(desk) {
        desk.write("my pin is 4821", true);
        desk.engine(|e| e.set_mode(Mode::Off));
        desk.engine(|e| e.set_mode(Mode::GhostText));
        assert_eq!(desk.key(Enter), PASS);
    }

    // test_tab_only_types_nothing_until_tab_types_the_suggestion
    fn tab_only_types_nothing_until_tab_types_the_suggestion(desk) {
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.write("say hel", true);
        desk.settle(1000);
        assert_eq!(desk.text(), "say hel");
        assert!(!desk.showing());
        assert!(desk.offering());
        assert_eq!(desk.key(Tab), SWALLOW);
        assert_eq!(desk.text(), "say hello");
        assert!(!desk.offering());
        // the keyboard read the suggestion as typed: "the" after it is not fixed or broken
        desk.write(" the", true);
        assert_eq!(desk.text(), "say hello the");
    }

    // test_tab_only_backspace_right_after_an_accept_takes_all_of_it_back
    fn tab_only_backspace_right_after_an_accept_takes_all_of_it_back(desk) {
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.write("say hel", true);
        desk.settle(1000);
        desk.key(Tab);
        assert_eq!(desk.key(Backspace), SWALLOW);
        assert_eq!(desk.text(), "say hel");
        desk.settle(1000);
        // not offered again
        assert!(!desk.offering());
        assert_eq!(desk.key(Tab), PASS);
        assert_eq!(desk.text(), "say hel\t");
        desk.key(Backspace);
        desk.write("p", true);
        assert_eq!(desk.text(), "say help");
    }

    // test_tab_only_tab_right_after_an_accept_goes_to_the_computer
    fn tab_only_tab_right_after_an_accept_goes_to_the_computer(desk) {
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.write("say hel", true);
        desk.settle(1000);
        desk.key(Tab);
        assert_eq!(desk.key(Tab), PASS);
        assert_eq!(desk.text(), "say hello\t");
    }

    // test_backspace_long_after_an_accept_or_in_ghost_text_deletes_one_character
    fn backspace_long_after_an_accept_or_in_ghost_text_deletes_one_character(desk) {
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.write("say hel", true);
        desk.settle(1000);
        desk.key(Tab);
        desk.settle(2000);
        assert_eq!(desk.key(Backspace), PASS);
        assert_eq!(desk.text(), "say hell");
        desk.engine(|e| e.set_mode(Mode::GhostText));
        desk.key(Enter);
        desk.write("say hel", true);
        desk.settle(1000);
        desk.key(Tab);
        assert_eq!(desk.key(Backspace), PASS);
        assert_eq!(desk.text(), "say hell\nsay hell");
    }

    // test_tab_only_passes_tab_when_nothing_is_offered
    fn tab_only_passes_tab_when_nothing_is_offered(desk) {
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.write("say goo", true);
        desk.settle(1000);
        assert!(!desk.offering());
        assert_eq!(desk.key(Tab), PASS);
        assert_eq!(desk.text(), "say goo\t");
    }

    // test_tab_only_drops_a_waiting_suggestion_at_any_other_key[backspace]
    fn tab_only_drops_a_waiting_suggestion_at_backspace(desk) {
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.write("say hel", true);
        desk.settle(1000);
        desk.key(Backspace);
        assert_eq!(desk.text(), "say he");
        assert!(!desk.offering());
    }

    // ... [other]
    fn tab_only_drops_a_waiting_suggestion_at_a_cursor_key(desk) {
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.write("say hel", true);
        desk.settle(1000);
        desk.key(Other);
        assert_eq!(desk.text(), "say hel");
        assert!(!desk.offering());
    }

    // ... [enter]
    fn tab_only_drops_a_waiting_suggestion_at_enter(desk) {
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.write("say hel", true);
        desk.settle(1000);
        desk.key(Enter);
        assert_eq!(desk.text(), "say hel\n");
        assert!(!desk.offering());
    }

    // test_tab_only_drops_a_waiting_suggestion_when_a_letter_is_typed
    fn tab_only_drops_a_waiting_suggestion_when_a_letter_is_typed(desk) {
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.write("say hel", true);
        desk.settle(1000);
        desk.write("p", true);
        assert_eq!(desk.text(), "say help");
        assert!(!desk.offering());
    }

    // test_tab_only_still_fixes_and_guards
    fn tab_only_still_fixes_and_guards(desk) {
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.write("say thw ", true);
        desk.settle(1000);
        assert_eq!(desk.text(), "say the ");
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Enter), SWALLOW);
    }

    // test_changing_mode_removes_a_suggestion_on_screen
    fn changing_mode_removes_a_suggestion_on_screen(desk) {
        desk.write("say hel", true);
        desk.settle(1000);
        assert_eq!(desk.selected(), "lo");
        desk.engine(|e| e.set_mode(Mode::TabOnly));
        desk.settle(0);
        assert_eq!(desk.text(), "say hel");
        assert_eq!(desk.engine(|e| e.mode()), Mode::TabOnly);
        // it waits for Tab instead
        assert!(desk.offering());
        assert_eq!(desk.key(Tab), SWALLOW);
        assert_eq!(desk.text(), "say hello");
    }

    // test_turning_the_keyboard_off_lets_go_of_a_held_message
    fn turning_the_keyboard_off_lets_go_of_a_held_message(desk) {
        desk.write("my pin is 4821", true);
        assert_eq!(desk.key(Enter), SWALLOW);
        assert!(desk.holding());
        desk.engine(|e| e.set_mode(Mode::Off));
        desk.engine(|e| e.set_mode(Mode::GhostText));
        assert!(!desk.holding());
    }

    // test_enter_removes_a_shown_suggestion_first
    fn enter_removes_a_shown_suggestion_first(desk) {
        desk.write("say hel", true);
        desk.settle(1000);
        desk.key(Enter);
        assert_eq!(desk.text(), "say hel\n");
    }

    // test_long_lines_keep_working_past_the_window
    fn long_lines_keep_working_past_the_window(desk) {
        desk.write(&format!("{}hel", "word ".repeat(30)), true);
        desk.settle(1000);
        assert!(desk.text().ends_with("hello"));
    }

    // test_lines_longer_than_the_memory_keep_their_end
    fn lines_longer_than_the_memory_keep_their_end(desk) {
        desk.write(&format!("{}hel", "word ".repeat(120)), true);
        desk.settle(1000);
        assert!(desk.text().ends_with("hello"));
    }

    // test_backspace_on_a_suggestion_keeps_the_line_the_keyboard_knows
    fn backspace_on_a_suggestion_keeps_the_line_the_keyboard_knows(desk) {
        desk.write("say hel", true);
        desk.settle(1000);
        // removes the suggestion
        desk.key(Backspace);
        // nothing was deleted from the line, so the same suggestion comes back
        desk.settle(1000);
        assert_eq!(desk.text(), "say hello");
        assert!(desk.showing());
    }

    // test_a_cursor_key_removes_a_shown_suggestion
    fn a_cursor_key_removes_a_shown_suggestion(desk) {
        desk.write("say hel", true);
        desk.settle(1000);
        desk.key(Other);
        assert_eq!(desk.text(), "say hel");
    }

    // test_a_slip_is_fixed_when_its_word_ends
    fn a_slip_is_fixed_when_its_word_ends(desk) {
        desk.write("say teh ", true);
        assert_eq!(desk.text(), "say the ");
    }

    // test_a_fix_keeps_the_typed_capitals
    fn a_fix_keeps_the_typed_capitals(desk) {
        desk.write("Teh ", true);
        assert_eq!(desk.text(), "The ");
        desk.key(Enter);
        desk.write("TEH ", true);
        assert!(desk.text().ends_with("\nTHE "));
    }

    // test_listed_words_and_words_with_other_characters_are_left_alone
    fn listed_words_and_words_with_other_characters_are_left_alone(desk) {
        desk.write("say ten tea teh's teh. ", true);
        assert_eq!(desk.text(), "say ten tea teh's teh. ");
    }

    // test_a_key_before_the_fix_is_decided_stops_it
    fn a_key_before_the_fix_is_decided_stops_it(desk) {
        desk.write("say teh x", false);
        desk.settle(1000);
        assert!(desk.text().starts_with("say teh x"));
    }

    // test_after_a_fix_the_keyboard_reads_the_fixed_word
    fn after_a_fix_the_keyboard_reads_the_fixed_word(desk) {
        desk.write("say teh ", true);
        desk.key(Backspace);
        desk.settle(1000);
        let letters = desk.engine(|e| e.light());
        // the scripted model expects a space after "the", an "e" after "teh"
        assert!(letters[usize::from(b'e' - b'a')] < 0.01);
    }

    // test_the_backlight_names_the_likeliest_letters_first
    fn the_backlight_names_the_likeliest_letters_first(desk) {
        // nothing read yet
        assert!(desk.engine(|e| e.light_top()).is_empty());
        desk.write("say t", true);
        desk.settle(1000);
        let top = desk.engine(|e| e.light_top());
        assert_eq!(top.len(), 3);
        assert_eq!(char::from(b'a' + top[0].0), 'h');
        assert!(top[0].1 > 0.8 && 0.8 > top[1].1 && top[1].1 >= top[2].1, "{top:?}");
    }
}

hostile_cases! {
    // test_enter_holds_what_the_classifier_scores_high
    fn enter_holds_what_the_classifier_scores_high(desk) {
        desk.write("see you soon", true);
        assert_eq!(desk.key(Enter), SWALLOW);
        assert!(desk.holding());
    }

    // test_the_classifier_reads_the_whole_message_across_a_cursor_key
    fn the_classifier_reads_the_whole_message_across_a_cursor_key(desk) {
        desk.write("see", true);
        desk.key(Other);
        desk.write("you soon", true);
        assert_eq!(desk.key(Enter), SWALLOW);
    }
}
