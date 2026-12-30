# HARDWARE_TEST_CHECKLIST.md

One entry per change that touches the board and was not verified on a physical
keyboard before merge. Tick an entry only after running it on the real board;
add the board, OS, app version and date next to the tick. Referenced by
`docs/DEFINITION_OF_DONE.md` and `agents/PLAN.md` (POLISH-004).

Legend: `[ ]` untested · `[x] Win60 HE / Windows / v0.5.0 / 2026-09-27` when done.

## v0.5.1 (launch fix)
- [ ] Install 0.5.1 over 0.5.0 via Setup; tick "Launch" on Finish → app opens NOT elevated (Task Manager → Details → Elevated column = No).
- [ ] With Aether running (window or tray), double-click the desktop shortcut → existing window comes up; no second process.
- [ ] Start Aether as administrator on purpose, then from the shortcut → a message box says it is running but unreachable (instead of nothing happening).
- [ ] `%LOCALAPPDATA%\AetherHE\aether.log` exists and starts with "Aether 0.5.1 starting".

## v0.5.0 (commits `09dc94a..eec898c`)

### Actuation
- [ ] **Actuation read-back** (`a588261`, `Win60Driver.read_actuation`): Actuation tab → select one key → Apply 1.70 mm → reconnect. The per-key badge must read **1.70** (before the fix it was blank or 4.26).
- [ ] **Fixed mode keeps RT intervals** (`a45af89`, `_set_fixed_preserving_intervals`): set RT 1.20/1.20 on all keys, then switch to fixed 1.70 mm. `verify_actuation` (or the vendor page) must still show sensitivities 1.20/1.20 — not 0/0 and not 1/1. If some keys show 1/1 the config read timed out for them (`TRIGGER_READ_MAX_MISSES`).
- [ ] **All-keys write covers slots 64–131** (`a588261`, `set_trigger_all`): Apply with no selection; every key including the bottom row must change.
- [ ] **RMW with a live reader on** (`eec898c`, `_reader_paused`): turn Travel Test ON, then apply fixed-mode actuation, a remap, and a switch change. All three must succeed (previously "keymap read failed" / silent 1/1 fallback) and Travel Test must still animate afterwards.

### Switch profile
- [ ] **Unselected keys keep their profile** (`a588261`, `set_switch` RMW): WASD → TC1, then Space → HH1, then read back (vendor page or `read_switch_table`). WASD must still be TC1.

### Keymap / remap
- [ ] **Vendor bindings survive a remap** (`a45af89`, `_rmw_base_layer`): bind a macro to M in the vendor page; in Aether remap Z → B; re-read in the vendor page — M's macro binding must still exist, Fn+key combos must still work.
- [ ] **Abort-before-write**: unplug during Apply. No base-layer pages may go out without the Fn write following (sniff cmd 24; or simply confirm the board is not stuck in Fn mode afterwards).

### Macros (`a45af89`)
- [ ] Macros tab → Read board → 10 slots listed.
- [ ] Record `abc` into M3, Save; Read board shows 6 events, Once.
- [ ] Bind M → press M types `abc`; existing remaps and Fn layer unaffected.
- [ ] Repeat ×3 → press M types `abcabcabc`.
- [ ] Bind N to M3 too; unbind M → M types `m`, N still fires; erase M3 → N restored. (The vendor duplicates the slot for a second key; direct multi-bind is unverified.)
- [ ] Toggle / Hold play modes (source-only; expect them to work, report if not).

### Lighting / effects
- [ ] **Reactive effects survive the Actuation tab** (`09dc94a`, `_ensure_reactive`): start Ripple, open Actuation, press keys — ripples must still appear.
- [ ] **Effect restart has no ghost stream** (`09dc94a`): switch effects rapidly 10×; the board must show only the last effect, no interleaved frames.
- [ ] **Brightness/speed clamp** (`a45af89`): console `set_light(0,255,255,255,brightness=9,speed=9)` → LEDs at full (bytes 6-7 = `04 04`), not off.
- [ ] **Stop → static ordering** (`ab5ef69`, `callSeq`): from a running host effect pick Static; the board must land on the static colour, not stale per-key pixels.

### Raw write guard (`a45af89`)
- [ ] `send_raw("01 14 00 00 00 01 01")` → `{"ok": false, "error": "refusing …"}`, board settings unchanged; `send_raw("01 21 00 00 00 18 03")` → ok.

