#include "secrets.h"

#include <stddef.h>
#include <string.h>

// Each test below is one of secrets.py's patterns, written out as the match Python's regex engine finds.

static bool is_digit(char c) {
    return c >= '0' && c <= '9';
}

static bool is_upper(char c) {
    return c >= 'A' && c <= 'Z';
}

static bool is_alnum(char c) {
    return is_digit(c) || is_upper(c) || (c >= 'a' && c <= 'z');
}

static bool is_word(char c) {  // \w
    return is_alnum(c) || c == '_';
}

static bool is_space(char c) {  // \s, as Python reads it on ASCII
    return c == ' ' || (c >= '\t' && c <= '\r') || (c >= 0x1c && c <= 0x1f);
}

static bool one_of(char c, const char *set) {
    return c && strchr(set, c);
}

static char lower(char c) {
    return is_upper(c) ? (char)(c - 'A' + 'a') : c;
}

// Whether `text` at `at` reads `word`, letter case ignored when `fold`.
static bool reads(const char *text, uint16_t length, uint16_t at, const char *word, bool fold) {
    for (uint16_t i = 0; word[i]; i++, at++) {
        if (at >= length || (fold ? lower(text[at]) : text[at]) != word[i]) return false;
    }
    return true;
}

// How many characters from `at` on pass `test`.
static uint16_t run(const char *text, uint16_t length, uint16_t at, bool (*test)(char)) {
    uint16_t n = 0;
    while (at + n < length && test(text[at + n])) n++;
    return n;
}

// _CARD, (?:\d[ -]?){12,18}\d(?!\d) from `at` with `count` repeats matched: where the match ends, or -1. Greedy
// as Python's engine is: another repeat (with its separator, then without) before the closing digit.
static int32_t card_end(const char *text, uint16_t length, uint16_t at, uint8_t count) {
    if (count < 18 && at < length && is_digit(text[at])) {
        if (at + 1 < length && (text[at + 1] == ' ' || text[at + 1] == '-')) {
            int32_t end = card_end(text, length, at + 2, count + 1);
            if (end >= 0) return end;
        }
        int32_t end = card_end(text, length, at + 1, count + 1);
        if (end >= 0) return end;
    }
    if (count >= 12 && at < length && is_digit(text[at]) && !(at + 1 < length && is_digit(text[at + 1]))) {
        return at + 1;
    }
    return -1;
}

static bool luhn(const char *text, uint16_t from, uint16_t to) {
    uint16_t total = 0, i = 0;
    for (uint16_t at = to; at-- > from;) {
        if (!is_digit(text[at])) continue;
        uint8_t d = (uint8_t)(text[at] - '0');
        total += i++ % 2 == 0 ? d : (d > 4 ? d * 2 - 9 : d * 2);
    }
    return total % 10 == 0;
}

// Every card-shaped match, left to right and not overlapping, as re.finditer finds them; true when one passes
// the checksum (it always holds 13 to 19 digits).
static bool has_card(const char *text, uint16_t length) {
    uint16_t at = 0;
    while (at < length) {
        if (at == 0 || !is_digit(text[at - 1])) {
            int32_t end = card_end(text, length, at, 0);
            if (end >= 0) {
                if (luhn(text, at, (uint16_t)end)) return true;
                at = (uint16_t)end;
                continue;
            }
        }
        at++;
    }
    return false;
}

static bool is_key_char(char c) {  // [A-Za-z0-9_-]
    return is_word(c) || c == '-';
}

static bool is_akia_char(char c) {  // [0-9A-Z]
    return is_digit(c) || is_upper(c);
}

static bool is_xox_char(char c) {  // [A-Za-z0-9-]
    return is_alnum(c) || c == '-';
}

