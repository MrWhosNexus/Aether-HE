#include "guard.h"

#include <math.h>
#include <string.h>

#include "secrets.h"

#define FNV_OFFSET 0x811C9DC5u
#define FNV_PRIME 0x01000193u

static uint16_t buckets;
static uint8_t gram;
static float bias, scale, hold_at;
static const int8_t *weights;
static int32_t total;  // the weights of the features counted so far

bool kb_guard_open(const uint8_t *packed) {
    if (memcmp(packed, "MKG1", 4)) return false;
    buckets = packed[4] | packed[5] << 8;
    gram = packed[6];
    if (!buckets || !gram) return false;
    memcpy(&bias, packed + 8, 4);
    memcpy(&scale, packed + 12, 4);
    memcpy(&hold_at, packed + 16, 4);
    weights = (const int8_t *)(packed + 20);
    return true;
}

static uint32_t fnv(uint32_t hash, char c) {
    return (hash ^ (uint8_t)c) * FNV_PRIME;
}

static char lower(char c) {
    return c >= 'A' && c <= 'Z' ? (char)(c - 'A' + 'a') : c;
}

static bool in_word(char c) {  // [a-z0-9'], after lower-casing
    return (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '\'';
}

void kb_guard_features(const char *text, uint16_t length, kb_feature_visit_t visit) {
    // Words: each run of word characters, hashed after the prefix "w".
    for (uint16_t at = 0; at < length;) {
        if (!in_word(lower(text[at]))) {
            at++;
            continue;
        }
        uint32_t hash = fnv(FNV_OFFSET, 'w');
        for (; at < length && in_word(lower(text[at])); at++) hash = fnv(hash, lower(text[at]));
        visit((uint16_t)(hash % buckets));
    }
    // Grams: each window of the text padded with a space at both ends, hashed after the prefix "c".
    uint32_t padded = (uint32_t)length + 2;
    for (uint32_t at = 0; at + gram <= padded; at++) {
        uint32_t hash = fnv(FNV_OFFSET, 'c');
        for (uint32_t i = at; i < at + gram; i++) {
            hash = fnv(hash, i == 0 || i == padded - 1 ? ' ' : lower(text[i - 1]));
        }
        visit((uint16_t)(hash % buckets));
    }
}

static void count(uint16_t bucket) {
    total += weights[bucket];
}

float kb_guard_score(const char *text, uint16_t length) {
    total = 0;
    kb_guard_features(text, length, count);
    float logit = bias + scale * (float)total;
    logit = logit < -60 ? -60 : logit > 60 ? 60 : logit;
    return 1 / (1 + expf(-logit));
}

bool kb_guard_abusive(float score) {
    return score >= hold_at;
}

bool kb_guard_holds(const char *text, uint16_t length) {
    return kb_has_secret(text, length) || kb_guard_abusive(kb_guard_score(text, length));
}