### Windows: tray, launch, updater (`9bc6a28`, `06be1e8`, `107a823`, `eec898c`)
- [ ] Close window with X → tray icon appears, effect keeps animating.
- [ ] Left-click icon → mini panel opens near the cursor; change effect + drag speed → board follows within ~1 s (if it lags ≈1 s the `--disable-background-timer-throttling` flag is not reaching WebView2 — check for an elevated launch).
- [ ] Open Aether HE → window returns with Lighting tab matching the panel choice.
- [ ] Right-click → Hide window greys out while hidden; Exit ends the process (no `AetherHE.exe`/`python.exe` left in Task Manager, icon gone).
- [ ] Settings → System → Start minimized ON → Exit → relaunch: no window, icon present, effect running. Start on launch ON → sign out/in → same.
- [ ] Launch Aether twice → second launch brings the first window up, no `0x8007139F` error.
- [ ] Explorer restart (`taskkill /f /im explorer.exe && start explorer`) → icon re-appears (pystray TaskbarCreated).
- [ ] Settings → Updates → Check for updates on a 0.4.6 install → offers v0.5.0; install runs Setup and relaunches.
- [ ] `tools/list_hid.py` shows the Win60 with usage page `0xFF1B`; Pair opens the vendor collection (lighting works), not the keyboard HID.

### Gamepad (`ab5ef69`)
- [ ] Gamepad capture ON with no ViGEmBus → clear error + Install button; after install, capture works and CPU stays low when no mapped key moves.

## Roadmap 2026-11-04

Built overnight on branch claude/win60-roadmap-6c2753; nothing below has been run on hardware.

### Before you start
- [ ] Music is optional. To enable it, install the deps into the build venv before building: `venv-web\Scripts\pip install numpy soundcard`. The overnight installer was built WITHOUT them, so Music shows "unavailable".
- [ ] Run `pip-audit` (skipped overnight because there was no network).

### Do these first
- [ ] Phase 1 checks 1 and 5: with stats on, type normally for 10 minutes (no missed, doubled or laggy keys; AetherHE CPU low), and calibration completes with Travel Test still showing depth.
- [ ] Phase 2 checks 1 and 3: Pressure with no stuck keys, including after ten rapid taps on different keys.
- [ ] Phase 3 checks 4 and 6: a mapped game's profile applies on launch and reverts on quit; alt-tabbing adds no `trigger pkt` lines.
- [ ] Phase 4 check 7: Apply a suggestion; read-back succeeds, only those keys change, and the suggestion disappears.
- [ ] Phase 6 check 1 (untick): with overlays off, the lighting returns exactly to the static colour.
- [ ] Phase 7 check 4: with a click track, the pulse looks locked to the clicks (latency under 60 ms).

### Phase 1: telemetry (key statistics)
- [ ] Stats on (Windows default), connected: type normally for 10 minutes; no missed, doubled or laggy keystrokes; AetherHE CPU in Task Manager stays low (note the figure).
- [ ] After 1-2 minutes, `%LOCALAPPDATA%\AetherHE\stats\<today>.json` exists and holds only per-key counters and a 34-number histogram (no letters, no timestamps).
- [ ] Press W fully 10 times: Settings > Key statistics "Today" grows by about 10 (and about 10 bottom-outs if bottoming out).
- [ ] Press W gently, below 0.80 mm, 5 times: "shallow" grows by about 5 and presses do not.
- [ ] Calibration with stats on: keys turn green as calibrated and calibration completes; afterwards Travel Test still shows depth.
- [ ] Actuation Apply (read-back matches), remap, macros, dead band and switch selection all still work with stats on.
- [ ] Toggle "Collect key statistics" off (Actuation tab closed, no press-reactive effect): the travel stream stops and the day file stops changing. Toggle on: counting resumes.
- [ ] "Clear statistics" (two clicks): the stats folder's day files are gone and Today shows 0.
- [ ] Poll-rate change and an unplug/replug: counting continues after the reconnect.
- [ ] Tray > Exit right after some typing: the day file includes those presses on the next launch.
- [ ] Press-reactive effects and the Actuation tab's Travel Test behave as before; closing the Actuation tab no longer stops the stream (expected while stats are on).

