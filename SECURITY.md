# Security policy

## Reporting a vulnerability

Please **do not** open a public issue for a security problem.

Report it privately through GitHub:
[**Report a vulnerability**](https://github.com/MrWhosNexus/Aether-HE/security/advisories/new).
If that link is not available, open an issue that says only "security contact
request" (no details) and the maintainer will reach out.

Include what you found, how to reproduce it, and which version you used. You
will get an acknowledgement as soon as possible; fixes ship in a new release,
and reporters are credited unless they prefer not to be.

## Supported versions

Only the **latest release** receives security fixes. The app updates itself on
launch (if you allow it) and verifies every update's SHA-256 against the
GitHub release before running it.

## In scope

- The desktop app and its updater, the local service (`service/`), the
  installer, and the repository's GitHub Actions workflows.
- Anything that lets a web page, a board submission, a contribution or another
  local program make Aether run code, write to a keyboard, read files, or send
  data off the computer.
- Any way Aether could record or leak what a user types (see
  [PRIVACY.md](PRIVACY.md)).

## How Aether is protected

- **Updates** are downloaded only from this repository's GitHub releases and
  checked against GitHub's published SHA-256; the app ignores any download
  link or checksum supplied by its own UI.
- **The app window** runs only the interface bundled with the app (no remote
  scripts, styles or fonts), and UI source may not use raw-HTML rendering
  (enforced in CI), so board names and layouts from submissions are always
  shown as plain text.
- **Board submissions and contributed code are never run** by automation. CI
  only parses contributed protocol and driver code
  ([tools/scan_contrib.py](tools/scan_contrib.py)), which rejects network,
  process, native, file and dynamic-code access. The AI board-draft bot runs
  only when a maintainer approves an issue, is bound to the issue text that
  was approved, and commits data files only.
- **Release, updater, installer and CI files** require the owner's review
  ([.github/CODEOWNERS](.github/CODEOWNERS)).
- The local service binds to `127.0.0.1` only.

## Aether Capture (problem reports)

The separate diagnostic tool (`capture_tool/`, Windows only) writes to a
keyboard only if all of these hold, and otherwise only reads:

- **Let the tool ask the board read-only questions** is ticked (it is by
  default; untick it to keep the capture passive; `--cli` sends nothing);
- the picked device's USB product string matches its registry entry. VID:PID
  alone is not enough, and boards whose entry has no `productString` (including
  the wired MINI 60 HE PRO) are never written to;
- Aether is not running, and exactly one such board is attached.

What is then sent:

- the driver's `DIAG_PROBES` allowlist. Win60 protocol: `device_info`,
  `read_init_info`, `read_max_trigger_travel`, `read_switch_list`. MINI 60:
  `get_lighting`, `get_actuation`. Every other driver: none, so nothing is sent;
- on boards with a live travel stream, the frames that turn it on for the
  capture and off again when it stops.

Every frame passes a guard before it reaches the device: factory reset, trigger
reset, calibration start and flash are refused, and feature reports are never
sent.

Limitation: if Aether runs as administrator and the tool does not, the tool
reports it as not running. Close Aether first.

A diagnostic zip from someone else is untrusted input.
[tools/diag_report.py](tools/diag_report.py) reads it in memory and strips
control characters from what it prints; do not extract or open it by hand.

Static checks are a filter in front of human review, not a sandbox. Treat
builds from forks as untrusted, and install Aether only from this repository's
releases.
