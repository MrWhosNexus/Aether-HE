// The keyboard's word list, read in place from the packed bytes makes_sense/student/packed_words.py writes.
// Nothing is unpacked but the small code tables.
#pragma once
#include <stdbool.h>
#include <stdint.h>

// Point the reader at a packed list. False if the bytes are not one this build can read.
bool kb_words_open(const uint8_t *packed);

// Whether `word` (lower-case letters and apostrophes, `length` of them) is listed.
bool kb_words_has(const char *word, uint8_t length);

// The blocks of the list that hold every word starting with `letter`, from *from up to, not including, *to.
// Words starting with other letters may be in them too.
void kb_words_span(char letter, uint16_t *from, uint16_t *to);

// Call `visit` with every listed word of one block, each stem before the words its endings make. `word` is not
// terminated and is overwritten after the call returns.
typedef void (*kb_word_visit_t)(const char *word, uint8_t length);
void kb_words_read_block(uint16_t block, kb_word_visit_t visit);
