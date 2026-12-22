// The vendored model.c, unmodified, with the erasing of what it computed from text that has been forgotten.
// ms_step is renamed so the one added here can note that the working memory holds something.
#include <string.h>

#define ms_step ms_step_vendored
#include "model.c"
#undef ms_step

static bool used;

void ms_step(uint8_t symbol, float next[MS_SYMBOLS]) {
    used = true;
    ms_step_vendored(symbol, next);
}

// Zero the keys and values past the symbols still held. With none held, first run one fixed symbol: the working
// memory inside ms_step (not reachable from here) then holds that symbol's numbers, not the last typed one's.
void ms_scrub(void) {
    if (!length && used) {
        float unused[MS_SYMBOLS];
        ms_step_vendored(0, unused);
        length = 0;
        used = false;
    }
    for (uint8_t l = 0; l < MS_MAX_LAYERS; l++) {
        memset(keys[l][length], 0, (size_t)(MS_CONTEXT - length) * sizeof keys[l][0]);
        memset(values[l][length], 0, (size_t)(MS_CONTEXT - length) * sizeof values[l][0]);
        memset(&key_scale[l][length], 0, (size_t)(MS_CONTEXT - length) * sizeof(float));
        memset(&value_scale[l][length], 0, (size_t)(MS_CONTEXT - length) * sizeof(float));
    }
}

// For tests: whether no key or value of any position is set.
bool ms_scrubbed(void) {
    for (uint8_t l = 0; l < MS_MAX_LAYERS; l++) {
        for (uint8_t t = 0; t < MS_CONTEXT; t++) {
            for (uint8_t i = 0; i < MS_MAX_WIDTH; i++) {
                if (keys[l][t][i] || values[l][t][i]) return false;
            }
        }
    }
    return true;
}