// _KEYS at `at`, which starts a word.
static bool key_at(const char *text, uint16_t length, uint16_t at) {
    if (reads(text, length, at, "sk-", false)) return run(text, length, at + 3, is_key_char) >= 16;
    if (reads(text, length, at, "AKIA", false)) return run(text, length, at + 4, is_akia_char) >= 16;
    if (reads(text, length, at, "gh", false) && at + 3 < length && one_of(text[at + 2], "pousr") &&
        text[at + 3] == '_') {
        return run(text, length, at + 4, is_alnum) >= 30;
    }
    if (reads(text, length, at, "xox", false) && at + 4 < length && one_of(text[at + 3], "abpr") &&
        text[at + 4] == '-') {
        return run(text, length, at + 5, is_xox_char) >= 10;
    }
    if (reads(text, length, at, "AIza", false)) return run(text, length, at + 4, is_key_char) >= 30;
    if (reads(text, length, at, "eyJ", false)) {
        uint16_t first = run(text, length, at + 3, is_key_char), dot = at + 3 + first;
        if (first < 10 || dot >= length || text[dot] != '.') return false;
        uint16_t second = run(text, length, dot + 1, is_key_char), end = dot + 1 + second;
        return second >= 10 && end < length && text[end] == '.';
    }
    return false;
}

static bool has_ssn(const char *text, uint16_t length, uint16_t at) {
    static const char SHAPE[] = "ddd-dd-dddd";
    if (at > 0 && is_digit(text[at - 1])) return false;
    for (uint16_t i = 0; SHAPE[i]; i++) {
        if (at + i >= length || (SHAPE[i] == 'd' ? !is_digit(text[at + i]) : text[at + i] != '-')) return false;
    }
    return at + 11 == length || !is_digit(text[at + 11]);
}

static bool not_space_or_quote(char c) {
    return !is_space(c) && c != '"' && c != '\'';
}

// The value after a name and its gap: \s*["']?, then four or more characters that are not spaces or quotes,
// one of them a digit or one of !@#$%^&*.
static bool value_at(const char *text, uint16_t length, uint16_t at) {
    at += run(text, length, at, is_space);
    if (at < length && (text[at] == '"' || text[at] == '\'')) at++;
    uint16_t size = run(text, length, at, not_space_or_quote);
    for (uint16_t i = 0; i < size; i++) {
        char c = text[at + i];
        if (is_digit(c) || one_of(c, "!@#$%^&*")) return size >= 4;
    }
    return false;
}

static bool word_at(const char *text, uint16_t length, uint16_t at, const char *word) {
    uint16_t end = at + (uint16_t)strlen(word);
    return (at == 0 || !is_word(text[at - 1])) && reads(text, length, at, word, true) &&
           (end == length || !is_word(text[end]));
}

// _NAMED with the name ending at `at`: a gap of up to 40 characters with no . : = or newline that ends in "is",
// "was", ":" or "=", or a single space, and then the value.
static bool named_value(const char *text, uint16_t length, uint16_t at) {
    for (uint16_t gap = 0;; gap++) {
        uint16_t g = at + gap;
        if (word_at(text, length, g, "is") && value_at(text, length, g + 2)) return true;
        if (word_at(text, length, g, "was") && value_at(text, length, g + 3)) return true;
        if (g < length && (text[g] == ':' || text[g] == '=') && value_at(text, length, g + 1)) return true;
        if (gap == 40 || g >= length || one_of(text[g], ".:=\n")) break;
    }
    return at < length && is_space(text[at]) && value_at(text, length, at + 1);
}

static bool has_named(const char *text, uint16_t length, uint16_t at) {
    static const char *const NAMES[] = {"password", "passcode",  "passwd",     "pin",          "cvv",
                                        "cvc",      "security code", "api key", "secret key", "access token"};
    for (uint8_t i = 0; i < sizeof NAMES / sizeof NAMES[0]; i++) {
        if (word_at(text, length, at, NAMES[i]) && named_value(text, length, at + (uint16_t)strlen(NAMES[i]))) {
            return true;
        }
    }
    return false;
}

bool kb_has_secret(const char *text, uint16_t length) {
    if (has_card(text, length)) return true;
    for (uint16_t at = 0; at < length; at++) {
        bool starts_word = at == 0 || !is_word(text[at - 1]);
        if (starts_word && key_at(text, length, at)) return true;
        if (has_ssn(text, length, at)) return true;
    }
    for (uint16_t at = 0; at < length; at++) {
        if (has_named(text, length, at)) return true;
    }
    return false;
}