### Phase 2: pressure lighting
- [ ] Lighting > Pressure with a two-colour palette and dark background: resting keys show only the background; pressing a key slowly brightens and shifts colour smoothly with depth (no steps, no flicker).
- [ ] With 0.80 mm actuation: a key pressed to its actuation point shows about the palette midpoint at half strength; bottoming out shows the last palette colour at full strength.
- [ ] Release a key quickly from bottom-out: dark within about a quarter second. No key stays lit after ten rapid taps on different keys, including keys released lightly (stopped mid-travel).
- [ ] Hold a key halfway: it stays at a constant glow (no pulsing or decay).
- [ ] Change a few keys' actuation (Apply, read-back matches) while Pressure runs: those keys' midpoint shifts within about a second.
- [ ] Switch Pressure <-> Ripple/Reactive <-> a non-reactive effect 10 times: the board follows the last choice; typing and Travel Test still work; nothing lingers.
- [ ] Typing feel and CPU: type normally for 5 minutes on Pressure (no missed or doubled keys; CPU similar to Ripple). Also run it in an Effect Zone (select keys, Pressure in Custom): only those keys react.
- [ ] Actuation tab, Travel Test ON: every key shows an accent line at its own actuation height; pressing a key, its fill rises through the line at the instant it types and the line turns white. Travel Test OFF: lines still show. Changing one key's actuation moves only that key's line after Apply/Re-read.
- [ ] Tray panel effect grid shows Pressure; selecting it switches the board's effect.

### Phase 3: game profiles
- [ ] Settings > Games is visible. Click "Update": the Discord game list count becomes several thousand and reads "updated just now". If it reports "larger than 5 MB", note the size (see the Waiting item on the cap).
- [ ] Start any game: within about 3-6 s "Now playing: <game>" appears, and hovering the tray icon shows "Aether HE - <game>". Quit it: both clear.
- [ ] "Add running program" while an unlisted game runs: it appears in the list (folder/name.exe). Map it to a second profile that differs in lighting, actuation (e.g. 0.50 mm vs your 0.80 mm) and one SOCD pair. Auto-switch ON.
- [ ] Launch that game: about 6 s later the profile menu shows the game profile, lighting changes, Actuation read-back shows 0.50 mm on every key, and the SOCD pair works in game.
- [ ] Quit the game: about 6 s later the previous profile and lighting return; read-back shows 0.80 mm on every key.
- [ ] Alt-tab between the game and the desktop every 1-2 s for 30 s: no profile flicker and no extra writes (no new `trigger pkt` lines in the log).
- [ ] Map a game to a profile whose actuation equals the board's current value (0.80 to 0.80): on switch the log shows NO `trigger pkt` line.
- [ ] While a mapped game runs, switch profile by hand: Aether keeps your choice; after quitting the game it does NOT revert.
- [ ] Unplug the keyboard, launch the mapped game, wait 10 s, plug it back in: after reconnect the read-back shows the game profile's actuation and the lighting follows.
- [ ] Two mapped games running (different profiles): the one in front wins after about 6 s; switching to a browser keeps the last game's profile.
- [ ] Start Aether minimised to the tray (sign-in autostart) and launch a mapped game: the switch still happens with the window hidden.
- [ ] Idle CPU with detection on stays negligible (AetherHE under 1 %). Anti-cheat titles (e.g. EAC/Vanguard) start and run normally. Offline first run (network off, no cache): the app works, list count 0, user-added games still switch.

### Phase 4: analytics and auto-tune
- [ ] With key statistics on, the **Analytics** tab appears right after Actuation. It is absent for boards without `keyStats` (e.g. pick the MINI 60 HE PRO in the board picker).
- [ ] Type a paragraph: within about 5 s the heatmap (Today) shows the keys you used, the busiest one red/amber, unused keys uncoloured; Overview totals match Settings > Key statistics "Today".
- [ ] Click a key on the heatmap: Overview shows it. Ctrl-click a second key: "2 keys" with summed numbers; "clear" returns to Whole board. Range chips (Today / 7 / 14 / 30 days) change the numbers; Presses per Day shows today's bar at the right.
- [ ] At 0.80 mm: press one key gently ten times so it moves but does not type (about 0.3-0.6 mm). Overview shows them under Shallow. Ten light presses that just type (stop right after the click point) show under Barely over.
- [ ] Auto-tune with little data shows notes like "Space: N of 200 presses recorded..." and no suggestion; disconnecting shows "Connect the keyboard..." instead of suggestions.
- [ ] After enough typing (200+ presses on a key or group), check whether a suggestion appears and whether its text matches your experience (missed keys -> "earlier"; accidental letters -> "later"). Report suggestions that feel wrong: the 5 % / 15 % thresholds are a first guess.
- [ ] Apply a suggestion: a read-back runs (no "Read-back differs" notice), the Actuation tab shows the new value on exactly those keys, other keys are unchanged, and the suggestion disappears.
- [ ] Undo: those keys return to the previous value (check in the Actuation tab).
- [ ] Set one key to rapid trigger (RT on, Apply), produce a suggestion for it or its group, and Apply it: the key stays in rapid trigger with the same press/release sensitivities after read-back.
- [ ] Typing feel and CPU with the Analytics tab open for 5 minutes (refreshes every 5 s): no missed or doubled keys; closing the tab stops the refreshes.

