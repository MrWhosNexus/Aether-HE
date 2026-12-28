#include "words.h"

#include <string.h>

#include "rules.h"

#define SYMBOLS (KB_WORD_LETTERS + 1)  // the letters, then the end of a stem
#define END KB_WORD_LETTERS
#define START KB_WORD_LETTERS          // the letter "before" a stem's first letter
#define MAX_CODE 15
#define MAX_ENDINGS 16                 // the flags are 16 bits
#define MAX_FLAG_VALUES 255

// A canonical Huffman table: how many codes there are of each length, and the symbols in code order.
typedef struct {
    uint8_t count[MAX_CODE + 1];
    const uint8_t *symbols;
} table_t;

static table_t shared_table, flag_table, letter_tables[KB_LETTER_TABLES];
static uint8_t shared_symbols[KB_MAX_SHARED + 1], letter_symbols[KB_LETTER_TABLES][SYMBOLS];
static uint8_t flag_symbols[MAX_FLAG_VALUES];

static const char *endings[MAX_ENDINGS];
static uint8_t ending_length[MAX_ENDINGS], ending_count;
static const uint8_t *flag_values;  // 16 bits each, little-endian
static const uint8_t *block_index;  // 3 bytes each: the bit where a block starts
static const uint8_t *stream;
static uint16_t stems, blocks;
static uint8_t block_size;

static uint8_t nibble(const uint8_t *lengths, uint16_t i) {
    return i & 1 ? lengths[i >> 1] & 15 : lengths[i >> 1] >> 4;
}

// Fill `table` from the `size` code lengths that start at nibble `from`; its symbols go to `out`.
static void build(table_t *table, uint8_t *out, const uint8_t *lengths, uint16_t from, uint16_t size) {
    uint16_t placed = 0;
    memset(table->count, 0, sizeof table->count);
    table->symbols = out;
    for (uint8_t length = 1; length <= MAX_CODE; length++) {
        for (uint16_t i = 0; i < size; i++) {
            if (nibble(lengths, from + i) != length) continue;
            out[placed++] = (uint8_t)i;
            table->count[length]++;
        }
    }
}

static uint8_t bit(uint32_t at) {
    return stream[at >> 3] >> (7 - (at & 7)) & 1;
}

static uint8_t decode(const table_t *table, uint32_t *at) {
    uint16_t code = 0, first = 0, index = 0;
    for (uint8_t length = 1; length <= MAX_CODE; length++) {
        code |= bit((*at)++);
        uint8_t count = table->count[length];
        if (code - first < count) return table->symbols[index + code - first];
        index += count;
        first = (first + count) << 1;
        code <<= 1;
    }
    return 0;  // not reached in a list the packer wrote
}

bool kb_words_open(const uint8_t *packed) {
    if (memcmp(packed, "MKW1", 4)) return false;
    stems = packed[4] | packed[5] << 8;
    blocks = packed[6] | packed[7] << 8;
    block_size = packed[8];
    ending_count = packed[9];
    if (!stems || !blocks || !block_size || ending_count > MAX_ENDINGS) return false;
    const uint8_t *at = packed + 10;
    for (uint8_t i = 0; i < ending_count; i++) {
        endings[i] = (const char *)at;
        ending_length[i] = (uint8_t)strlen(endings[i]);
        at += ending_length[i] + 1;
    }
    uint8_t flag_count = *at++;
    flag_values = at;
    const uint8_t *lengths = at + 2 * flag_count;
    uint16_t from = 0;
    build(&shared_table, shared_symbols, lengths, from, KB_MAX_SHARED + 1);
    from += KB_MAX_SHARED + 1;
    for (uint8_t t = 0; t < KB_LETTER_TABLES; t++, from += SYMBOLS) {
        build(&letter_tables[t], letter_symbols[t], lengths, from, SYMBOLS);
    }
    build(&flag_table, flag_symbols, lengths, from, flag_count);
    from += flag_count;
    block_index = lengths + (from + 1) / 2;
    stream = block_index + 3 * blocks;
    return true;
}

static uint8_t symbol_of(char c) {
    return c == '\'' ? KB_WORD_LETTERS - 1 : (uint8_t)(c - 'a');
}

