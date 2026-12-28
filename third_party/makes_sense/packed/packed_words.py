"""Packs the keyboard's word list for the makes-sense core (third_party/makes_sense/keyboard/words.c reads it in place).

Copied from makes_sense/student/packed_words.py of https://github.com/narasim-teja/halo at commit
197ccdf4cb75ca472892194ec503da7a52685701 (Copyright (c) 2026 White Circle, PBC; Halo License, see
third_party/makes_sense/LICENSE). It is Python that must not be imported from the untrusted upstream folder, so the
format code is kept here. Changes from upstream, and only these:
  * the docstring and the command line `main` are dropped (the word list is packed with the copy of the packer here and the packed result is committed);
  * `one_edit` is copied in from makes_sense/student/edits.py (the only thing of that module `pack` uses), so no
    `makes_sense` package is needed.
The packing code itself is unchanged.

Each word is stored once as a stem with a flag for each of ENDINGS it also takes, stems sorted and front-coded, each
letter Huffman-coded given the letter before it. Stems come in blocks of BLOCK, so a lookup is a binary search over
the block index and a scan of one block.
"""

from __future__ import annotations

import heapq
import re
import struct
from collections import Counter
from collections.abc import Iterable, Sequence


def one_edit(word: str, letters: str = "abcdefghijklmnopqrstuvwxyz'") -> set[str]:
    """Every string one deletion, swap of neighbours, substitution or insertion away from `word`."""
    cuts = [(word[:i], word[i:]) for i in range(len(word) + 1)]
    return (
        {a + b[1:] for a, b in cuts if b}
        | {a + b[1] + b[0] + b[2:] for a, b in cuts if len(b) > 1}
        | {a + c + b[1:] for a, b in cuts if b for c in letters}
        | {a + c + b for a, b in cuts for c in letters}
    ) - {word}


ENDINGS = ("'s", "s", "es", "ed", "d", "ing", "ly", "er", "est")
MIN_STEM = 2  # a stem takes endings only from this many letters, so "a" + "s" never turns "as" into a flag
BLOCK = 64
MAX_SHARED = 15
MAX_WORD = 24  # the longest word the firmware reads
MAX_CANDIDATES = 32  # the most listed words one edit from a typed word the firmware weighs at once
ALPHABET = "abcdefghijklmnopqrstuvwxyz'"
END = len(ALPHABET)  # the symbol that ends a stem's letters
START = len(ALPHABET)  # the letter "before" a stem's first letter
LETTER_TABLES = 2 * (len(ALPHABET) + 1)  # by the letter before, for the first letter written and for the rest
_LISTABLE = re.compile(r"[a-z][a-z']*")


def stems_of(words: Iterable[str]) -> dict[str, int]:
    """Each stem, sorted, with a bit per ending (as ENDINGS orders them) for each stem + ending also listed.

    Shorter words are settled first, so a word hangs off a stem only if that stem is itself stored.
    """
    flags: dict[str, int] = {}
    for word in sorted(set(words), key=lambda w: (len(w), w)):
        for bit, ending in enumerate(ENDINGS):
            stem = word[: -len(ending)]
            if word.endswith(ending) and len(stem) >= MIN_STEM and stem in flags:
                flags[stem] |= 1 << bit
                break
        else:
            flags[word] = 0
    return dict(sorted(flags.items()))


def most_candidates(words: Iterable[str]) -> int:
    """The most listed words one edit from any unlisted all-letter word that share its first letter: how many
    candidates the firmware may have to weigh for one typed word."""
    listed = set(words)
    counts: Counter = Counter()
    for word in listed:
        counts.update(s for s in one_edit(word) if s[:1] == word[:1] and s.isalpha() and s not in listed)
    return max(counts.values(), default=0)


def _code_lengths(counts: Counter, size: int) -> list[int]:
    """Huffman code lengths for symbols 0..size-1; 0 for a symbol never used."""
    lengths = [0] * size
    heap = [(count, symbol, [symbol]) for symbol, count in sorted(counts.items())]
    if len(heap) == 1:
        lengths[heap[0][1]] = 1
    heapq.heapify(heap)
    while len(heap) > 1:
        a, b = heapq.heappop(heap), heapq.heappop(heap)
        for symbol in a[2] + b[2]:
            lengths[symbol] += 1
        heapq.heappush(heap, (a[0] + b[0], min(a[1], b[1]), a[2] + b[2]))
    return lengths


