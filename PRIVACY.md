# Privacy

**Short version:** Aether runs on your computer, keeps its data on your
computer, and sends nothing about you or your typing to anyone. There is no
account, no analytics, no telemetry, no ads and no AI service in the app.

This page lists everything Aether stores and every time it uses the network.
If the code ever does something this page doesn't describe, that is a bug:
please report it (see [SECURITY.md](SECURITY.md)).

## What Aether stores, and where

Everything lives in one folder:
Windows `%LOCALAPPDATA%\AetherHE`, Linux `~/.config/AetherHE`
(Flatpak: inside the app's sandbox).

| What | File | Contents |
|---|---|---|
| Settings and profiles | `settings.json` | Your lighting, actuation, SOCD, macros names, game-to-profile mapping, overlay and app preferences. |
| Key statistics | `stats/YYYY-MM-DD.json` | **Counts per key per day only**: presses, bottom-outs, a depth histogram, shallow/barely-actuated counts, summed time-to-peak. If you map games, the same counts are also kept per detected game. **Never** the order of keys, any text, or when a key was pressed. Kept 90 days, then deleted automatically. |
| Typing assist switch, settings and restore records | `settings.json` (`typing`, `writing`) | Whether writing mode is on, your choices in the *Writing* section (suggestion choice, lights, Enter guard, shortcut keys, key feel), and what Aether needs to put your keyboard back as it was (the key assignments of the mode-switch key, and the actuation and lighting it replaced while the assist runs). **Never** any text. |
| Games list cache | `games/detectable.json` | Discord's public list of game executables (see below). |
| Board submissions you create | `submissions/` | Only when you use *Settings → Submit a board* (see below). |
| Log | `aether.log` (rotated) | Written by the Python app only (macOS, Linux, and Windows up to 0.6.5): errors and connection events. No keystrokes, no game names. The Rust app for Windows writes no log file. |
| Downloaded update (Windows) | `updates/` | The installer of an update you accepted, removed the next time the app starts. |
| Web view data | `webview/` | The app window's own browser profile (no browsing happens in it). |

Key statistics can be switched off and cleared at any time in *Settings*.
Deleting the folder removes everything Aether has stored.

### Things Aether processes but never stores

- **Live key travel** from the keyboard: used for the Travel Test, lighting
  effects and the counts above, then discarded.
- **Running programs**: game detection (Windows) compares the names of running
  programs with the games list, on your computer only. Only the matched game's
  name is used, to pick a profile and to label statistics; the list of your
  programs is never stored or sent.
- **System load** (CPU, RAM, GPU) for the status-on-keys bars.
- **Audio** for the Music effect: what your PC is playing is analysed in memory,
  a few milliseconds at a time, and never recorded.

### Writing mode (off until you switch it on)

The *Writing* section offers word suggestions and typo fixes in every program (Windows only). To do that, while it
is on, Aether installs a Windows **keyboard hook**: it sees every key you press in every program, including the
keys of passwords you type, and it can type for you (the suggestion you accept with Tab, a typo fix). Everything is
decided on your computer by a small built-in model; what you type is kept in memory only as long as a suggestion needs it,
and forgotten as soon as you switch to another window or field. Text that is forgotten is also overwritten with zeros
in the assist's memory, not only marked as unused. In a password field the assist does nothing: the keys
pass through untouched and are not kept at all (Aether checks the field's password flag, through Windows UI Automation
for browsers and modern apps, after each focus change; until it knows, it treats the field as a password field). What you type is
never written to disk, never logged, never printed and never sent anywhere. Nothing about it is stored except the
switch, your settings for it and the restore records above.

What the overwriting does not cover: the text the assist is still using (up to the last 512 characters of the message
being written, until you send it, leave the field or switch Writing mode off) is in memory as ordinary text. Small
short lived copies made while the assist works or types a suggestion may stay until the program reuses that memory, and
Windows and the program you type into keep their own copies, which Aether cannot erase. Windows may also have written
parts of memory to its page file or hibernation file. If Aether crashes, Windows Error Reporting may
collect a report that includes some of its memory, and may send it to Microsoft, depending on your Windows settings.
When writing mode starts, Aether asks Windows to leave one part of its memory (the heap) out of such reports. This does
not stop reports, and the text the assist is using is not kept on the heap, so do not rely on it to keep typed text out
of a report. The request lasts only while Aether is running and changes no Windows setting. A debugger, Task Manager or
a tool set up by an administrator can also save a copy of the memory.

It is off by default, off while a game runs, and taken out first when you turn
it off or quit Aether. Windows itself can drop a low-level keyboard hook that was too slow to answer, without telling
Aether; the assist may then look on in the app while it does nothing, until you switch it off and on again. See
`docs/HARDWARE_TEST_CHECKLIST.md` for the behaviours still to be checked on real
hardware (password fields, elevated windows, anti-cheat software).

## When Aether uses the network

| When | Where | What is sent |
|---|---|---|
| Checking for updates (on launch if you allow it, or *Check for updates*) | `api.github.com` | A standard request for the latest release of this project. |
| Installing an update | `github.com` release downloads | A file download, verified against GitHub's published SHA-256 before it runs. |
| Game detection, at most weekly | `discord.com` (public list of detectable games) | A standard request for that public list. Nothing about you or your games. |

Like any web request, these reveal your IP address to the server (GitHub or
Discord), under that company's own privacy policy. Aether adds no identifiers,
cookies or tracking.

The app's interface itself loads nothing from the internet. The optional local
service (`service/`) listens on `127.0.0.1` only and is not reachable from
other computers.

## Submitting a board

*Settings → Submit a board* is the only feature that prepares data meant to be
shared, and only you can share it:

1. Aether records, for the few seconds you choose, the **raw reports your
   keyboard sends**, plus the board's USB identity (vendor/product ID, product
   name, interface list) and the details you type in.