static char char_of(uint8_t symbol) {
    return symbol == KB_WORD_LETTERS - 1 ? '\'' : (char)('a' + symbol);
}

// Read the stem at bit *at into `word`, which holds the stem before it unless `first`; return its length, leave
// its ending flags in *flags and *at at the next stem.
static uint8_t read_stem(uint32_t *at, bool first, char *word, uint16_t *flags) {
    uint8_t length = first ? 0 : decode(&shared_table, at);
    uint8_t before = length ? symbol_of(word[length - 1]) : START;
    for (uint8_t written = 0;; written++) {
        uint8_t symbol = decode(&letter_tables[before + (written ? SYMBOLS : 0)], at);
        if (symbol == END) break;
        if (length < KB_MAX_WORD) word[length++] = char_of(symbol);
        before = symbol;
    }
    uint8_t which = decode(&flag_table, at);
    *flags = flag_values[2 * which] | flag_values[2 * which + 1] << 8;
    return length;
}

static uint32_t block_start(uint16_t block) {
    const uint8_t *p = block_index + 3 * block;
    return p[0] | p[1] << 8 | (uint32_t)p[2] << 16;
}

static uint8_t stems_in(uint16_t block) {
    uint16_t left = stems - block * block_size;
    return left < block_size ? (uint8_t)left : block_size;
}

static int compare(const char *a, uint8_t a_length, const char *b, uint8_t b_length) {
    int order = memcmp(a, b, a_length < b_length ? a_length : b_length);
    return order ? order : (int)a_length - (int)b_length;
}

// Whether `stem` is stored as a stem, with its ending flags.
static bool find_stem(const char *stem, uint8_t length, uint16_t *flags) {
    char word[KB_MAX_WORD];
    uint16_t low = 0, high = blocks - 1;
    while (low < high) {  // the last block whose first stem is not after `stem`
        uint16_t middle = (low + high + 1) / 2;
        uint32_t at = block_start(middle);
        uint8_t got = read_stem(&at, true, word, flags);
        if (compare(word, got, stem, length) <= 0) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    uint32_t at = block_start(low);
    for (uint8_t i = 0, n = stems_in(low); i < n; i++) {
        uint8_t got = read_stem(&at, i == 0, word, flags);
        int order = compare(word, got, stem, length);
        if (order >= 0) return order == 0;
    }
    return false;
}

bool kb_words_has(const char *word, uint8_t length) {
    uint16_t flags;
    if (length == 0 || length > KB_MAX_WORD) return false;
    if (find_stem(word, length, &flags)) return true;
    for (uint8_t i = 0; i < ending_count; i++) {
        uint8_t size = ending_length[i];
        if (length <= size || memcmp(word + length - size, endings[i], size)) continue;
        if (find_stem(word, length - size, &flags) && (flags >> i & 1)) return true;
    }
    return false;
}

// The first letter of a block's first stem.
static char block_letter(uint16_t block) {
    uint32_t at = block_start(block);
    return char_of(decode(&letter_tables[START], &at));
}

// The first block whose first stem starts with a letter after `letter` (or `blocks`).
static uint16_t first_block_after(char letter) {
    uint16_t low = 0, high = blocks;
    while (low < high) {
        uint16_t middle = (low + high) / 2;
        if (block_letter(middle) > letter) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    return low;
}

void kb_words_span(char letter, uint16_t *from, uint16_t *to) {
    uint16_t starts = first_block_after((char)(letter - 1));  // the block before may hold its first words
    *from = starts ? starts - 1 : 0;
    *to = first_block_after(letter);
}

void kb_words_read_block(uint16_t block, kb_word_visit_t visit) {
    char word[KB_MAX_WORD];
    uint16_t flags;
    uint32_t at = block_start(block);
    for (uint8_t i = 0, n = stems_in(block); i < n; i++) {
        uint8_t length = read_stem(&at, i == 0, word, &flags);
        visit(word, length);
        for (uint8_t e = 0; e < ending_count; e++) {
            if (!(flags >> e & 1)) continue;
            uint8_t size = ending_length[e];
            memcpy(word + length, endings[e], size);  // past the stem, which the next stem may share
            visit(word, length + size);
        }
    }
}
