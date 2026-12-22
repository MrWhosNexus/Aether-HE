// For tests on a computer, not part of the firmware: a stand-in for the model engine with scripted answers, so
// tests can check what the keyboard does with an answer, not what a trained model would answer. After the text
// read so far, the likeliest next symbol is:
//
//   "hel" -> l, "hell" -> o, "hello" -> end of text  (so "say hel" is completed to "say hello")
//   "t" -> h, "th" -> e, "the" -> space              (so "the" is far likelier than any slip of it)
//   anything else -> e, at 0.6
//
// and every other symbol has probability 0.001.
#include <math.h>
#include <string.h>

#include "model.h"
#include "symbols.h"

static uint8_t read[MS_CONTEXT];
static uint8_t length;

bool ms_open(const uint8_t *packed) {
    (void)packed;
    length = 0;
    return true;
}

uint8_t ms_length(void) {
    return length;
}

void ms_truncate(uint8_t keep) {
    if (keep < length) length = keep;
}

static uint8_t letter(char c) {
    return KB_FIRST_LETTER + (c - 'a');
}

// Whether the symbols read end with `word`, read as letters.
static bool ends_with(const char *word) {
    uint8_t n = (uint8_t)strlen(word);
    if (n > length) return false;
    for (uint8_t i = 0; i < n; i++) {
        if (read[length - n + i] != letter(word[i])) return false;
    }
    return true;
}

void ms_step(uint8_t symbol, float next[MS_SYMBOLS]) {
    read[length++] = symbol;
    for (uint8_t s = 0; s < MS_SYMBOLS; s++) next[s] = logf(0.001f);
    if (ends_with("hello")) {
        next[KB_EOS] = logf(0.99f);
    } else if (ends_with("hell")) {
        next[letter('o')] = logf(0.98f);
    } else if (ends_with("hel")) {
        next[letter('l')] = logf(0.98f);
    } else if (ends_with("the")) {
        next[KB_SYMBOL_OF[0]] = logf(0.9f);
    } else if (ends_with("th")) {
        next[letter('e')] = logf(0.9f);
    } else if (ends_with("t")) {
        next[letter('h')] = logf(0.9f);
    } else {
        next[letter('e')] = logf(0.6f);
    }
}