def _codes(lengths: Sequence[int]) -> dict[int, tuple[int, int]]:
    """Canonical codes: shorter codes first, and symbols in order within a length; symbol -> (code, length)."""
    table, code, previous = {}, 0, 0
    for length, symbol in sorted((n, s) for s, n in enumerate(lengths) if n):
        code <<= length - previous
        table[symbol] = (code, length)
        code, previous = code + 1, length
    return table


class _Bits:
    """Bits written most significant first."""

    def __init__(self) -> None:
        self.data = bytearray()
        self.count = 0

    def put(self, code: int, length: int) -> None:
        for shift in range(length - 1, -1, -1):
            if self.count % 8 == 0:
                self.data.append(0)
            self.data[-1] |= (code >> shift & 1) << (7 - self.count % 8)
            self.count += 1


def _shared(a: str, b: str) -> int:
    n = 0
    while n < min(len(a), len(b), MAX_SHARED) and a[n] == b[n]:
        n += 1
    return n


def _letters(stem: str, shared: int) -> list[tuple[int, int]]:
    """(table, symbol) for each letter written of `stem` after `shared` kept ones, and the end."""
    out = []
    before = ALPHABET.index(stem[shared - 1]) if shared else START
    for i, char in enumerate(stem[shared:] + "\0"):
        symbol = END if char == "\0" else ALPHABET.index(char)
        out.append((before + (0 if i == 0 else len(ALPHABET) + 1), symbol))
        before = symbol
    return out


def pack(words: Sequence[str]) -> bytes:
    """The packed list. Raises ValueError for a word the firmware cannot read or a list with too many candidates
    for one typed word."""
    bad = [w for w in words if not _LISTABLE.fullmatch(w) or len(w) > MAX_WORD]
    if bad:
        raise ValueError(
            f"not lower-case letters and apostrophes starting with a letter, or over {MAX_WORD}: {bad[:5]}"
        )
    most = most_candidates(words)
    if most > MAX_CANDIDATES:
        raise ValueError(f"a typed word can have {most} candidates; the firmware weighs at most {MAX_CANDIDATES}")
    stems = stems_of(words)
    order = list(stems)
    shared = [0 if i % BLOCK == 0 else _shared(order[i - 1], stem) for i, stem in enumerate(order)]
    flag_values = sorted(set(stems.values()))

    shared_counts = Counter(n for i, n in enumerate(shared) if i % BLOCK)
    flag_counts = Counter(flag_values.index(stems[stem]) for stem in order)
    letter_counts = [Counter() for _ in range(LETTER_TABLES)]
    for stem, n in zip(order, shared, strict=True):
        for table, symbol in _letters(stem, n):
            letter_counts[table][symbol] += 1
    shared_lengths = _code_lengths(shared_counts, MAX_SHARED + 1)
    letter_lengths = [_code_lengths(counts, END + 1) for counts in letter_counts]
    flag_lengths = _code_lengths(flag_counts, len(flag_values))
    shared_codes, flag_codes = _codes(shared_lengths), _codes(flag_lengths)
    letter_codes = [_codes(lengths) for lengths in letter_lengths]

    bits, starts = _Bits(), []
    for i, (stem, n) in enumerate(zip(order, shared, strict=True)):
        if i % BLOCK == 0:
            starts.append(bits.count)
        else:
            bits.put(*shared_codes[n])
        for table, symbol in _letters(stem, n):
            bits.put(*letter_codes[table][symbol])
        bits.put(*flag_codes[flag_values.index(stems[stem])])

    lengths = shared_lengths + [n for table in letter_lengths for n in table] + flag_lengths
    if max(lengths) > 15:
        raise ValueError("a code is longer than 15 bits")
    lengths += [0] * (len(lengths) % 2)
    endings = b"".join(e.encode() + b"\0" for e in ENDINGS)
    return b"".join(
        [
            b"MKW1",
            struct.pack("<HHBB", len(order), len(starts), BLOCK, len(ENDINGS)),
            endings,
            struct.pack(f"<B{len(flag_values)}H", len(flag_values), *flag_values),
            bytes(a << 4 | b for a, b in zip(lengths[::2], lengths[1::2], strict=True)),
            b"".join(start.to_bytes(3, "little") for start in starts),
            bytes(bits.data),
        ]
    )
