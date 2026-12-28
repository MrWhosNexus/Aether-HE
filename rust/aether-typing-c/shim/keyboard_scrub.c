// The vendored keyboard.c, unmodified, with one addition in the same translation unit so it can reach the statics:
// erasing text the keyboard has forgotten. upstream only resets lengths. Nothing here queues output.
#include "keyboard.c"

// Zero every text buffer past what is still in use. Live text, a fix or suggestion in hand and queued output stay.
void kb_scrub(void) {
    memset(line + line_length, 0, sizeof line - line_length);
    memset(text + text_length, 0, sizeof text - text_length);
    memset(message + message_length, 0, sizeof message - message_length);
    bool fixing = job == FIXING, looking = job == LISTING || job == ROLLING;
    if (!fixing) {
        memset(typed, 0, sizeof typed);
        memset(option_logp, 0, sizeof option_logp);
        memset(order, 0, sizeof order);
    }
    if (!fixing && !looking) {
        memset(options, 0, sizeof options);
        memset(option_length, 0, sizeof option_length);
    }
    if (!looking) memset(word, 0, sizeof word);
    if (job != ROLLING) memset(draft, 0, sizeof draft);
    if (!looking && job != SHOWN && job != WAITING) memset(best, 0, sizeof best);
    if (!fixing && job != ROLLING) memset(ahead, 0, sizeof ahead);
    if (!have_next) memset(next, 0, sizeof next);
    for (uint8_t i = output_count; i < OUTPUTS; i++) memset(&outputs[(output_head + i) % OUTPUTS], 0, sizeof *outputs);
}

static bool holds(const char *in, size_t size, const uint8_t *needle, size_t length) {
    for (size_t at = 0; length && at + length <= size; at++) {
        if (!memcmp(in + at, needle, length)) return true;
    }
    return false;
}

// For tests: whether any text buffer, live or not, holds `needle`.
bool kb_residue(const uint8_t *needle, size_t length) {
#define IN(buffer) holds((const char *)(buffer), sizeof(buffer), needle, length)
    return IN(line) || IN(text) || IN(message) || IN(typed) || IN(options) || IN(word) || IN(draft) || IN(best) ||
           IN(outputs);
#undef IN
}
