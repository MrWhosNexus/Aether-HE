// The secret scanner of makes_sense/eval/secrets.py in C, verdict for verdict: card numbers that pass the Luhn
// checksum, well-known API key and token formats, SSN-shaped numbers, and a password, PIN or security code given
// after its name. It reads the raw typed characters (ASCII), never the model's symbols.
#pragma once
#include <stdbool.h>
#include <stdint.h>

bool kb_has_secret(const char *text, uint16_t length);