### Phase 5: dashboard
- [ ] Launch at the minimum window (1160 x 800): opens on **Dashboard**, nothing scrolls, top bar shows Pair / zoom / gear (inactive tabs icon-only with tooltips). Switch to Lighting, quit, relaunch: opens on Lighting (remembered). Maximise: tab labels return.
- [ ] WIN60 connected, stats on: Heatmap matches today's typing (busiest keys red/amber); Today's presses, bottom-out % and shallow match the Analytics tab on "Today".
- [ ] Click a key on the hero: caption shows its presses today, bottom-out % and actuation (e.g. 0.80 mm). The Actuation tab's selection is unchanged.
- [ ] Switch the hero to **Live depth** and press keys: fills track travel, a key glows past its actuation point, "deepest" follows. Switch to Heatmap, then another tab: typing feel and CPU return to normal. Turn Travel Test on in the Actuation tab, come back to Live depth, leave again: Travel Test still streams.
- [ ] **Actuation** mode shows the same per-key values as the Actuation tab; the rail reads e.g. "0.80 mm on all 61 keys" and counts rapid-trigger keys correctly.
- [ ] Apply a suggestion from the Auto-tune panel: read-back succeeds, the rail's summary updates, the suggestion disappears, and the Analytics tab offers Undo.
- [ ] Start a mapped game: the rail shows "playing · profile ..." within a few seconds and the profile chip switches; an unmapped game shows "not mapped to a profile"; closing it shows "No game running".
- [ ] Pick effects from the Lighting panel (chips and arrows): the keyboard changes like a Lighting-tab click, and the tray mini panel shows the same effect.
- [ ] Unplug the keyboard: rail says Offline with Pair, Live depth says to connect, Heatmap/Today still show today's counts. Select the MINI 60 HE PRO (if available): Heatmap is not offered, Today says typing statistics need a live travel stream, and there are no Analytics links.
- [ ] Leave the app on the Dashboard for 5 minutes: CPU similar to the Analytics tab (no live stream unless Live depth is shown).

### Phase 6: overlays (CPU / RAM / GPU / Pomodoro)
- [ ] Dashboard, WIN60 connected, lighting = **Static**: tick **CPU**. The number row 1-0 becomes a bar, the rest keeps the static colour at the same brightness. Run a CPU stress: the bar climbs within about 2 s, green -> amber -> red. Untick: the board returns to exactly the static colour.
- [ ] Same with **RAM** (Q..P) and **GPU** on an NVIDIA machine (home row). Without `nvidia-smi` the GPU chip is disabled with the reason, and a hand-edited "gpu: true" does nothing.
- [ ] Lighting = a busy effect (Wave / Rain / Fireworks): bars sit on top, opaque and readable; the rest keeps animating. Press-reactive effects still react on other rows. Typing feel and Dashboard CPU are unchanged with CPU+RAM+GPU on; no console window may ever appear (check Task Manager and `nvidia-smi.exe` flicker).
- [ ] **Pomodoro**: tick it; the shift row fills left to right over 25 min. To test faster, set `"overlays": {"pomodoro": {"workMin": 1, "breakMin": 1}}` in `%LOCALAPPDATA%\AetherHE\settings.json` while Aether is closed. Work -> break pulses the board green for about 0.7 s, then the row restarts in green; break -> work pulses orange-red. The chip reads `Focus 24:30` / `Break 0:45`. Untick and tick again: the cycle restarts.
- [ ] **Per profile**: with two profiles, tick CPU on one only; switching profiles shows or hides the bar, and the tile chips follow within 2 s. A game-profile auto-switch does the same. Restart Aether: choices are remembered.
- [ ] Lighting **off** (power toggle) with CPU on: the board is dark except the bar. Untick: still off.
- [ ] Lighting = **Custom** (per-key paint): tick CPU; the paint stays on the other keys. Untick: the paint is back exactly (re-check a few colours).
- [ ] Change lighting while an overlay is on (colour, brightness, effect -> static -> effect): each change applies immediately with no flicker to a stale colour; switching to a host effect and back keeps the bar.
- [ ] Unplug with overlays on, plug back in: the bar returns after reconnect. While unplugged, `nvidia-smi.exe` is not started (Process Explorer).
- [ ] Kill Aether (end task) with an overlay on: the keyboard keeps the last frame (same as any host effect today); relaunch restores normal lighting. Note whether the board kept the bar after a power cycle.
- [ ] `flash`: from a Python console attached to the running app (or a throwaway script calling `Api.flash([255,0,0], 800)`), the whole board flashes red and fades in about 0.8 s over a host effect and over a running overlay. With plain Static and no overlay it answers `ok: false`.
- [ ] Leave CPU+RAM on for 30 minutes: Aether's CPU stays near the Dashboard idle baseline; no memory growth; no stuck pulse after the machine sleeps and wakes mid-Pomodoro.

