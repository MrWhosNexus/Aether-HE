// The keyboard's guard at Enter: the secret scanner (secrets.h) beside the hashed abuse classifier that
// makes_sense/student/hashed_guard.py trains and packs, read in place from flash.
#pragma once
#include <stdbool.h>
#include <stdint.h>

// Point the guard at a packed classifier. False if the bytes are not one this build can read.
bool kb_guard_open(const uint8_t *packed);

// Call `visit` with the bucket of every feature occurrence in `text`, as hashed_guard.features orders them: its
// words, then its character grams.
typedef void (*kb_feature_visit_t)(uint16_t bucket);
void kb_guard_features(const char *text, uint16_t length, kb_feature_visit_t visit);

// The classifier's hold probability for `text` (hashed_guard.hold_score).
float kb_guard_score(const char *text, uint16_t length);

// Whether a score from kb_guard_score reaches the packed threshold.
bool kb_guard_abusive(float score);

// Whether to hold `text` at Enter: the scanner finds a secret in it, or the score reaches the packed threshold.
bool kb_guard_holds(const char *text, uint16_t length);
