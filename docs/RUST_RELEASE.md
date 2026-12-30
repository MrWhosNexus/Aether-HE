# Shipping the Rust app as 0.7.2

Goal: people running the Python app (0.6.5) on Windows get the Rust app through the updater they
already have. Written 2026-12-22. The workspace tests and the installer job have run on
GitHub.

## Would the upgrade work as things stand?

**Not proven.** The things that blocked it in the repository are dealt with:

1. The ViGEmBus SHA-256 is pinned in `.github/workflows/rust.yml`.
2. The version is `0.7.2`.
3. `.github/workflows/rust.yml` reaches `main` with the merge of this branch. Until then there is
   nothing to run there.

The offline evidence says a 0.6.5 Windows install will see the release once it is marked latest,
download it, check it and run it. No one has done that upgrade on a real PC.

0.7.0 was published as a GitHub pre-release on 2026-12-28, which updaters ignore. 0.7.1 (actuation and writing mode fixes)
was published as the latest release on 2026-12-29. 0.7.2 puts the missing app icon into the Windows exe. Every build that is
handed out needs a higher number: a PC that has a version is never offered the same one again. Published as the latest
release, 0.7.2 is offered to 0.6.5, 0.7.0 and 0.7.1.

## What the 0.6.5 updater expects

From `updater.py` (unchanged since the `v0.6.5` tag):

| Item | Rule |
|---|---|
| Feed | `releases/latest` of this repository. Drafts and prereleases are not returned. |
| Version | The release tag (or name if there is no tag), without a leading `v`, cut at the first `-` or `+`, read as three numbers. It must be greater than `0.6.5`. |
| Windows asset | The first asset whose name contains `setup` and `.exe`, otherwise the first containing `.exe`. Name it `AetherHE-Setup.exe` and upload no other `.exe`. |
| Asset state | `uploaded` |
| URL | A download URL under this repository's `/releases/download/`, with no `..`, `\`, `?`, `#` or `@`. |
| Digest | GitHub's `digest` field (`sha256:<hex>`), checked together with the size. GitHub fills it in on upload. If it is missing, 0.6.5 checks the size only. |
| Install | Runs the file with `/SILENT /NOCANCEL` and quits. Windows shows a UAC prompt. |

The update starts at launch if the user turned on automatic updates, otherwise from
Settings, "Check for updates".

`installer-rust.iss` matches what is installed today: same `AppId` and folder, the exe is
installed as `AetherHE.exe`, the old `_internal` folder is removed, and the app is started again
after a silent install. Settings stay in `%LOCALAPPDATA%\AetherHE`; the Rust app keeps a one time
copy named `settings.json.pre-rust`.

The Rust updater in 0.7.0 is stricter for later releases: it refuses an asset that has no SHA-256.

## Rules that must not be broken

- **Leave `version.py` at `0.6.5`.** Publishing creates the tag `v0.7.2`, and that starts
  `release.yml`, which builds the Python app. With `version.py` at `0.6.5` its version check
  fails and it publishes nothing. **That red run is expected.** With `version.py` at `0.7.2` it
  would build the Python installer and upload it under the same name, over the Rust one.
- Do not run `release.yml` by hand with the tag `v0.7.2`.
- Do not copy the 0.6.5 macOS or Flatpak files onto the 0.7.2 release. Their version is 0.6.5:
  Flatpak users would reinstall it on every check, and Macs would refuse it.

## Before you start: what Mac and Linux users get

The Rust job builds Windows only. When 0.7.2 becomes the latest release:

- macOS and Flatpak installs of the Python app find no file for their system and stay on 0.6.5.
- The "Download the latest release" link in `README.md` leads to a page with no Mac or Linux
  download. Add a link to the `v0.6.5` release in the README and in the 0.7.2 notes, or accept
  that.

## Steps

### 1. Pin the ViGEmBus hash

Done on 2026-12-28. To check the pinned hash again, or to pin a new one, on a Windows PC download
`https://github.com/nefarius/ViGEmBus/releases/download/v1.22.0/ViGEmBus_1.22.0_x64_x86_arm64.exe`
and run:

```powershell
Get-Item .\ViGEmBus_1.22.0_x64_x86_arm64.exe | Select-Object Length
Get-AuthenticodeSignature .\ViGEmBus_1.22.0_x64_x86_arm64.exe | Format-List Status, SignerCertificate
Get-FileHash .\ViGEmBus_1.22.0_x64_x86_arm64.exe -Algorithm SHA256
```