2. Because it records **which keys you press and when**, do not type passwords
   or anything private while capturing. The app warns you on that screen.
3. The file is saved in `submissions/`, and Aether opens a pre-filled GitHub
   issue in your browser. **You** decide whether to attach the file and post it.
   Issues on GitHub are **public**.

Captures and photos posted to the project's issues may be used to add support
for that board, and parts of them (as decoded packets) may appear in this
repository's tests and notes.

## Original-state backup

Before the first change Aether makes to a WIN60 HE, WIN 68 HE or KP-TE153
keyboard, it reads back what the keyboard can report and saves that as the
keyboard's original state. *Settings → Restore original state* can write it
back later.

- **What is saved:** the base and Fn key layers, the 10 macro slots, per-key
  actuation and rapid-trigger settings, dead-band and switch tables, both
  per-key colour tables and which one is active, and the firmware string and
  build date.
- **Can contain your input:** macro slots may hold text you recorded, and the
  key layers show which keys do what.
- **Where:** `<user data folder>\backups\<board>[-<8 hex of a hash of the serial>]\original.json`
  (the Aether folder described above). Before each restore, a
  `safety-<time>.json` copy of the present state is written next to it.
- **Never overwritten or deleted by the app.** A SHA-256 of its content is
  checked every time it is read.
- **Local only.** It is never logged (log lines name tables and key numbers
  only), never sent anywhere, and not included in board submissions or update
  checks.
- **Not saved:** lighting mode, colour, brightness and speed, SOCD pairs and
  the polling rate, because the keyboard cannot report them.
- **To delete it,** delete the `backups` folder. This is safe: Aether takes a
  new original at the next first change, which reflects the keyboard's state
  at that moment, not the factory state.
- MINI 60, magnet and unsupported boards are not backed up yet. Their first
  change is written without a snapshot.

## Children

Aether is a hardware utility and does not knowingly collect data from anyone.

## Changes

Changes to this page are made in the public repository, so its history shows
every revision.
