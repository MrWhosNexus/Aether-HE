"""Writes words.bin, the small word list of upstream's tests/test_keyboard.py (WORDS), packed by our copy of the
packer (third_party/makes_sense/packed/packed_words.py). Run: python -I make_words.py  (no other input; the bytes
are checked in, and tests/words.rs checks they are what this writes)."""

import importlib.util
import pathlib

HERE = pathlib.Path(__file__).resolve().parent
PACKER = HERE.parents[3] / "third_party" / "makes_sense" / "packed" / "packed_words.py"

WORDS = ["say", "hello", "see", "you", "soon", "my", "pin", "is", "word", "the", "ten", "tea", "done", "hi"]

spec = importlib.util.spec_from_file_location("packed_words", PACKER)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
(HERE / "words.bin").write_bytes(module.pack(WORDS))
