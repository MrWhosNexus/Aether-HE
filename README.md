# Aether HE

**One open, local app for your Hall-effect keyboard. No account, no telemetry,
no bloat.**

Aether controls the lighting, actuation, Rapid Trigger, SOCD, macros and more on
Hall-effect keyboards, replacing the heavy, online-only or data-hungry apps that
ship with them. It runs entirely on your computer, it is free and open source
(GPL-3.0), and it grows one keyboard at a time with help from the people who own
them.

> ### → [**Download the latest release for Windows**](https://github.com/MrWhosNexus/Aether-HE/releases/latest)
> Windows: `AetherHE-Setup.exe`.
>
> **Mac or Linux?** Download [version 0.6.5](https://github.com/MrWhosNexus/Aether-HE/releases/tag/v0.6.5) instead:
> [macOS (Apple Silicon)](https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.6.5/AetherHE-macos-arm64.dmg) ·
> [Linux (Flatpak)](https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.6.5/AetherHE.flatpak).
> Newer versions are Windows only for now.
>
> Aether updates itself on launch (if you allow it) and checks every download's
> SHA-256 before running it.

![Aether HE Dashboard: today's key heatmap, connection, profile and game, actuation read back from the keyboard, actuation suggestions, lighting and status-on-keys](docs/media/aether-he-dashboard.webp)

## Why Aether

- **Yours, and local.** No sign-in, no cloud, no analytics, no ads. Settings and
  statistics stay in one folder on your PC. The app only goes online to check
  GitHub for updates and to fetch Discord's public list of game names
  ([what exactly](PRIVACY.md)).
- **Light.** One small native window instead of a browser-based vendor suite and
  its background services. Close it and it waits in the tray; your lighting
  keeps running.
- **Many keyboards, one app.** One app for every board, with the features each
  board has been checked for (see [Supported keyboards](#supported-keyboards)),
  including features the stock software never had.
- **Built with owners.** Send your board's details and a short capture, and its
  support gets built from that. Owners who want to go deeper decode features,
  port tools and add things their stock app lacks.
- **Open and checked.** GPL-3.0 source; community code is scanned and reviewed
  before it ships, and nothing a contributor sends is ever run automatically
  ([security](SECURITY.md)).

## What it does

| | |
|---|---|
| **Dashboard** | Today's heatmap, live key depth or each key's actuation point on one screen, with connection, profile, game, lighting and suggestions. |
| **Key statistics & Analytics** | Per-key presses, bottom-outs and depth over 1–30 days, filterable by game. Counts only: never what you type, the order of keys or when you pressed them. |
| **Actuation suggestions** | Spots keys you press too shallow or barely past the actuation point and suggests a better value. Nothing is written until you press Apply. |
| **Actuation & Rapid Trigger** | Per-key actuation point, RT press/release, dead band and switch profile, read back from the keyboard and drawn on every key. |
| **Travel Test & calibration** | Live depth of every key as you press, and guided calibration. |
| **Lighting** | All firmware modes plus multi-color, per-key host effects at up to 60 fps: Pressure (glow follows depth), Music (bars follow what your PC plays), Rain, Fireworks, zones and per-key paint. |
| **Status on keys** | CPU, RAM and GPU load and a Pomodoro timer as bars on the key rows. |
| **Game profiles** | Detects a running game and switches to the profile you picked for it, then back when you quit. |
| **SOCD, remap, macros** | SOCD pairs (incl. last-input-wins), key remaps and firmware macros that work with the app closed. |
| **Virtual gamepad** | Hall-effect travel as Xbox 360 sticks and triggers (ViGEmBus on Windows, uinput on Linux; not available on macOS). |
| **Writing mode** | Word suggestions and typo fixes in every program (as you type, or when you press Tab), done by a keyboard hook inside Aether while you switch it on: off by default and off while a game runs. One switch on the Writing page or in the tray menu. On the WIN 60 HE only, Fn+B switches it too (set up on its Fn layer the first time you turn it on) and its own key feel applies while it is on; your keys are put back exactly as they were. Boards that take host effects go calm while it is on (a soft steady white, no effects), then get their lighting back; the 2.4 GHz dongles do not. On other boards the Writing page says what is not available. Typed text is never saved or sent. Windows can silently drop a keyboard hook that was too slow, then writing mode shows on but does nothing: switch it off and on again. Windows, Rust app only. |
| **Tray & mini mode** | Runs from the tray with a small effect panel; optional start-minimized. |

## Screenshots

### Analytics: which keys you use, and how deep, per game
![Aether HE Analytics: key heatmap with a game filter, overview totals, presses per day and actuation suggestions](docs/media/aether-he-analytics.webp)

### Lighting: firmware modes and host-streamed effects
![Aether HE Lighting: live keyboard, per-key paint, 20+ modes, color palette and effect preview](docs/media/aether-he-lighting.webp)

### WIN 68 HE: the full 68-key board, actuation read back per key
![Aether HE Actuation on an Aula WIN 68 HE: all 68 keys with their actuation points, travel, dead band and switch settings](docs/media/aether-he-actuation-win68.webp)

### Gamepad: Hall-effect travel as a controller
![Aether HE Gamepad tab: enable, axis mapping and driver install](docs/media/aether-he-gamepad.png)

<sub>Screenshots use demo data.</sub>

## Supported keyboards

<!-- BOARDS:START -->
| Keyboard | Switches | Lighting | Actuation | Status |
|----------|----------|----------|-----------|--------|
| Aula Win60 HE | Hall-effect | ✅ | ✅ | Supported: tested on the maintainer's keyboard |
| Aula MINI 60 HE PRO (wired) | Hall-effect | ✅ | ✅ | Supported: tested on the maintainer's keyboard (#6) |
| Aula MINI 60 HE PRO (2.4 GHz dongle) | Hall-effect | ✅ | ✅ | Supported: tested on the maintainer's keyboard over RF; firmware effects only, no host streaming (#6) |
| Aula WIN 68 HE | Hall-effect | ✅ | ✅ | Supported, reported by owners (#12, #20, #27); not tested by the maintainer |
| AULA F75 HE (wired) | Hall-effect | 🚧 | 🚧 | Preview: a contributor drove this board with their own software, not with Aether; no live travel; dead zones and macros need `AETHER_EXPERIMENTAL=f75` |
| AULA F75 HE (2.4 GHz dongle) | Hall-effect | 🚧 | 🚧 | Preview, as the wired F75; firmware effects only, no host streaming |
| Aula WIN 68 HE Max | Hall-effect | 🚧 | 🚧 | Preview: lighting matches the vendor driver byte for byte (#7); the rest was run by a contributor from their own build, not from Aether; live travel needs `AETHER_EXPERIMENTAL=magnet` |
| **Your board?** | — | — | — | **[Submit it →](https://github.com/MrWhosNexus/Aether-HE/issues/new?template=add-a-board.yml)** |

**Recognised, but not drivable yet.** Aether identifies these boards, names them and draws their layout, but has no verified protocol for them — lighting and actuation stay switched off and they are not offered as selectable options anywhere in the app: **Aula KP-TE153** (Recognised and drawn from the vendor's own 69-key UK ISO layout, and it shares the Win60's protocol by USB identity — but no physical KP-TE153 has ever been driven by Aether, and the ISO PRCS hidCode remap leaves SOCD unverified for it. Not offered as a selectable board.), **Aula MINI60HE Max** (lighting decoded from a capture (#4), never proven on hardware; everything else is refused), **Aula MINI 60 HE PRO (alt PID 0x80B2)** (second hardware revision, no capture of its own (#6)), **Aula MINI 68 HE** (listed by the vendor driver, no capture), **Aula MINI 68 HE PRO** (listed by the vendor driver, no capture), **Aula MINI68 HE MAX** (listed by the vendor driver, no capture), **Aula MINI60HE / MINI68HE MAX (2.4 GHz dongle)** (different transport from the decoded wired boards, no capture), **Aula Win60 HE Max** (layout added, needs captures (#5)), **Aula WIN 60 HE Pro** (SayoDevice silicon (8089:0009). protocol_sayo reproduces the contributor's captures byte-for-byte, but nobody working on Aether owns this board, so no frame from Aether has ever reached one. Recognised, named and drawn; not offered.), **Aula F75 Tri-Mode** (in the registry, needs captures (#8)).
<!-- BOARDS:END -->

> This table is generated from [`data/boards.json`](data/boards.json)
> (`python tools/gen_boards_table.py --write`).

## Add your keyboard

**Own a Hall-effect or RGB keyboard Aether doesn't drive yet? Send its data.**
It takes a few minutes and no coding.

1. Open the **[Add-a-keyboard form](https://github.com/MrWhosNexus/Aether-HE/issues/new?template=add-a-board.yml)**,
   or use **Settings → Submit a board** in the app (it records a short,
   read-only capture and opens a pre-filled issue; don't type anything private
   while it records, the file is public).
2. Include the exact model, USB VID:PID, the vendor software you use, and a
   top-down photo. Captures of lighting or actuation changes made in the vendor
   app speed things up a lot.
3. Support gets built from your data and goes out as *bring-up*; you test it,
   and it becomes *supported* once it works on your board.

Want to go further? Decode features, write packet builders and layouts, add
features your stock software lacks, and help test other owners' boards. Read
**[CONTRIBUTING.md](CONTRIBUTING.md)** (GPL-3.0 with a DCO sign-off; no vendor
code, only your own work) and [docs/SUBMIT_A_BOARD.md](docs/SUBMIT_A_BOARD.md).

<details>
<summary>Board-draft bot (maintainers)</summary>

`.github/workflows/board-bot.yml` drafts board support from a submission with an
AI model (MiniMax), **only** when a maintainer adds the `bot-draft` label to the
issue. The run is bound to the issue text as it was when labelled, follows only
immutable GitHub uploads, and opens a draft PR that commits **data only** (a
registry entry with no driver, plus the layout); the drafted adapter is shown in
the PR body as text for a human to review and port. It never merges. Setup: repo
secret `MINIMAX_API_KEY`.
</details>

## Install: Windows

1. Download **`AetherHE-Setup.exe`** from
   [Releases](https://github.com/MrWhosNexus/Aether-HE/releases) and run it.
   The installer shows the license and notices, installs to
   `Program Files\AetherHE`, adds shortcuts and an uninstaller, and can install
   the ViGEmBus driver for the virtual gamepad.
2. Launch Aether and connect your keyboard from the top-right button.

Portable (version 0.6.5 only): [`AetherHE-windows.zip`](https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.6.5/AetherHE-windows.zip), extract anywhere and run `AetherHE.exe`.

<details>
<summary>Build from source</summary>

```bat
py -3.12 -m venv venv-web
venv-web\Scripts\pip install -r requirements.txt pyinstaller
build_installer.bat
```

Produces `dist\AetherHE-Setup.exe`, `dist\AetherHE\AetherHE.exe` and
`dist\AetherHE-windows.zip` (Inno Setup 6 needed for the installer:
`winget install JRSoftware.InnoSetup`). Run from source with `run.bat`.
</details>

## Install: Linux

**Flatpak (recommended):** download [`AetherHE.flatpak`](https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.6.5/AetherHE.flatpak) (version 0.6.5), then:

```sh
flatpak install --user flathub org.gnome.Platform//49      # if not present
flatpak install --user AetherHE.flatpak                    # the file you downloaded
flatpak run io.github.mrwhosnexus.AetherHE
```

Install the udev rules on the host as well (step 3 below).

<details>
<summary>From source (no Flatpak)</summary>

Tested on CachyOS / Arch; any distro with GTK 3, WebKit2GTK and Python 3.10+.

```sh
# 1. System deps (Arch / CachyOS; adjust for your distro)
sudo pacman -S python python-gobject webkit2gtk libusb

# 2. App venv (--system-site-packages so the GTK bindings resolve)
python -m venv --system-site-packages venv-web
venv-web/bin/pip install -r requirements.txt

# 3. udev: device access + uinput (gamepad) without sudo
sudo cp 99-aula.rules 99-uinput.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
sudo usermod -aG input "$USER"       # then log out and back in

# 4. Run
./run.sh
```

Build the Flatpak: `flatpak run org.flatpak.Builder --force-clean --user --install --repo=flatpak/repo flatpak/build-dir flatpak/io.github.mrwhosnexus.AetherHE.yml`.
</details>

## Install: macOS

Apple Silicon (arm64). The build is ad-hoc signed and **not notarized**.

1. Download [`AetherHE-macos-arm64.dmg`](https://github.com/MrWhosNexus/Aether-HE/releases/download/v0.6.5/AetherHE-macos-arm64.dmg) (version 0.6.5), open it and drag
   **AetherHE** to **Applications**.
2. First launch: right-click the app and choose **Open** (a double-click is
   refused for an unnotarized app).

From source: `python3 -m venv venv-web && venv-web/bin/pip install -r requirements.txt`,
then `./run.command`. Build the app yourself with `./build_macos.sh` (`--release`
also produces the DMG and the update zip).

Two things differ on macOS:

- **If the keyboard will not open**, check **System Settings > Privacy & Security >
  Input Monitoring** and relaunch. The Win60's config interface needs no grant
  (measured), but macOS reports a permission refusal and "another app holds the
  device" identically, so Aether names both.
- **Only one copy runs at a time.** Launching Aether again (or turning on
  *Start at login*) brings the running copy forward instead of starting a second.
- **There is no Gamepad tab, and nothing to install.** A virtual controller
  needs Apple's restricted `com.apple.developer.hid.virtual.device` entitlement,
  which Apple grants on individual request only. Lighting, actuation, rapid
  trigger, SOCD and the effects are unaffected.

Hardware-verified on the Aula Win60 HE (macOS 26.5, Apple Silicon): connect,
firmware lighting, host-streamed effects, per-key RGB read-back, keymap
snapshot and the live travel stream. Tray residency, game detection and the
music visualizer are Windows-only.

## Updates

**Settings → Updates** (or on launch, if enabled) checks GitHub Releases. On
Windows the installer runs silently and relaunches Aether; on Flatpak the bundle
is installed on the host, then restart. Downloads come only from this
repository's releases, only move forward to a newer version, and are verified
against GitHub's SHA-256.

**On macOS** the app is replaced in place when it runs from a writable folder
such as /Applications:

1. The update zip is unpacked next to the app and checked before anything moves:
   code signature, bundle id, version and CPU architecture.
2. Aether quits; a small helper swaps the new app in and reopens it.
3. The previous version is kept until the new one reports that its window is up
   (90 s). If it never does, the helper stops it, puts the previous version back
   and reopens that.
4. A version that failed to install is not retried automatically; **Settings →
   Updates** (or *Try again*) retries it by hand. The log is in
   `~/Library/Caches/AetherHE/updates/update.log`.

If Aether runs from the DMG, a translocated location or a folder it cannot write
to, it downloads the update and tells you to move the app to /Applications first.
The build is ad-hoc signed, so macOS may ask for **Input Monitoring** again after
an update; the Win60's config interface needs no grant.

<details>
<summary>Cutting a release (maintainer)</summary>

Bump `version.py` (and `installer.iss`, the Flatpak metainfo), then
`git tag vX.Y.Z && git push origin vX.Y.Z`. `.github/workflows/release.yml`
first checks that the tag is exactly `v` + `version.py` (a mismatch would publish
a macOS update every client refuses, so every build stops), then builds the
Windows installer, the Flatpak, and the macOS DMG + update zip
(`AetherHE-macos-arm64.dmg` / `.zip`, published together or not at all), and
publishes them on the release.
</details>

## Privacy, security and legal

- **[PRIVACY.md](PRIVACY.md):** everything Aether stores and every network
  request it makes.
- **[SECURITY.md](SECURITY.md):** how to report a vulnerability, and how
  updates, submissions and contributions are protected.
- **[NOTICE.md](NOTICE.md):** Aether is an independent project, **not
  affiliated with or endorsed by Aula or any keyboard maker**. It is provided
  **without warranty**: writing settings to a keyboard carries risk, and
  boards marked bring-up or experimental are unverified. Some games and
  tournaments **ban SOCD / Snap Tap, Rapid Trigger, macros or remaps**;
  following their rules is up to you.
- **[AI_DISCLOSURE.md](AI_DISCLOSURE.md):** much of Aether is written with AI
  assistance under human direction and review. No AI runs inside the app.
- **[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md):** bundled open-source
  components and their licenses.

## Architecture

- **`app_web.py`**: pywebview shell and the `Api` bridge exposed to the UI as
  `window.pywebview.api` (connect, lighting, actuation, SOCD, remap, macros,
  calibration, gamepad, statistics, games, overlays, updates).
- **`drivers/`, `protocol*.py`**: per-board drivers and packet builders, chosen
  from a fixed table by `data/board_registry.json`.
- **`device_state.py`**: `KeyMap` (key index ↔ design code ↔ position, mapped by
  key name), the live travel reader and the calibration reader.
- **`effects.py`**: host-driven per-key effect engine (up to 60 fps).
- **`telemetry.py`, `analytics.py`**: per-key counters and the suggestions
  built from them (counts only).
- **`games.py`, `overlays.py`, `music.py`, `tray.py`**: game profiles, status on
  keys, the music visualizer and tray residency.
- **`gamepad.py`**: key travel → virtual gamepad (uinput / ViGEmBus).
- **`ui/runtime_src/`**: React/Tailwind source, precompiled into
  `ui/index_runtime.html` by `build_runtime.py` (no Node, nothing loaded from
  the internet).

<details>
<summary>Aula Win60 HE protocol cheat-sheet (verified on hardware)</summary>

- **Lighting (cmd 7):** `[5]=mode, [6]=bri, [7]=speed, [8:10]=fg, [11:13]=bg,
  [14]=dir, [15]=fullColor, [16]=power`. Modes: static 0, breath 1, wave 2,
  neon 3, radar 4, reactive 6, aurora 7, ripple 8, twinkle 9, custom 10,
  cross 11, speed-respond 12, auto-ripple 14, striation 15, fireworks 16.
  Direction: right 0, left 1, up 2, down 3, spread 4, gather 5.
- **Per-key RGB (cmd 9):** 396-byte table in 54-byte pages.
- **Actuation (cmd 33):** mode 0 fixed, 12 Rapid Trigger, 13 RT with separate
  press/release; 0.01 mm units, 0.08–3.4 mm. Travel stream:
  `idx = r[7]*22 + r[8]`, `depth = (r[9] | r[10]<<8) / 100`.
- **Calibration:** cmd 33 sub `r[6] ∈ {8, 15}`; calibrated-key bitmask in `r[8:30]`.
  Status `r[7]`: 1 in progress, 0 done, 2 or 4 failed (the vendor's
  `alertCalibrationFail`); a fail code after done is ignored.
- **SOCD (PRCS):** the model byte on the wire is zero-based, 0–3; the app's
  Model 1–4 is converted in the Win60 driver only (MINI 60 and magnet boards
  take 1–4). Saved profiles from earlier versions are renumbered once so each keeps
  what it actually did.
- **Macros (cmd 25):** 10 slots × 256 B; bound to a key through the base keymap.
</details>

## License

Aether HE is free software under the **GNU General Public License v3.0 or
later**: see [LICENSE](LICENSE). Copyright (C) 2026 MrWhosNexus and the Aether
HE contributors.