The file is 6278576 bytes and its signature is `Valid`, signed by Nefarius Software Solutions
e.U. Continue only if both still hold. The hash goes into `VIGEMBUS_SHA256` in
`.github/workflows/rust.yml`.

### 2. Set the version

Done for 0.7.2:

1. `[workspace.package] version` in `rust/Cargo.toml` is `0.7.2`.
2. The lock file is updated to match, or the `--locked` build would stop
   (`cargo update --workspace --manifest-path rust/Cargo.toml`).
3. The default `MyAppVersion` in `installer-rust.iss` is `0.7.2`. The job passes the version
   from Cargo, so this only affects builds made by hand.
4. `tools/updater_compat` asserts that both files say `0.7.2`
   (`default_version_is_release`, `version_is_release`).

A build that still says `-dev` or `-rc` compares as equal to `0.7.2` and will never be offered the
final release. Do not hand such a build to anyone who should later update.

### 3. Get it onto main

Merge the branch to `main`, including `.github/` and `ui/tray_panel.html` (the raw HTML check now
covers that file). Wait for the `Rust` and `Validate submissions` checks to pass. Note the commit
SHA of `main`.

### 4. Build

```powershell
gh workflow run rust.yml --ref main
gh run watch
```

The run tests the workspace with `--locked`, builds the release exe, checks the ViGEmBus file,
compiles the installer with `/DRequireViGEm` and uploads the artifact `rust-windows-unsigned`.
It creates no release and no tag.

### 5. Test the artifact on a real PC

```powershell
gh run download <run-id> -n rust-windows-unsigned -D rust-0.7.2
Get-FileHash rust-0.7.2\AetherHE-Setup.exe -Algorithm SHA256
```

Compare the hash with `SHA256SUMS.txt`, and check the commit and version in `BUILD-INFO.txt`.
Then, on a PC that has 0.6.5 installed (this may wait for step 6 and use the pre-release asset,
which is the same file):

```powershell
rust-0.7.2\AetherHE-Setup.exe /SILENT /NOCANCEL
```

This is the command the old updater runs. Check that the app restarts, reports 0.7.2, keeps your
settings and autostart choice, that the gamepad still works, and that `_internal` is gone. Then go
through `docs/HARDWARE_TEST_CHECKLIST.md`.

### 6. Publish

Make a draft first, so nothing reaches users while you look at it. Upload only the setup file.

```powershell
gh release create v0.7.2 rust-0.7.2\AetherHE-Setup.exe --target <commit-sha> --title "AETHER HE 0.7.2" --draft --prerelease --notes-file <notes.md>
gh release view v0.7.2 --json isDraft,isPrerelease,assets
```

The asset must be named `AetherHE-Setup.exe`, have the size of the artifact file, and a `digest`
equal to `sha256:` plus its line in `SHA256SUMS.txt`. Then publish it as a pre-release, which
updaters ignore:

```powershell
gh release edit v0.7.2 --draft=false --prerelease
```

`release.yml` now runs for the new tag and fails at "Release tag must match version.py". Check
that the release still holds one asset with the same digest.

Install that asset over 0.6.5 on a real PC and make step 5's checks. Only when it passes, run:

```powershell
gh release edit v0.7.2 --prerelease=false --latest
```

This offers 0.7.2 to every 0.6.5 Windows user.

### 7. Confirm

After the switch to latest, on a second PC with 0.6.5, use Settings, "Check for updates", and install from there.

If something is wrong, mark `v0.6.5` as latest again (`gh release edit v0.6.5 --latest`). That
stops further upgrades. It does not downgrade anyone, because both updaters only move forward, so
a broken 0.7.2 is fixed by releasing 0.7.3.

## Verified and not verified

Checked offline on 2026-12-22:

- `tools/updater_compat` (14 tests) passes: the saved copies of earlier updaters, 0.6.5 included,
  treat `v0.7.2` as newer and pick `AetherHE-Setup.exe`. It uses made up release data and starts
  no installer.
- `tests/test_packaging.py` passes with the edited `release.yml`.

Not verified:

- The upgrade from 0.6.5 has not been done on a real PC: UAC prompt, closing the running app,
  restart, settings, autostart, ViGEmBus reinstall, per user installs.
- Hardware behaviour of the Rust app.
- Nothing is signed. Users see an unsigned publisher in the UAC prompt, and SmartScreen may warn
  on a manual download. The hash comes from the same place as the file.
- Inno Setup is installed by `choco` without a pinned version. `BUILD-INFO.txt` records which one
  was used.
- `SECURITY.md` does not yet describe this release path.
