# Keyboard support: what each board can claim, and why

Decided 2026-12-22 for the first Rust release. Source of the data: `data/board_registry.json`.

Read this first:

- **Owner hardware** means the owner ran it on a keyboard they have. Every such run used the **Python** app or Python builders. The Rust app sends the same frames (golden tests), but **no Rust build is recorded as run on any keyboard**. Run section 0 of the tester list before releasing.
- **User report** means somebody else ran it on their keyboard and wrote it down (issue or fork). It is not the owner's verification.
- **Capture** means the frames match the vendor's software byte for byte, or the vendor's own tables say so. Nobody proved the keyboard reacts to Aether.
- No board was tested while writing this file.
- With several keyboards on one VID:PID attached, the Rust app picks the one whose product string matches the board. That selection is unit-tested, not tried with two keyboards.

## Levels

| Level | Meaning | May the release call it "supported"? |
|---|---|---|
| 1 Supported | Owner hardware | Yes |
| 2 Supported, user-reported | A user ran **Aether** on the board and reported it works | Yes, saying "reported by owners". Labelled "Reported by owners" in both pickers |
| 3 Preview | A user's own software drove the board; Aether's code has not been run on it | No. Offered in the picker, labelled "Preview" |
| 4 Experimental | Capture or vendor source only | No. Not offered |
| 5 Recognised only | Name and drawing; Aether writes nothing | No |

In the registry, level 1 is `status: "supported"`, level 2 `"reported"` and an offered level 3 board `"bringup"`. The board picker and the setup wizard show the label from that field.

Writing mode's keyboard writes (the Fn+B shortcut on the Fn layer, and its key feel on every key) go only to the WIN 60 HE, recognised by its own USB product string. On every other board, and on an unknown keyboard that reports the WIN 60 HE's VID:PID, writing mode gives suggestions only (plus the calm lights where the board takes host effects) and the Writing page says what is not available.

## Boards

| Board | VID:PID | Level | Offered | Works in the Rust app | Evidence |
|---|---|---|---|---|---|
| Aula WIN 60 HE | 2E3C:C365 | **1** | yes | lighting, per-key RGB, actuation, RT, SOCD, dead band, calibration, gamepad, macros, statistics | Owner hardware (the original board). Macros: capture only, never round-tripped by Aether. |
| Aula MINI 60 HE PRO, cable | 0C45:80A2 | **1** | yes | lighting, per-key RGB, actuation, RT, global dead zone, SOCD, remap, advanced keys, macros | Owner hardware 2026-07-20: lighting, actuation and per-key RGB round trips. SOCD, remap, advanced keys and macros: captures from the vendor app, see the registry note. |
| Aula MINI 60 HE PRO, 2.4 GHz | 0C45:FEFE | **1** | yes | as above without host effects; dead zone hidden in the app | Owner hardware 2026-07-21: lighting, per-key paint, actuation write and read-back. The receiver drops streamed effects. |
| Aula WIN 68 HE | 2E3C:C365 (`WIN 68 HE`) | **2** | yes | lighting, per-key RGB, actuation, RT, SOCD, calibration, statistics | Users: issues 12 and 27 (works with Aether through the WIN 60 entry), issue 20 (USB identity and all 68 key indices). Reports cover general use; SOCD, calibration and the three bottom arrows are not individually confirmed. |
| Aula WIN 68 HE Max | 1CA2:1901 | **3** | yes | lighting, per-key RGB, 20 firmware effects (names unverified), actuation, RT, dead band, SOCD | Lighting: vendor capture (issue 7). The rest: nieruuu19 ran the frames on their board from their own build. Aether never sent one to a Max. Live travel needs `AETHER_EXPERIMENTAL=magnet`. |
| AULA F75 HE, cable | 38A6:2729 | **3** | yes | lighting, per-key RGB, actuation, RT, SOCD, remap, advanced keys | xpLayA's read-backs from their Rust rewrite (not Aether). No live travel. Dead zone and macros need `AETHER_EXPERIMENTAL=f75`. |
| AULA F75 HE, 2.4 GHz | 0C45:FEFE (`AULA F75 HE Dongle`) | **3** | yes | as above without host effects | Same source. |
| Aula KP-TE153 | 2E3C:C365 (`SI2851UKKZHEARGB`) | **4** | no | same code as WIN 68 HE | Vendor source only. The product string was never read from a board; if it differs the board is treated as a WIN 60. |
| Aula MINI60HE Max, cable | 0C45:80A1 | **4** | no | lighting only | Capture from issue 4: its lighting frames are exactly the MINI 60 HE PRO builder's. Actuation and per-key RGB stay off. |
| Aula Win60 HE Max | 1CA2:1902 | **5** | no | nothing | HID dumps (issues 5, 25) and a travel capture attached to issue 25 that has not been analysed. |
| Aula WIN 60 HE Pro (SayoDevice) | 8089:0009 | **5** | no | nothing | Captures (issue 3). Lighting frames decoded; there is no driver. |
| Aula MINI 60 HE PRO, second revision | 0C45:80B2 | **5** | no | nothing | Vendor driver list only. |
| Aula MINI60HE / 68HE Max, 2.4 GHz | 0C45:FEFC | **5** | no | nothing | Vendor driver list only. |
| Aula MINI 68 HE, PRO, MAX | 38A6:2722 / 2723 / 2724 | **5** | no | nothing | Vendor driver list and vendor key table only (the drawing). |
| Aula F75 Tri-Mode (mechanical) | 258A:010C | **5** | no | nothing | No capture. |

