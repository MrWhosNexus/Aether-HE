# Board layouts

Per-board `keymap.json` files. Each file carries a `_meta` block (board, VID/PID,
protocol family, provenance, status). The live app still loads `ui/keymap.json`
for the default board; the registry (`data/board_registry.json`) points other
boards at files here.

**`index` semantics:** a key's `index` is the **firmware per-key index** — the
value the board's per-key protocol paths address actuation/RT, remap, and LED
tables with. It is NOT a universal constant across protocol families:

- **Win60 family** (`protocol.py`, hed.aulacn.com boards): stride-22 matrix,
  `index = row*22 + col`, Esc = 22. Verified on hardware for the Aula Win60 HE.
- **HFD family** (`protocol_mini60`, hub.aulacn.com boards): stride-16 matrix
  `keyValue`, Esc = 0. One keyValue indexes every 126-slot per-key table
  (key/FN remap ×4 B, actuation/RT ×8 B, custom LED ×4 B).

Never carry indices from one family to the other — that exact mistake shipped
fabricated Win60 indices in the old `aula-mini60he-pro.json` scaffold and would
have sent actuation settings to the wrong keys.

## Index status legend

- **VERIFIED** — indices proven against ground truth: either round-tripped on
  hardware, or extracted from the vendor's own SDK table AND cross-confirmed by
  a wire capture.
- **PROVISIONAL** — best available data (vendor config or carried-over
  hypothesis); must be confirmed from per-key travel reports at bring-up before
  lighting/actuation will address the right keys. Files with
  `provisionalIndices: true` fall here.

## Files

| File | Board | VID:PID | Size | Indices | Source |
|------|-------|---------|------|---------|--------|
| `aula-mini60he-pro.json` | Aula MINI 60 HE PRO (wired) | 0C45:80A2 | 60% | **VERIFIED** | vendor SDK layout array `o` + master map `y` (`docs/context/issue-6-mini60-pro-raw/driver_src/HFD-D07mGRx8.js`), cross-confirmed by `webhid-capture-2026-07-20.json` (the 61 populated actuation slots match exactly). Regenerated 2026-07-20 — replaces the fabricated stride-22 scaffold. |
| `aula-win60he-si2825heargb.json` | Aula WIN 60 HE (`SI2825HEARGB`) | 2E3C:C365 | 60% | **VERIFIED** | vendor config `docs/context/hed-aulacn-raw/driver_src/config__keys__SI2825HEARGB.json`; data-identical to the live, hardware-verified `ui/keymap.json`. |
| `aula-win60he-si2825kzheargb.json` | Aula WIN 60 HE (`SI2825KZHEARGB`) | 2E3C:C365 | 60% | **VERIFIED** | vendor config (byte-identical to the SI2825HEARGB file). |
| `aula-win68he-si2828heargb.json` | Aula WIN 68 HE (`SI2828HEARGB`) | 2E3C:C365 | 65% | PROVISIONAL | vendor config `config__keys__SI2828HEARGB.json`; all 68 indices, codes and HID usages match an owner's extraction (issue #20, pinned in `tests/test_layouts.py`). Not travel-tested on all keys. Adds Ins/Del/PgUp/PgDn + arrows, drops Menu, R-Shift moves 100→101. |
| `aula-win68he-si2828kzheargb.json` | Aula WIN 68 HE (`SI2828KZHEARGB`) | 2E3C:C365 | 65% | PROVISIONAL | vendor config (byte-identical to the SI2828HEARGB file). |
| `aula-kp-te153-si2851ukkzheargb.json` | Aula KP-TE153 (`SI2851UKKZHEARGB`) | 2E3C:C365 | 65% ISO (UK) | PROVISIONAL | vendor config `config__keys__SI2851UKKZHEARGB.json` — UK ISO: tall Enter at index 58, Non-US `#` (79), IntlBackslash (89), IntlRo (99), `type: "uk"`. |
| `aula-mini60he-max.json` | (unused) | 0C45:80A1 | 60% | WRONG | old Win60-index scaffold from issue #4. No registry entry uses it: the MINI60HE Max and its dongle use `aula-mini60he-pro.json`. |
| `aula-win60he-max.json` | Aula Win60 HE Max | 1CA2:1902 | 60% | PROVISIONAL | scaffold from issue #5; Win60-carryover indices. |
| `aula-win60he-pro.json` | Aula WIN 60 HE Pro (SayoDevice) | 8089:0009 | 60% | PROVISIONAL | scaffold from issue #3; Win60-carryover indices. |
| `aula-win68he-max.json` | Aula WIN 68 HE Max | 1CA2:1901 | 65% | see `_meta` | magnet-family table (21 slots per row), matched against the issue #7 capture. |
| `aula-mini68he.json` | Aula MINI 68 HE / HE PRO / HE MAX | 38A6:2722-2724 | 65% | SOURCE-ONLY | vendor SDK layout array `r` + master map `y` (68 keys, stride-16 keyValues). No capture from these boards. |
| `aula-f75.json` | Aula F75 Tri-Mode | 258A:010C | 75% | PROVISIONAL | scaffold from issue #8. |
| `aula-f75he.json` | AULA F75 HE (wired + 2.4 GHz dongle) | 38A6:2729 | 75% | SOURCE-ONLY, contributor cross-checked | vendor SDK layout array `t` + master map `y` (80 keys, stride-16 keyValues like the MINI 60 HE PRO). Adapted from the xpLayA fork. Cross-checked against that contributor's 0x12 key-table read (`tests/fixtures/f75/backup.json`): 67 of 80 slots hold the layout's HID usage; F1-F12 base records are empty and the Fn slot (85) holds 0xAF where Aether uses 0xfa. Not maintainer-verified. The knob is not modelled. A different board from the Tri-Mode above. |

All files pass `python tools/validate_keymap.py ui/layouts/*.json` and are
covered by `tests/test_layouts.py` (slot sets, HID anchors, vendor-verbatim
checks; the verbatim check needs the local-only vendor files and skips without
them). The `docs/context/.../driver_src` paths named as provenance are local
copies that are not in the repo.

## Boards that share a VID:PID

The hed.aulacn.com boards all report VID 0x2E3C / PID 0xC365. The registry
tells them apart by USB product string (`productString`); an unknown string
falls back to the WIN 60 HE entry.

## On-screen drawing

A registry entry's `uiLayout` picks the drawing in `keyboard.jsx` (`60`, `68`,
`69-iso`, `75`, `75-tri`); without it the apps infer `60` or `68` from the key
codes. `tests/test_ui_layouts.py` checks that the drawing holds exactly the
keys of each board's layout file.

## Geometry

`x/y/width/height` are drawing coordinates preserved from each file's source:
the hed imports and Win60-derived scaffolds use the Win60 grid (35 px keycap,
38 px pitch); `aula-mini60he-pro.json` uses the HFD vendor grid (50 px keycap,
55 px pitch). Scales are internally consistent per file; consumers must not
assume one global pixel scale across files.