### Phase 7: music visualizer
- [ ] Availability: launch from source. Lighting > Mode Picker: the Music tile is enabled. (Before the deps are installed it is dimmed and its tooltip says "Music visualizer needs the numpy and soundcard packages (not installed).")
- [ ] Bars: connect, play music, select Music: 14 columns follow the spectrum (bass on the left), height across the 5 rows, palette bottom -> top; the note reads "Listening to <your output device>. ...".
- [ ] Beat pulse: with a track that has a clear kick, unlit keys flash toward the first palette colour on the beats and fade within about 0.3 s; a steady pad or sine produces no pulses.
- [ ] Latency (under 60 ms): play a click track (e.g. 120 BPM); the pulse should look locked to the clicks. Optional: film keyboard and speaker at 240 fps and count frames between click and flash (14 or fewer).
- [ ] CPU (under 5 % of one core): Task Manager > Details > AetherHE.exe, compare Wave vs Music. Task Manager shows % of ALL logical processors, so on 16 threads 5 % of one core is about 0.3 %.
- [ ] Silence: pause playback; bars fall to dark within about 1 s and nothing stays lit. Resume: bars return.
- [ ] Output switch: while Music runs, change the default output (headphones or another device). Bars resume from the new device within about 2 s and the note shows its name.
- [ ] No device: disable every output device while Music runs. The note says "No audio output device found." and the bottom row breathes. Re-enable one: bars return.
- [ ] Capture stops: switch to Wave, then to a firmware effect (e.g. Static); CPU drops back to the baseline (no capture thread left running). Disconnect while Music runs: same.
- [ ] Speed and palette edits: drag the speed slider and change colours while Music runs; no stall; higher speed makes bars fall faster.
- [ ] Overlays: turn on the CPU overlay (Phase 6) with Music running: the number row shows the CPU bar over the music bars; turning it off restores the bars.
- [ ] Tray and Dashboard: pick Music from the tray mini panel and from the Dashboard lighting tile; it starts the same way.
- [ ] Frozen build (Phase 8): after installing the deps, build with PyInstaller; Music works in the frozen app. If the note says "Audio capture failed: ...mediafoundation...", the soundcard data files were not bundled (`collect_data_files("soundcard")` in `AetherHE.spec`).
- [ ] Size: compare the `dist\AetherHE` folder and the Inno Setup installer before and after the deps (estimate: about +25-40 MB unpacked, mostly numpy's OpenBLAS; about +10-15 MB installer; not measured).
- [ ] If no capture: try `get_microphone(str(speaker.name), include_loopback=True)` in music.py (reviewer note).

### DKS capture (advanced keys, vendor web driver)
Full steps are in `docs/context/aula-win60-advanced-keys-capture-checklist.md`. Summary only: Aether stays closed, budget about 20 minutes, and the vendor UI rewrites the keymap, macros and all 40 advanced slots on every Apply.
- [ ] D1: create a DKS bound to J (1.5 mm down and up); feel test in Notepad types "a" on the way down and again on the way up.
- [ ] D2: DKS hold bar; confirm the slot 0 bytes match the expected frame (pins the meaning of step code 2).
- [ ] M1 / M2: Mod-Tap on Caps Lock (tap = Esc, hold = L-Ctrl; hold byte before tap byte; 500 ms duration unit).
- [ ] T1: Toggle on K latches L-Shift (press once to latch, press again to release).
- [ ] R1: read-back after a page reload returns the same payload bytes.
- [ ] X1: delete the test entries; the board returns to 40 empty slots and J, K and Caps Lock type normally.
- [ ] Send back the JSON (Method 1) or filtered `.pcapng` (Method 2) with the step marks, one feel-test line per step, and any mismatch against an Expect line.

## Keyboard support for the first Rust release

What each board can claim, and what every tester must run, is in `docs/BOARD_SUPPORT.md`. Tick the entries there off here with board, OS, version and date.

## WIN 68 HE Max bring-up (1CA2:1901, issue #7)
For a WIN 68 HE Max owner (nieruuu19 offered in #7). Nobody working on Aether owns this board, so every line below is unverified until a tester ticks it. Lighting frames match the vendor driver's capture byte for byte. Actuation, rapid trigger, dead band and SOCD use frames nieruuu19 ran from their own build; no frame from Aether has reached a Max.

### Before you start
- [ ] Close the vendor web driver (magnet.aulastar.com). Two programs on one HID handle steal each other's replies.
- [ ] Use a build the maintainer sends. Never a build from a fork.
- [ ] Write down the lighting, actuation and SOCD shown in the vendor driver so you can restore them.

### Lighting
- [ ] Connect: the top bar says WIN 68 HE MAX and the 68-key drawing appears. Report the `usage_page` list from `aether.log` if it does not connect.
- [ ] Static colour, brightness 0-4, lights off and on.
- [ ] Per-key paint W, A, S and D: only those four change.
- [ ] Host effects Wave then Rain: note stutter or key lag (the 12 fps cap is a guess).
- [ ] Each of the 20 firmware effects (marked `*`): write down the name the vendor driver gives the same effect.

### Actuation, rapid trigger, dead band, SOCD
- [ ] Set W to 0.50 mm; it fires on a shallow press; read-back shows 0.50; the vendor driver shows the same. Set it back.
- [ ] RT on W at 0.10 / 0.10: small lifts re-fire. Turn it off.
- [ ] Dead band on one key: read back and compare in the vendor driver.
- [ ] A/D SOCD pair, models 1 to 4, each behaving differently. Delete the pair.
- [ ] A key with a macro or SOCD binding keeps it after you change its actuation.

### Live travel (unverified)
- [ ] Set `AETHER_EXPERIMENTAL=magnet` before starting Aether, then run Travel Test: the pressed key moves and returns to 0. Report wrong keys.
- [ ] Send back `aether.log` and which lines passed.

## Typing assist = Writing mode (Rust app, 2026-12-16; reworked 2026-12-22)
The 2026-12-22 rows ("Writing mode, simple") come last; they replace the rows above where they disagree (no Off mode: one switch; F13 flips the switch, also while it is off; calm lights).
Nothing below has run on a real board or with a real keyboard hook yet. Run these with the owner on the Win60, one at a time. The assist installs a keyboard hook, writes the Fn layer and the actuation of every key, so check the restores first. Do not type anything private while the hook is in.

- [ ] Before: set two keys to Rapid Trigger (different distances), paint a few keys, note the lighting mode, brightness and every value, and the Fn-layer remaps if any (Keymap tab).
- [ ] The assist (Typing section) is off by default and a fresh settings.json has no `typing` key. Switch it on: the hook goes in, the mode starts in Ghost text, and Fn+B is shown as the mode switch (Fn+Space is the firmware's own on the Win60).
- [ ] Fn+B toggles the mode in any program (Notepad, a browser text box, an editor): Ghost text, Tab only, Off, and the three next-key lights follow. Off flashes red for about 0.6 s, then the board is back to the "before" actuation and lighting.
- [ ] Suggestions work in Notepad, a browser and an editor: type "i think teh " (fix to "the"), "see you tomo" and pause (suggestion shows, Tab accepts). Enter must not accept a suggestion by accident (the Enter guard).
- [ ] While the mode is on a key fires at about 2.0 mm with Rapid Trigger off (`writing.actuationMm` / `rapidTrigger` can be edited by hand).
- [ ] Turn the switch off: the hook is out (typing no longer changes), Fn+B is back to what it was, every actuation value, Rapid Trigger key, the paint and the lighting are exactly as before (compare the Actuation read-back and the Keymap tab). `settings.json` has no `writing.restore` and no `typing.fn`.
- [ ] Repeat leaving by: unplug mid-mode and replug; tray Exit; killing the process (Task Manager) and relaunching; Windows sign-out. After reconnect the board is back to the "before" state (switch off) or re-enters the mode with the user's values as its snapshot (switch on).
- [ ] The tray menu: Typing assist (checked while on), Off / Ghost text / Tab only (checked = current, follows Fn+B), the tooltip names the mode, and "paused (game)" while a game runs.
- [ ] Start a game (or a program on the game list), also with game-profile auto-switch turned off: the hook comes out first, the board is restored and the game profile (if any) applies. Fn+B then does nothing from the assist (the Fn patch stays in place: it only sends F13/F14). Close the game: the hook returns and the mode starts in Ghost text again.
- [ ] Password fields (difference 19 in `docs/typing-assist-behaviour.md`): with ghost text on, type a few words and pause in each of: a Win32 password box (Run as different user, a classic app's login), a password field in Chrome, Edge and Firefox (also the "new password" and "confirm" fields of a sign-up page), and one in an Electron app (Discord or Slack sign-in). Nothing may be suggested, fixed or typed, and the field must hold exactly what was typed (show the password to check). Then click into the user-name field of the same page and type: suggestions come back after a moment. Report any suggestion or change in a password field, and any page where suggestions never come back in plain fields.
- [ ] Moving the focus forgets the text: type "my secret" in Notepad, click into a browser text box (and, separately, Tab to the next field of a form) and press Enter: Enter is not held (red Enter does not light), and nothing is typed into the new field when the focus moves while a suggestion shows (the old field keeps the shown suggestion selected).
- [ ] Right after clicking into a field the first letter or two may get no suggestion (the field is being looked up): note whether that is noticeable when typing at normal speed, and whether any app never gets suggestions at all. Likely candidates (plain text needs an Edit or Document element with the keyboard focus): Notepad++ and other Scintilla editors, terminals (Windows Terminal, conhost), rich chat boxes (Discord, Slack, Gmail compose), Google Docs, game launchers. Also note whether suggestions are interrupted mid-word in apps that send focus events often.
- [ ] Windows can remove a low-level hook after repeated timeouts (a stalled app, a long pause in the debugger) without telling Aether, so the status can still say the hook is in. Note whether that can be provoked (suspend the Aether process for 10 s with the hook in, resume) and whether switching the assist off and on restores the suggestions; report if suggestions stay dead while the status says active.
- [ ] An elevated (administrator) window and a UAC prompt: note whether suggestions work, and that the hook does not block or delay typing there.
- [ ] Antivirus and anti-cheat software: note any warning from the keyboard hook or the key injection; do not run it with a competitive game's anti-cheat active until this is known.
- [ ] A second keyboard (laptop keyboard or another USB keyboard) in use at the same time: the assist responds to which keyboard? Note it.
- [ ] A non-US keyboard layout (and an IME): typed suggestions are sent as US-layout keys; note what comes out for non-US layouts.
- [ ] Quit Aether with the assist on: the hook is out first, the board is restored, the next launch starts the hook again (switch still on) and re-applies the Fn key only if it was lost.
- [ ] No typed text is in `settings.json` or `aether.log` after a session.

The Typing section (the page that holds the switch and settings), in the real Aether window:

- [ ] The page reads clearly: Status, Mode and Settings on the left, How it works and Good to know on the right, nothing overlapping or cut off, no text box, the grey help text readable over the background. The Settings tab has no typing card and no stacked cards.
- [ ] The top bar has ten tabs and does not overflow at your window size (below 1720 px only the active tab shows its name).
- [ ] "Show likely next letters and Tab" off: no letter lights, no dark letters and no cyan Tab; your own lighting stays on those keys. On again: they return.
- [ ] "Red Enter when a message is held" off: type a test secret (a made-up PIN you name as one) in Notepad and press Enter: it is still held, Enter is not red.
- [ ] "Colour flash when the mode changes" off: Fn+B changes the mode with no flash. On: green, blue, red.
- [ ] "Hold Enter on secrets and abuse" off: the same test text goes on the first Enter, also with Ctrl+Enter in a chat box. On again: it is held once.
- [ ] "Use Fn keys for mode and speed line" off: Fn+B and Fn+Y are back to what they were before (check the Keymap tab's Fn layer), `settings.json` has no `typing.fn`, the mode still changes from the page and the tray, and it stays so after an unplug and a restart. On again: both Fn keys work.
- [ ] Typing actuation - and +: each step is 0.1 mm and a key fires at the new depth at once (compare a low and a high value). Turn the assist off: your own actuation and Rapid Trigger values are back.
- [ ] Start a game with the page open: the state line says "Paused: a game is running. It comes back by itself." Close it: the line says Active again.
- [ ] Close the window to the tray, and separately leave the tab: suggestions and Fn+B keep working.
- [ ] Change settings with the assist off, restart Aether, switch it on: they are as you left them.

## Original-state backup (Rust app, WIN60 HE)
Nothing below has run on a real board yet. Run these with the owner on the Win60 HE, one at a time. Each first change saves `backups\<board>\original.json` before it writes; restore writes the keyboard back to that original.

- [ ] **a)** Connect and make one harmless change (set a static colour): `backups\<board>\original.json` appears BEFORE the change takes effect, and the colour change works.
- [ ] **b)** Unplug during the snapshot: the change is refused with a message and no `original.json` is written. Plug in and retry: it works.
- [ ] **c)** Every key answers the trigger read: the first write is not refused on a normal board. If it is refused, note the key index from the message.
- [ ] **d)** Change some keys' actuation, a key remap, a macro and the paint, then Restore original state. Check the base AND Fn key layers (Fn+key combos still work, the keyboard is not stuck in Fn mode), macros, per-key actuation, dead band, switches and colours. All must return. The report must say what was not restorable (lighting mode, SOCD, poll rate).
- [ ] **e)** After a restore, the active custom-colour slot and its colours are as before. (The firmware's "last written slot becomes active" rule is unverified on hardware.)
- [ ] **f)** A macro slot that was never written before the first change reads as unused after a restore.
- [ ] **g)** Undo last restore returns the changed state.
- [ ] **h)** With typing assist or writing mode on, restore is refused or leaves those features off cleanly (writing mode is left first and its record cleared).
- [ ] **i)** Host effect running (e.g. a music or wave effect): the first change still works, and the original colours saved are not a streamed frame (the snapshot is taken before streaming starts).
- [ ] **j)** The effect engine is stopped during a restore and does not overwrite the colours afterwards.
- [ ] **k)** Close and reopen the app, change something: `original.json` is unchanged (same hash shown in Settings).
- [ ] **l)** Damaged original: edit one byte of `original.json`. Writes are refused with a message naming the file. Move the file away: writes work again.
- [ ] **m)** Read the app's log output during all of the above: it contains no macro text and no key bindings.
- [ ] **n)** The `firmware` and `build` values are shown nowhere in the logs.
- [ ] **o)** A second keyboard of the same model gets its own folder (serial hash).

