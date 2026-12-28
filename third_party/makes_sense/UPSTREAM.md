# makes-sense core (vendored C)

- Upstream: https://github.com/narasim-teja/halo (directory `makes_sense/`)
- Commit: `197ccdf4cb75ca472892194ec503da7a52685701`
- Status: **unmodified** copies of the upstream files, byte for byte.

| Here | Upstream path |
|---|---|
| `engine/model.c`, `engine/model.h` | `makes_sense/firmware/engine/` |
| `keyboard/{keyboard,words,guard,secrets}.{c,h}`, `keyboard/rules.h`, `keyboard/symbols.h` | `makes_sense/firmware/keyboard/` |
| `LICENSE` (Halo License), `APACHE-2.0.txt` | repository root |

Not vendored: `desk.[ch]` (the test text field is rewritten in Rust, `rust/aether-typing-scripted/tests/common/mod.rs`), `model_check.c`, the QMK glue (`ms_qmk.c`, ported in `rust/aether-typing`), and the training code. The only things these
files include are the C standard headers and each other (`keyboard.c` finds `model.h` through `-I engine`).

## Source hashes

SHA-256 of each vendored source file as upstream's git holds it at the commit above (LF line ends; a checkout with
`core.autocrlf` has CRLF, so compare with the CRs removed). `rust/aether-typing-c/tests/vendored.rs` checks them.

| File | SHA-256 |
|---|---|
| `engine/model.c` | `44baee943dcb6faf0f256f630669372b156598508f7768dc2e75a840c8033193` |
| `engine/model.h` | `ed8c724bd31390f1846b77ad1f1893f965836e4ee5c1baa8ad5311a91e2d9e5c` |
| `keyboard/keyboard.c` | `91a0e082acf1c62500c623ccde9c90a533ed58f0b826242565642963c32dfb1e` |
| `keyboard/keyboard.h` | `f7f3de53f23d72ef765b56fe24f1fb4e4abf8cb022407ebd62df2c0b8216da34` |
| `keyboard/words.c` | `c434d3f8a147ed061a786b2adfe4db5d69355daa86235810c75fe9e7f0a128dd` |
| `keyboard/words.h` | `84fb70fa1872486ac3c0389139a573a8306d30e557ff020feb94de0455982b0b` |
| `keyboard/guard.c` | `98f56983382a6a01fd34ea3757383e8fa49d7c75b92f606df7adf80b9c9a2b5c` |
| `keyboard/guard.h` | `7af2d75bb6da94788004ea5db035f5ac03c4ffad1e08423e1b91e1687ba1a2bf` |
| `keyboard/secrets.c` | `ef6ca2d078fc30860b1fb78436039a09d1c398e651601f170faaad317323871f` |
| `keyboard/secrets.h` | `6dc20102cbda3d7bb3319abb6242c5adc78e9cdf84245546ca72e0c87e0bfcc8` |
| `keyboard/rules.h` | `0b8decfb5184ab1c146e1123553d6d2817159b2fa8b3090dce9d1380c536908b` |
| `keyboard/symbols.h` | `b39ca9cb13d7e4a21acd8237a5de8ebf7525b3c2c4b0931f4640e6ef35927a0a` |

## How it is built

`rust/aether-typing-c/build.rs` compiles these files natively. What MSVC needs is added from outside them
(`rust/aether-typing-c/shim/msvc_compat.h`, force-included). To update, replace these files from a new upstream commit,
change the commit and the hashes above, and run `cargo test -p aether-typing-c`.

The earlier WebAssembly build of the same files (`ui/runtime_src/predict/`, for the in-app Writing tab) is gone: the
tab was removed when the assist moved to a system-wide keyboard hook.

The model weights are not in this repository's source folders; see `NOTICE.md` for their license.

Also derived from upstream (not a byte copy): `packed/packed_words.py` is `makes_sense/student/packed_words.py`
at the same commit with its docstring and command line dropped and `one_edit` (from `student/edits.py`) copied in; the
packing code is unchanged. It is here so nothing imports code from the downloaded or cloned folders.

## Test file (`test/`, not in the shipped build)

- `test/fake_model.c`, SHA-256 `74fb46271943dc441709abe7ae58b74c7c52e6f6fdb272a0006b517de8045ba0` (LF line ends):
  upstream's `makes_sense/firmware/keyboard/fake_model.c` at the same commit, byte for byte. It is the scripted
  stand-in for `engine/model.c` that upstream's `tests/test_keyboard.py` uses. `rust/aether-typing-scripted` (dev only,
  nothing depends on it) compiles the same keyboard core with it, and
  `rust/aether-typing-scripted/tests/vendored.rs` checks the hash. It is kept out of `engine/` and `keyboard/` so
  `rust/aether-typing-c/tests/vendored.rs` (every file of those two is pinned in the table above) still sees only what
  the app builds.
- The word list of that Python test is packed by our copy of the packer, `packed/packed_words.py`
  (`rust/aether-typing-scripted/tests/fixtures/make_words.py` writes `words.bin`; its SHA-256 is checked in the same
  test). The two guards (quiet: bias -5, hostile: bias 5, no weights) are packed in the Rust test code from the layout
  `keyboard/guard.c` reads.

## Model files (`packed/`; downloaded once, not from the upstream repository)

From `https://huggingface.co/makes-sense/keyboard-36kb` at revision `f0d393261beae7d8d9214c6830b83f1c7a862eb0`, files under `packed/`:

| File | Bytes | Check |
|---|---|---|
| `student.bin` (-> `model.bin`) | 36,060 | SHA-256 `9e96769b58ec4275e527138c7512c1808ef087e1eb1d74f6c057b5d54565169f` |
| `guard.bin` | 4,116 | SHA-256 `4c38b7c41c1475a6869dd8079c81a931e89eb9e7362e9a0c7d8a40c5128fd426` |
| `words.txt` (first 15000 words packed into `words.bin`) | 120,775 | git blob SHA-1 `f307bf0871eb7a8eca016887d3bd31f1d4e4551b` |

`packed/assets.sha256` covers `model.bin`, `words.bin` and `guard.bin`; `rust/aether-typing-c/tests/vendored.rs` checks the
bytes the build embeds against it.