## Asked for, not added

No protocol data, so nothing to support yet.

| Board | Issue | What exists |
|---|---|---|
| Aula HERO 84 HE / HERO 68 HE (372E:103E) | 21, 23 | A submission file on 21 (not downloaded). Vendor tool hero.aulastar.com. |
| DAREU EK60 HE (260D:0199) | 24 | HID dump and a USB capture of two colour changes (not downloaded). |
| Madlions Nano68 Pro (373B:106D) | 28 | Photo only. |
| M4G MAG75 PRO | 38 | Reports 2E3C:C365, so Aether would treat it as a WIN 60 HE. Its product string is unknown. |
| Aula WIN 68 HE | 39 | Already supported (level 2). |
| Aula MINI 60 HE Max | 33 | No data; probably the 0C45:80A1 row above. |

**M4G MAG75 PRO is a risk:** an unknown product string on 2E3C:C365 falls back to the WIN 60 HE, so Aether would write Win60 tables to it. Writing mode is the exception: without the WIN 60 HE's product string it writes no Fn layer and no actuation. Ask for `tools/list_hid.py` output before anyone uses Aether on one.

## Tester list: what still needs hardware

General, for every tester:

1. Close the vendor's web driver and app first.
2. Write down the current lighting, actuation and SOCD in the vendor software so they can be put back.
3. Use a build the owner sends. Never a fork's build.
4. Send back `aether.log`, the board's product string from the log or `python tools/list_hid.py`, and pass or fail per step.

### 0. Owner, before release (WIN 60 HE and MINI 60 HE PRO, Rust build)

On each board, cable; then the MINI again on its dongle with the cable out:

1. Connect: the right name and drawing appear.
2. Set static red, then one firmware effect, then per-key paint on W A S D. Each shows on the board.
3. Set W to 0.50 mm, reconnect, check it reads 0.50 and fires shallow in Notepad. Set it back.
4. Set RT 0.10/0.10 on W, check it re-fires on small lifts. Turn it off.
5. SOCD on A and D, all four models. Delete the pair.
6. A host effect (Wave) runs; over the dongle it must be refused with a message.
7. With two keyboards attached that share a VID:PID (not needed with one), switch between them and check each write lands on the chosen one.
8. WIN 60: run "Original state" restore and the list in `HARDWARE_TEST_CHECKLIST.md`.
9. WIN 60, writing mode: turn it on. Fn+B turns it off and on, and W fires at the writing depth. Turn it off: W reads its old actuation again.

### 1. WIN 68 HE (issues 20, 27, 39)

1. Product string is `WIN 68 HE` and the 68-key drawing appears.
2. Travel Test: press Ins, Del, PgUp, PgDn, Up, Left, Down, Right. The pressed key lights each time.
3. Static colour, one firmware effect, one host effect, per-key paint on Ins and the right arrow.
4. Actuation 0.50 mm on W: read-back matches; restore. RT on and off.
5. SOCD on A and D, model 2: hold A, press D, A stays. Delete it.
6. Calibration completes for all 68 keys.
7. Writing mode: turn it on from the Writing page. The page says key feel and the Fn shortcut are not available here; suggestions work in Notepad. Turn it off, then check W reads the same actuation as before it was on and Fn+B does nothing.

### 2. WIN 68 HE Max (nieruuu19, issue 7)

Run "WIN 68 HE Max bring-up" in `HARDWARE_TEST_CHECKLIST.md`, plus: each of the 20 effects, writing down the vendor's name for it; dead band on one key; all four SOCD models.

### 3. AULA F75 HE (xpLayA)

Cable, then dongle with the cable out:

1. The 75 % drawing appears and every key, F1 to F12 included, can be selected.
2. Static colour, one firmware effect, per-key paint on Esc, F12 and the right arrow. Cable only: Wave host effect.
3. Actuation 0.50 mm on W and on F5: read back, try in Notepad, restore.
4. SOCD on A and D; remap Caps Lock to Esc; undo both.
5. Battery level is not shown anywhere yet; nothing to check.

### 4. KP-TE153 (no tester yet)

Send `python tools/list_hid.py 2E3C` output first. Nothing else until the product string is known.

### 5. MINI60HE Max (issue 4)

1. Static red, static blue, one firmware effect, brightness and speed. Actuation controls must stay disabled.
2. For actuation: capture one vendor-driver read of the actuation table (command 0x17) and one write.

### 6. Captures still needed

| Board | What to send |
|---|---|
| WIN 60 HE Max (issues 5, 25) | Vendor driver log for one colour change, one actuation change, one SOCD pair. Owner may also approve downloading the issue 25 attachment. |
| WIN 60 HE Pro, Sayo (issue 3) | Nothing new for lighting (needs a driver written); two actuation writes on two different keys. |
| F75 Tri-Mode (issues 8, 22) | HID dump and a USBPcap capture of one colour change. |
| MINI 68 family, 80B2, FEFC | HID dump and one capture of connect plus one colour change. |