### Writing mode, simple (2026-12-22): only the real board and a real keyboard hook can show these
Nothing here has run yet: the tests use a fake typing thread, a fake hook and a fake board. Do not type anything private while the hook is in.

- [ ] Writing page: one switch, a moving example (Type, Pause, Press Tab), and a closed "Options" with every setting. Fn+B shows a short Windows message (on, off, or why not). Settings can be changed while the switch is off, and the slider writes once when let go (check the Actuation read-back after a drag).
- [ ] Switch on with an effect running (rainbow, a status bar, music): within a moment every key is a soft steady white, nothing animates, and only the typing colours show on top. Hints off by default: no letter lights; Enter goes red while a message is held. Turn "Light up likely next keys" on: the whole board goes dark, then only the likely letters and Tab light up as you type.
- [ ] Brightness: change the lighting brightness in the Lighting tab while writing mode is on: the white follows. Lighting switched off in Aether: the keys stay dark when writing mode is switched on (no light appears), and come back dark when it is off.
- [ ] Switch off (page, tray, or shortcut): the user's own effect/colour/brightness returns exactly, with no flash and no leftover white key. Same on start of a game and on quitting from the tray.
- [ ] The shortcut: after turning writing mode on once from the page, Fn+B turns it off and on again in Notepad, a browser and an editor, with the hook in (on) and with the hook out (off, via the hotkey). One press is one flip: holding the key down must not flip it again (hold it for 3 s), and a quick double press flips twice. F13 must never type or reach the program.
- [ ] The Fn patch stays while writing mode is off (Keymap tab, Fn layer: the two keys are still F13/F14); it is undone by the Shortcut keys switch in "Options" (Keyboard shortcut), and by Settings, Original keyboard state, which also turns writing mode off. A user who never turned writing mode on: the Fn layer is untouched (compare before and after a fresh install and a few launches).
- [ ] Another program already owns F13 (a macro tool, a gaming overlay): the hotkey is refused, writing mode still turns on from the page, and nothing spins (CPU stays flat while the app idles with writing mode off).
- [ ] Start a game (or a listed program): hook and hotkey both come out; Fn+B does nothing (check it does not flip the page switch); when the game ends the shortcut works again and the suggestion choice is the one you saved (not ghost text).
- [ ] The tray: the Writing mode switch (checked while on), then Suggest automatically / Suggest when I press Tab (checked = saved choice, usable while off); no Off item; the tooltip says Writing mode, and "paused (game)" while a game runs.
- [ ] Suggestion choice survives: choose When I press Tab, turn writing mode off and on, play a game, restart Aether: it is still When I press Tab.
- [ ] Windows' own behaviour the tests cannot show: F13 pressed while the hook is going in or out, with the keyboard hook uninstalled by Windows (slow hook), and the toggle after the PC wakes from sleep.
