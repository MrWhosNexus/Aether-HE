// The keyboard's jobs, on top of the model engine: suggest (shown as selected ghost text), fix the word just typed,
// light the likely next keys, and guard Enter. Plain C with no QMK in it, so the same code runs in the firmware and
// in tests on a computer. The decisions are makes_sense/student/predict.py's --mode lm rules.
//
// The caller (the QMK glue, or a test) reports each key and calls kb_work() between keys. A key handler says
// whether the key goes on to the computer (KB_PASS) or is taken by the keyboard (KB_SWALLOW). What the keyboard
// types itself comes out of kb_output(), in order.
//
// Ghost text: after a pause the keyboard types its suggestion and selects it (Shift+Left). Tab accepts it (one
// Right arrow); a typed key replaces it, as typing over a selection does; Backspace removes it; any other key
// removes it first. The keyboard cannot see the mouse: a click while a suggestion is shown leaves it in place.
//
// Tab-only (for terminals and other fields where typing does not replace a selection): a suggestion is worked out
// the same way but never typed until Tab asks for it; until then any other key drops it and does what it does.
// Fixing, the guard and the backlight work as in the other mode. While Tab is lit it types the suggestion, not the
// shell's completion: Tab passes to the computer only when it is dark, as it is right after an accept. A Tab typed
// without looking can type a suggestion nobody saw, so Backspace as the next key soon after takes all of it back,
// and the line is not suggested for again. Shift+Tab is never an accept.
//
// Fixing: when a space ends a word the list does not hold, the keyboard weighs the listed words one edit away;
// if one wins, it types Backspace over the word and its space, then the word it meant and the space. A key typed
// before it has decided stops it.
//
// Cursor keys and shortcuts: the keyboard cannot see where the cursor went, so it stops suggesting and fixing until
// the next space, and then reads only what is typed after it.
//
// Guard: Enter on a message the secret scanner or the abuse classifier holds is swallowed once; a second Enter
// soon after sends it anyway. The guard reads everything typed since Enter, cursor moves included, since it is still
// on screen. So it may read more than the message (text deleted after a move, or a message sent with the mouse),
// which can hold an Enter once that did not need it, but never less.
#pragma once
#include <stdbool.h>
#include <stdint.h>

#include "rules.h"

#define KB_MAX_TEXT (KB_MAX_WORD + 1)  // a fixed word and its space; a suggestion is shorter
#define KB_PAUSE_MS 350                 // how long typing stops before a suggestion is worked out
#define KB_HOLD_MS 3000                 // a second Enter within this long after a hold sends the message anyway
#define KB_UNDO_MS 1500                 // a Backspace within this long after a Tab-only accept takes it all back

typedef enum { KB_PASS, KB_SWALLOW } kb_verdict_t;

typedef enum {
    KB_OUT_TEXT,         // type `text`
    KB_OUT_SELECT_BACK,  // Shift+Left, `count` times
    KB_OUT_RIGHT,        // Right arrow once: collapse a selection at its end
    KB_OUT_BACKSPACE,    // Backspace, `count` times (once deletes a selection)
} kb_out_kind_t;

typedef struct {
    kb_out_kind_t kind;
    uint8_t count;
    char text[KB_MAX_TEXT + 1];
} kb_out_t;

// Point the keyboard at a packed model, word list and guard, in ghost-text mode. False if one cannot be read by
// this build.
bool kb_open(const uint8_t *packed_model, const uint8_t *packed_words, const uint8_t *packed_guard);

// How suggestions reach the screen (Fn + Space cycles the modes). Off, every key passes and nothing is typed.
typedef enum { KB_OFF, KB_GHOST_TEXT, KB_TAB_ONLY } kb_mode_t;
void kb_set_mode(kb_mode_t mode);
kb_mode_t kb_mode(void);
bool kb_enabled(void);  // any mode but KB_OFF

// Keys, with the time in milliseconds. `c` is the printable ASCII character the key types (Shift applied).
kb_verdict_t kb_key_char(char c, uint32_t now);
kb_verdict_t kb_key_backspace(uint32_t now);
kb_verdict_t kb_key_tab(uint32_t now);
kb_verdict_t kb_key_enter(uint32_t now);
// Enter with Cmd, Ctrl or Alt: many apps send on it, so the guard reads the message; but whether it starts a new
// line or message is unknown, so the line becomes unknown and the message stays, as after a cursor key.
kb_verdict_t kb_key_enter_modified(uint32_t now);
kb_verdict_t kb_key_other(uint32_t now);  // arrows, shortcuts, anything that moves the cursor or the text

// The keyboard typed Enter itself (a report it types out): the next line starts known.
void kb_new_line(void);

// One small piece of work (at most one model step). Call it often between keys.
void kb_work(uint32_t now);

// The next thing to type to the computer, if any.
bool kb_output(kb_out_t *out);

// The probability of each letter a to z coming next, for lighting the keys; all 0 when nothing is known.
void kb_light(float letters[26]);

// The likeliest next letters (0 for a), up to three, likeliest first, and their chances; how many there are (0
// when nothing is known).
uint8_t kb_light_top(uint8_t letter[3], float chance[3]);

// True while a message is held at Enter.
bool kb_holding(void);

// True while a suggestion is shown on screen.
bool kb_showing(void);

// True while Tab would put a suggestion on screen or accept the one shown.
bool kb_offering(void);

// Each decision as it is made, for a debug console. The keyboard's own does nothing; a build that wants the trace
// defines it. `event`, `detail`, then two numbers:
//   light        top three letters       top letter's chance %    second's %
//   suggest      the suggestion          expected keys saved x100  ms since the last key (KB_PAUSE_MS of it waiting)
//   silent       ""                      0                        ms since the last key
//   fix, keep    typed>best candidate    candidate's posterior %  ms from the space
//   hold         "secret" or "abuse"     abuse score %            line known (1) or not (0)
//   send, send-anyway  ""                abuse score %            line known (1) or not (0)
//   line-new, line-unknown, line-known  ""  characters of the message the guard reads  0
//   mode         "off", "ghost", "tab"   0                        0
void kb_trace(const char *event, const char *detail, int32_t a, int32_t b);
