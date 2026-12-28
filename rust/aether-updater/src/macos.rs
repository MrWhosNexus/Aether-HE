//! macOS in-place bundle staging, verification, detached swap helper, and health markers.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::transport::{EnvProbe, ProcessRunner, RunningChild};

pub const MACOS_BUNDLE_ID: &str = "io.github.mrwhosnexus.AetherHE";
pub const MACOS_EXIT_TIMEOUT: u64 = 60;
pub const MACOS_HEALTH_TIMEOUT: u64 = 90;
pub const MACOS_OPENER: &str = "/usr/bin/open";
pub const MACOS_STAGE_PREFIX: &str = ".AetherHE-update-";

pub const MACOS_ARCH_TAGS: &[&str] = &[
    "arm64",
    "aarch64",
    "x86_64",
    "amd64",
    "intel",
    "universal2",
];

/// Embedded `/bin/sh` swap helper script, verbatim from `updater.py`.
pub const MACOS_SWAP_HELPER: &str = r##"#!/bin/sh
# AETHER HE update helper - written and started by updater.py, deletes itself.
PID="$1"; APP="$2"; NEW="$3"; BACKUP="$4"; TIMEOUT="$5"; LOG="$6"; OPENER="$7"; STAGE="$8"
FAILMARK="$9"; VERSION="${10}"; HEALTH="${11}"; HEALTHWAIT="${12:-90}"; PIDFILE="${13}"
# Where the app's own executables live. Only ever COMPARED against (see
# is_ours) - nothing in the bundle is run from here.
EXEDIR="$APP/Contents/MacOS/"
exec >>"$LOG" 2>&1
say() { echo "$(date '+%Y-%m-%d %H:%M:%S') swap[$$]: $*"; }
relaunch() {
  [ -n "$OPENER" ] || return 0
  "$OPENER" "$APP"
}
record_failure() {
  [ -n "$FAILMARK" ] && echo "$VERSION" > "$FAILMARK"
}
unchanged() {
  # No swap was attempted and the installed app is exactly as it was. This
  # writes no record itself: for exits 3 and 4 that is not a failed install
  # of $VERSION, so the next attempt (on launch or on a click) is free to
  # try. Exit 5 records its own failure before coming here.
  rm -rf "$STAGE"
  say "exit $1"
  exit "$1"
}
finish() {
  rm -rf "$STAGE"
  # A failure is recorded so an app set to update on launch does not download,
  # quit, fail and relaunch in a loop; a success clears an older record.
  if [ "$1" -ne 0 ]; then record_failure
  elif [ -n "$FAILMARK" ]; then rm -f "$FAILMARK"; fi
  say "exit $1"
  exit "$1"
}
restore() {
  # Put the previous bundle back. The backup is only ever deleted (by finish)
  # once it is back in place - if it cannot be restored it is left where it is.
  if [ -e "$APP" ] || [ -L "$APP" ]; then
    mv "$APP" "$STAGE/rejected.app" || rm -rf "$APP"
  fi
  if [ -e "$APP" ] || [ -L "$APP" ]; then
    # Something is still at $APP. `mv "$BACKUP" "$APP"` would now move the
    # previous version INSIDE it instead of replacing it - leave it alone.
    say "ROLLBACK BLOCKED - $APP could not be moved away or removed; the previous version is intact at $BACKUP"
    record_failure
    exit 11
  fi
  if mv "$BACKUP" "$APP"; then
    say "previous version restored"
    # On record BEFORE the previous version starts: it checks for updates as
    # it launches, and must already find this one marked as failed.
    record_failure
    relaunch
    finish "$1"
  fi
  say "ROLLBACK FAILED - the previous version is at $BACKUP"
  record_failure
  exit 9
}
wait_healthy() {
  # The new app writes $HEALTH once its window and bridge are up. `open`
  # returning 0 only says launchd accepted the request - an app that crashes
  # at import still gets that far. No opener (nothing was launched): nothing
  # to wait for.
  [ -n "$OPENER" ] && [ -n "$HEALTH" ] || return 0
  n=$((HEALTHWAIT * 5)); j=0
  while [ ! -e "$HEALTH" ]; do
    [ "$j" -ge "$n" ] && return 1
    j=$((j + 1)); sleep 0.2
  done
  return 0
}
is_ours() {
  # True only for a LIVE process whose executable is inside the bundle at
  # $APP. A pid read from a file proves nothing by itself: the file can be
  # stale, and the number may by now belong to something else entirely.
  kill -0 "$1" 2>/dev/null || return 1
  exe=$(/bin/ps -p "$1" -o comm= 2>/dev/null) || return 1
  case "$exe" in
    "$EXEDIR"*) return 0 ;;
  esac
  return 1
}
our_pids() {
  # Every process running from inside the bundle, found by executable path.
  # This is what finds an app that hung before it could write its pid.
  /bin/ps -axo pid=,comm= 2>/dev/null | while read -r p exe; do
    case "$exe" in
      "$EXEDIR"*) echo "$p" ;;
    esac
  done
}
wait_gone() {
  # Wait up to $1 ticks of 0.2s for every pid in $TARGETS to be gone.
  k=0
  while :; do
    alive=""
    for t in $TARGETS; do
      kill -0 "$t" 2>/dev/null && alive="$alive $t"
    done
    [ -z "$alive" ] && return 0
    [ "$k" -ge "$1" ] && return 1
    k=$((k + 1)); sleep 0.2
  done
}
stop_new() {
  # Stop the new app before its bundle is moved away, and wait until it is
  # really gone: it holds the single-instance lock, and `open` on a bundle
  # whose process is still dying just activates that process. Only processes
  # that ARE this app (is_ours) are ever signalled. Returns non-zero when a
  # process it identified as ours is still there after the bounded waits -
  # including when ps stopped answering and it can no longer be told apart.
  # Nothing identified returns 0.
  TARGETS=""
  for t in $(our_pids); do TARGETS="$TARGETS $t"; done
  NEWPID=""
  [ -n "$PIDFILE" ] && [ -f "$PIDFILE" ] && NEWPID=$(cat "$PIDFILE" 2>/dev/null)
  case "$NEWPID" in
    ''|*[!0-9]*) NEWPID="" ;;
  esac
  if [ -n "$NEWPID" ]; then
    if [ "$NEWPID" -gt 1 ] 2>/dev/null && is_ours "$NEWPID"; then
      case " $TARGETS " in
        *" $NEWPID "*) ;;
        *) TARGETS="$TARGETS $NEWPID" ;;
      esac
    else
      say "pid $NEWPID from the launch file is not a running copy of this app - not signalling it"
    fi
  fi
  if [ -z "$TARGETS" ]; then
    say "no running copy of the updated app was found - nothing to stop"
    return 0
  fi
  for t in $TARGETS; do
    kill "$t" 2>/dev/null && say "stopped the updated app (pid $t)"
  done
  if wait_gone 25; then say "the updated app has exited"; return 0; fi
  for t in $TARGETS; do
    if is_ours "$t"; then kill -9 "$t" 2>/dev/null; say "killed the updated app (pid $t)"; fi
  done
  if wait_gone 25; then say "the updated app has exited"; return 0; fi
  say "the updated app is still running after kill -9 (pids:$TARGETS)"
  return 1
}

say "updating $APP (waiting for pid $PID)"
ticks=$((TIMEOUT * 5)); i=0
while kill -0 "$PID" 2>/dev/null; do
  if [ "$i" -ge "$ticks" ]; then
    say "the app is still running after ${TIMEOUT}s - update abandoned, nothing was changed"
    unchanged 3
  fi
  i=$((i + 1)); sleep 0.2
done

if [ ! -d "$NEW" ] || [ ! -d "$APP" ]; then
  say "the staged update or the installed app is missing - nothing was changed"
  relaunch
  unchanged 4
fi
rm -rf "$BACKUP"
if ! mv "$APP" "$BACKUP"; then
  say "could not move the installed app aside - nothing was changed"
  # Likely to be refused again next time: on record (before the app is
  # reopened) so update-on-launch does not loop on it.
  record_failure
  relaunch
  unchanged 5
fi
if ! mv "$NEW" "$APP"; then
  say "could not move the update into place"
  restore 6
fi
if ! /usr/bin/codesign --verify --deep --strict "$APP"; then
  say "the installed update failed verification"
  restore 7
fi
[ -n "$HEALTH" ] && rm -f "$HEALTH"
[ -n "$PIDFILE" ] && rm -f "$PIDFILE"
if ! relaunch; then
  say "the updated app could not be opened"
  restore 8
fi
if ! wait_healthy; then
  say "the updated app did not report that it started within ${HEALTHWAIT}s"
  if ! stop_new; then
    # Its bundle must not be moved out from under a running copy, and the
    # previous version cannot start while that copy holds the instance lock.
    say "ROLLBACK NOT ATTEMPTED - the updated app could not be stopped; no bundle was moved, the previous version is intact at $BACKUP"
    record_failure
    say "exit 12"
    exit 12
  fi
  restore 10
fi
say "update installed"
finish 0
"##;

static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Error raised when a staged macOS bundle fails verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateRejected(pub String);

impl std::fmt::Display for UpdateRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub fn macos_arch_aliases(arch: &str) -> BTreeSet<String> {
    match arch {
        "arm64" => ["arm64", "aarch64"].into_iter().map(str::to_string).collect(),
        "x86_64" => ["x86_64", "amd64", "intel"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        other => [other.to_string()].into_iter().collect(),
    }
}

pub fn macos_cache_dir_for(home: &Path) -> PathBuf {
    home.join("Library").join("Caches").join("AetherHE").join("updates")
}

pub fn ensure_macos_cache_dir(home: &Path) -> io::Result<PathBuf> {
    let d = macos_cache_dir_for(home);
    fs::create_dir_all(&d)?;
    Ok(d)
}

/// Resolve `<bundle.app>/Contents/MacOS/<exe>` to `<bundle.app>`, or `None` when not
/// running from an installed `.app` bundle.
pub fn resolve_macos_bundle(executable: &Path, packaged: bool) -> Option<PathBuf> {
    if !packaged || executable.as_os_str().is_empty() {
        return None;
    }
    let exe = canonicalize_clean(executable);
    let macos_dir = exe.parent()?;
    let contents = macos_dir.parent()?;
    let app = contents.parent()?;
    if macos_dir.file_name().and_then(|s| s.to_str()) != Some("MacOS")
        || contents.file_name().and_then(|s| s.to_str()) != Some("Contents")
        || !app
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.ends_with(".app"))
    {
        return None;
    }
    Some(app.to_path_buf())
}

fn canonicalize_clean(path: &Path) -> PathBuf {
    match fs::canonicalize(path) {
        Ok(c) => {
            #[cfg(windows)]
            {
                let s = c.to_string_lossy();
                if let Some(stripped) = s.strip_prefix(r"\\?\") {
                    if !path.to_string_lossy().starts_with(r"\\?\") {
                        return PathBuf::from(stripped);
                    }
                }
            }
            c
        }
        Err(_) => path.to_path_buf(),
    }
}

/// Return a human-readable reason when `app` cannot be replaced in place, or `None` when it can.
pub fn macos_install_blocker(app: Option<&Path>, env: &dyn EnvProbe) -> Option<String> {
    let Some(app) = app else {
        return Some("Aether is running from source, not from an installed AetherHE.app".into());
    };
    let app_str = app.to_string_lossy().replace('\\', "/");
    if format!("{app_str}/").contains("/AppTranslocation/") {
        return Some(
            "macOS is running Aether from a temporary read-only copy (App Translocation)".into(),
        );
    }
    let meta = match fs::symlink_metadata(app) {
        Ok(m) => m,
        Err(_) => return Some("the running AetherHE.app could not be located on disk".into()),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Some("the running AetherHE.app could not be located on disk".into());
    }
    if env.volume_read_only(app) {
        return Some("Aether is running from a read-only volume (the disk image)".into());
    }
    let Some(parent) = app.parent() else {
        return Some("the running AetherHE.app could not be located on disk".into());
    };
    if !env.can_write_and_traverse(parent) || !env.can_write(app) {
        return Some(format!(
            "Aether does not have permission to replace itself in {}",
            parent.display()
        ));
    }
    None
}

fn macho_cpu_name(cpu: u32) -> &'static str {
    match cpu {
        0x0100_0007 => "x86_64",
        0x0100_000C => "arm64",
        0x0000_0007 => "i386",
        0x0000_000C => "arm",
        _ => "unknown",
    }
}

/// Parse Mach-O thin (32/64 LE/BE) or universal fat headers without spawning `lipo` or `file`.
pub fn macho_archs(path: &Path) -> BTreeSet<String> {
    use std::io::Read;
    let mut out = BTreeSet::new();
    let Ok(mut f) = fs::File::open(path) else {
        return out;
    };
    let mut head = [0u8; 4096];
    let Ok(n_read) = f.read(&mut head) else {
        return out;
    };
    let head = &head[..n_read];
    if head.len() < 8 {
        return out;
    }
    let magic = &head[..4];
    if magic == b"\xcf\xfa\xed\xfe" || magic == b"\xce\xfa\xed\xfe" {
        let cpu = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        out.insert(macho_cpu_name(cpu).to_string());
        return out;
    }
    if magic == b"\xfe\xed\xfa\xcf" || magic == b"\xfe\xed\xfa\xce" {
        let cpu = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
        out.insert(macho_cpu_name(cpu).to_string());
        return out;
    }
    if magic == b"\xca\xfe\xba\xbe" || magic == b"\xca\xfe\xba\xbf" {
        let entry = if magic[3] == 0xbe { 20usize } else { 32usize };
        let count = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if count == 0 || count > 16 {
            return out;
        }
        for i in 0..count {
            let off = 8 + i * entry;
            if off + 4 > head.len() {
                break;
            }
            let cpu = u32::from_be_bytes([head[off], head[off + 1], head[off + 2], head[off + 3]]);
            out.insert(macho_cpu_name(cpu).to_string());
        }
    }
    out
}

/// Unpack `zip_path` into a sibling `.AetherHE-update-*` staging directory next to `app`.
pub fn macos_stage(
    zip_path: &Path,
    app: &Path,
    runner: &dyn ProcessRunner,
) -> Result<(PathBuf, PathBuf), Result<UpdateRejected, String>> {
    let parent = app
        .parent()
        .ok_or_else(|| Err("app bundle has no parent directory".to_string()))?;
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(MACOS_STAGE_PREFIX))
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    let pid = std::process::id();
    let stage = loop {
        let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!("{MACOS_STAGE_PREFIX}{pid}-{seq}"));
        match fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Err(e.to_string())),
        }
    };

    let payload = stage.join("payload");
    let argv = vec![
        "/usr/bin/ditto".to_string(),
        "-x".to_string(),
        "-k".to_string(),
        zip_path.display().to_string(),
        payload.display().to_string(),
    ];
    let cp = match runner.run(&argv, Duration::from_secs(300)) {
        Ok(cp) => cp,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage);
            return Err(Err(e));
        }
    };
    if cp.status != 0 {
        let _ = fs::remove_dir_all(&stage);
        let detail = first_non_empty(&[&cp.stderr, &cp.stdout], "ditto failed");
        return Err(Ok(UpdateRejected(format!(
            "could not unpack the update: {detail}"
        ))));
    }

    let entries = match fs::read_dir(&payload) {
        Ok(rd) => rd,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage);
            return Err(Err(e.to_string()));
        }
    };
    let mut apps = Vec::new();
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            if name.ends_with(".app") {
                apps.push(name.to_string());
            }
        }
    }
    if apps.len() != 1 {
        let _ = fs::remove_dir_all(&stage);
        return Err(Ok(UpdateRejected(
            "the update archive does not contain exactly one app".into(),
        )));
    }
    let staged = payload.join(&apps[0]);
    let ok_bundle = fs::symlink_metadata(&staged)
        .map(|m| !m.file_type().is_symlink() && m.is_dir())
        .unwrap_or(false);
    if !ok_bundle {
        let _ = fs::remove_dir_all(&stage);
        return Err(Ok(UpdateRejected(
            "the update archive's app is not a real bundle".into(),
        )));
    }
    Ok((stage, staged))
}

/// Verify signature, `CFBundleIdentifier`, `CFBundleShortVersionString`, and Mach-O architecture.
pub fn macos_verify_staged(
    staged: &Path,
    expect_version: &str,
    runner: &dyn ProcessRunner,
    env: &dyn EnvProbe,
) -> Result<(), UpdateRejected> {
    let argv = vec![
        "/usr/bin/codesign".to_string(),
        "--verify".to_string(),
        "--deep".to_string(),
        "--strict".to_string(),
        staged.display().to_string(),
    ];
    let cp = runner.run(&argv, Duration::from_secs(300)).map_err(|e| {
        UpdateRejected(format!("could not check the update's signature ({e})"))
    })?;
    if cp.status != 0 {
        let detail = first_non_empty(&[&cp.stderr, &cp.stdout], "codesign failed");
        return Err(UpdateRejected(format!(
            "the update's code signature is not valid: {detail}"
        )));
    }

    let plist_path = staged.join("Contents").join("Info.plist");
    let plist_bytes = fs::read(&plist_path)
        .map_err(|e| UpdateRejected(format!("the update has no readable Info.plist ({e})")))?;
    let info = parse_info_plist(&plist_bytes)
        .map_err(|e| UpdateRejected(format!("the update has no readable Info.plist ({e})")))?;

    let ident = info.get("CFBundleIdentifier").map(String::as_str);
    if ident != Some(MACOS_BUNDLE_ID) {
        let ident_repr = match ident {
            Some(s) => format!("'{s}'"),
            None => "None".to_string(),
        };
        return Err(UpdateRejected(format!(
            "the update is a different app (bundle id {ident_repr})"
        )));
    }

    let got = info
        .get("CFBundleShortVersionString")
        .map(String::as_str)
        .unwrap_or("");
    let want = expect_version.trim().trim_start_matches(['v', 'V']);
    if want.is_empty() || got != want {
        let got_disp = if got.is_empty() { "?" } else { got };
        let want_disp = if want.is_empty() { "?" } else { want };
        return Err(UpdateRejected(format!(
            "the update is version {got_disp}, but the release is {want_disp}"
        )));
    }

    let exe_name = info
        .get("CFBundleExecutable")
        .map(String::as_str)
        .unwrap_or("");
    if exe_name.is_empty()
        || exe_name == "."
        || exe_name == ".."
        || exe_name.contains('/')
        || exe_name.contains('\\')
    {
        return Err(UpdateRejected("the update has no runnable executable".into()));
    }
    let exe = staged.join("Contents").join("MacOS").join(exe_name);
    let is_plain_file = fs::symlink_metadata(&exe)
        .map(|m| !m.file_type().is_symlink() && m.is_file())
        .unwrap_or(false);
    if !is_plain_file || !env.is_executable(&exe) {
        return Err(UpdateRejected("the update has no runnable executable".into()));
    }

    let arch = env.macos_arch();
    let archs = macho_archs(&exe);
    let aliases = macos_arch_aliases(&arch);
    if archs.is_disjoint(&aliases) {
        let found = if archs.is_empty() {
            "an unknown architecture".to_string()
        } else {
            archs.into_iter().collect::<Vec<_>>().join(", ")
        };
        return Err(UpdateRejected(format!(
            "the update is built for {found}, not {arch}"
        )));
    }

    Ok(())
}

/// Write `swap.sh` into `stage` and launch `/bin/sh` detached.
pub fn macos_launch_swap(
    app: &Path,
    staged: &Path,
    stage: &Path,
    new_version: &str,
    cache_dir: &Path,
    opener: &str,
    own_pid: u32,
    runner: &dyn ProcessRunner,
) -> Result<Box<dyn RunningChild>, String> {
    let script = stage.join("swap.sh");
    fs::write(&script, MACOS_SWAP_HELPER.as_bytes()).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    let backup = stage.join("previous.app");
    let logf = cache_dir.join("update.log");
    let failmark = macos_failmark_path(cache_dir);
    let health = macos_health_marker_path(cache_dir, new_version);
    let pidfile = macos_launch_pidfile_path(cache_dir, new_version);

    let argv = vec![
        "/bin/sh".to_string(),
        script.display().to_string(),
        own_pid.to_string(),
        app.display().to_string(),
        staged.display().to_string(),
        backup.display().to_string(),
        MACOS_EXIT_TIMEOUT.to_string(),
        logf.display().to_string(),
        opener.to_string(),
        stage.display().to_string(),
        failmark.display().to_string(),
        new_version.to_string(),
        health.display().to_string(),
        MACOS_HEALTH_TIMEOUT.to_string(),
        pidfile.display().to_string(),
    ];
    runner.spawn(&argv, Some(Path::new("/")), true)
}

pub fn macos_failmark_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("failed-version")
}

pub fn read_failed_version(cache_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(macos_failmark_path(cache_dir)).ok()?;
    let v = raw.trim().trim_start_matches(['v', 'V']);
    if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

pub fn clear_failed_version(cache_dir: &Path) {
    let _ = fs::remove_file(macos_failmark_path(cache_dir));
}

pub fn macos_version_tag(ver: &str) -> String {
    let v = ver.trim().trim_start_matches(['v', 'V']);
    let tag: String = v
        .chars()
        .filter(|c| c.is_alphanumeric() || ".-+_".contains(*c))
        .collect();
    if tag.is_empty() {
        "unknown".to_string()
    } else {
        tag
    }
}

pub fn macos_health_marker_path(cache_dir: &Path, ver: &str) -> PathBuf {
    cache_dir.join(format!("healthy-{}", macos_version_tag(ver)))
}

pub fn macos_launch_pidfile_path(cache_dir: &Path, ver: &str) -> PathBuf {
    cache_dir.join(format!("launching-{}", macos_version_tag(ver)))
}

pub fn macos_health_wanted_with(env: &dyn EnvProbe) -> bool {
    env.platform_kind() == crate::PlatformKind::MacOs
        && env.macos_running_bundle().is_some()
        && !env.selftest_active()
}

pub fn macos_write_marker(path: &Path, pid: u32) -> io::Result<()> {
    let tmp = PathBuf::from(format!("{}.{pid}.part", path.display()));
    fs::write(&tmp, format!("{pid}\n"))?;
    fs::rename(&tmp, path)
}

pub fn macos_note_launch_with(version: &str, env: &dyn EnvProbe) -> bool {
    if !macos_health_wanted_with(env) {
        return false;
    }
    let Ok(cache_dir) = ensure_macos_cache_dir(&env.home_dir()) else {
        return false;
    };
    let target = macos_launch_pidfile_path(&cache_dir, version);
    macos_write_marker(&target, env.own_pid()).is_ok()
}

pub fn macos_note_healthy_with(version: &str, env: &dyn EnvProbe) -> bool {
    if !macos_health_wanted_with(env) {
        return false;
    }
    let Ok(cache_dir) = ensure_macos_cache_dir(&env.home_dir()) else {
        return false;
    };
    let mine = macos_health_marker_path(&cache_dir, version);
    if macos_write_marker(&mine, env.own_pid()).is_err() {
        return false;
    }
    if let Ok(entries) = fs::read_dir(&cache_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p == mine {
                continue;
            }
            if let Some(name) = entry.file_name().to_str() {
                if (name.starts_with("healthy-") || name.starts_with("launching-"))
                    && !name.ends_with(".part")
                {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }
    true
}

fn first_non_empty<'a>(candidates: &[&'a str], fallback: &'a str) -> &'a str {
    for s in candidates {
        let t = s.trim();
        if !t.is_empty() {
            return t;
        }
    }
    fallback
}

/// Parse top-level string keys from either an XML or binary (`bplist00`) `Info.plist`.
pub fn parse_info_plist(bytes: &[u8]) -> Result<HashMap<String, String>, String> {
    if bytes.starts_with(b"bplist00") {
        parse_bplist_top_dict(bytes)
    } else {
        let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
        parse_xml_plist_top_dict(text)
    }
}

fn parse_xml_plist_top_dict(xml: &str) -> Result<HashMap<String, String>, String> {
    let bytes = xml.as_bytes();
    let mut pos = 0usize;
    let mut dict_depth = 0usize;
    let mut container_depth = 0usize;
    let mut found_root_dict = false;
    let mut pending_key: Option<String> = None;
    let mut out = HashMap::new();

    while pos < bytes.len() {
        let Some(rel_lt) = xml[pos..].find('<') else {
            break;
        };
        pos += rel_lt;
        if xml[pos..].starts_with("<!--") {
            let end = xml[pos + 4..]
                .find("-->")
                .ok_or_else(|| "unterminated XML comment".to_string())?;
            pos += 4 + end + 3;
            continue;
        }
        if xml[pos..].starts_with("<?") {
            let end = xml[pos + 2..]
                .find("?>")
                .ok_or_else(|| "unterminated XML declaration".to_string())?;
            pos += 2 + end + 2;
            continue;
        }
        if xml[pos..].starts_with("<![CDATA[") {
            let end = xml[pos + 9..]
                .find("]]>")
                .ok_or_else(|| "unterminated CDATA".to_string())?;
            pos += 9 + end + 3;
            continue;
        }
        if xml[pos..].starts_with("<!") {
            let end = xml[pos + 2..]
                .find('>')
                .ok_or_else(|| "unterminated DOCTYPE".to_string())?;
            pos += 2 + end + 1;
            continue;
        }

        let end_gt = xml[pos + 1..]
            .find('>')
            .ok_or_else(|| "unterminated XML tag".to_string())?;
        let raw_tag = xml[pos + 1..pos + 1 + end_gt].trim();
        pos += 1 + end_gt + 1;

        if raw_tag.is_empty() {
            return Err("empty XML tag".into());
        }
        let closing = raw_tag.starts_with('/');
        let self_closing = !closing && raw_tag.ends_with('/');
        let core = if closing {
            raw_tag[1..].trim()
        } else if self_closing {
            raw_tag[..raw_tag.len() - 1].trim()
        } else {
            raw_tag
        };
        let tag_name = core.split_whitespace().next().unwrap_or("");

        if tag_name == "plist" {
            continue;
        }

        if tag_name == "dict" {
            if closing {
                if dict_depth == 0 {
                    return Err("mismatched </dict>".into());
                }
                dict_depth -= 1;
                if dict_depth == 0 {
                    break;
                }
            } else if !self_closing {
                dict_depth += 1;
                found_root_dict = true;
                if dict_depth > 1 {
                    pending_key = None;
                }
            } else {
                if dict_depth == 0 {
                    found_root_dict = true;
                    break;
                }
                if dict_depth == 1 && container_depth == 0 {
                    pending_key = None;
                }
            }
            continue;
        }

        if tag_name == "array" {
            if closing {
                if container_depth == 0 {
                    return Err("mismatched </array>".into());
                }
                container_depth -= 1;
            } else if !self_closing {
                if dict_depth == 1 && container_depth == 0 {
                    pending_key = None;
                }
                container_depth += 1;
            } else if dict_depth == 1 && container_depth == 0 {
                pending_key = None;
            }
            continue;
        }

        if dict_depth == 1 && container_depth == 0 && !closing {
            if tag_name == "key" {
                if self_closing {
                    pending_key = Some(String::new());
                } else {
                    let (text, next_pos) = read_element_text(xml, pos, "key")?;
                    pos = next_pos;
                    pending_key = Some(text);
                }
            } else if tag_name == "string" {
                let val = if self_closing {
                    String::new()
                } else {
                    let (text, next_pos) = read_element_text(xml, pos, "string")?;
                    pos = next_pos;
                    text
                };
                if let Some(k) = pending_key.take() {
                    out.insert(k, val);
                }
            } else {
                if !self_closing {
                    let (_, next_pos) = read_element_text(xml, pos, tag_name)?;
                    pos = next_pos;
                }
                pending_key = None;
            }
        }
    }

    if !found_root_dict || dict_depth != 0 || container_depth != 0 {
        return Err("malformed XML plist".into());
    }
    Ok(out)
}

fn read_element_text(xml: &str, start: usize, tag_name: &str) -> Result<(String, usize), String> {
    let close_pat = format!("</{tag_name}>");
    let mut raw = String::new();
    let mut cur = start;
    loop {
        if xml[cur..].starts_with("<![CDATA[") {
            let end = xml[cur + 9..]
                .find("]]>")
                .ok_or_else(|| "unterminated CDATA".to_string())?;
            raw.push_str(&xml[cur + 9..cur + 9 + end]);
            cur += 9 + end + 3;
            continue;
        }
        if xml[cur..].starts_with("<!--") {
            let end = xml[cur + 4..]
                .find("-->")
                .ok_or_else(|| "unterminated comment".to_string())?;
            cur += 4 + end + 3;
            continue;
        }
        let Some(rel_lt) = xml[cur..].find('<') else {
            return Err(format!("unclosed <{tag_name}>"));
        };
        raw.push_str(& unescape_xml(&xml[cur..cur + rel_lt])?);
        cur += rel_lt;
        if xml[cur..].starts_with(&close_pat) {
            return Ok((raw, cur + close_pat.len()));
        }
        if xml[cur..].starts_with("<![CDATA[") || xml[cur..].starts_with("<!--") {
            continue;
        }
        return Err(format!("unexpected nested tag inside <{tag_name}>"));
    }
}

fn unescape_xml(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let semi = after
            .find(';')
            .ok_or_else(|| "unterminated XML entity".to_string())?;
        let entity = &after[..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let code = u32::from_str_radix(&entity[2..], 16)
                    .map_err(|_| "invalid hex XML entity".to_string())?;
                let ch = char::from_u32(code).ok_or_else(|| "invalid Unicode scalar".to_string())?;
                out.push(ch);
            }
            _ if entity.starts_with('#') => {
                let code: u32 = entity[1..]
                    .parse()
                    .map_err(|_| "invalid numeric XML entity".to_string())?;
                let ch = char::from_u32(code).ok_or_else(|| "invalid Unicode scalar".to_string())?;
                out.push(ch);
            }
            other => return Err(format!("unknown XML entity &{other};")),
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn parse_bplist_top_dict(data: &[u8]) -> Result<HashMap<String, String>, String> {
    if data.len() < 40 || &data[..8] != b"bplist00" {
        return Err("invalid bplist header".into());
    }
    let trailer = &data[data.len() - 32..];
    let offset_size = trailer[6] as usize;
    let ref_size = trailer[7] as usize;
    if !matches!(offset_size, 1 | 2 | 4 | 8) || !matches!(ref_size, 1 | 2 | 4 | 8) {
        return Err("unsupported bplist integer width".into());
    }
    let num_objects = read_be_u64(&trailer[8..16]) as usize;
    let top_obj = read_be_u64(&trailer[16..24]) as usize;
    let offset_table_off = read_be_u64(&trailer[24..32]) as usize;
    let table_bytes = num_objects
        .checked_mul(offset_size)
        .ok_or_else(|| "bplist offset table overflow".to_string())?;
    let table_end = offset_table_off
        .checked_add(table_bytes)
        .ok_or_else(|| "bplist offset table overflow".to_string())?;
    if num_objects == 0 || top_obj >= num_objects || offset_table_off < 8 || table_end > data.len() - 32 {
        return Err("corrupt bplist trailer".into());
    }

    let obj_offset = |idx: usize| -> Result<usize, String> {
        if idx >= num_objects {
            return Err("bplist object ref out of bounds".into());
        }
        let pos = offset_table_off + idx * offset_size;
        let off = read_be_uint(&data[pos..pos + offset_size]);
        if off < 8 || off >= offset_table_off {
            return Err("bplist object offset out of bounds".into());
        }
        Ok(off)
    };

    let read_count = |low: u8, pos: usize| -> Result<(usize, usize), String> {
        if low < 0x0F {
            return Ok((low as usize, pos));
        }
        let int_m = *data.get(pos).ok_or_else(|| "truncated bplist length".to_string())?;
        if (int_m & 0xF0) != 0x10 {
            return Err("invalid bplist length marker".into());
        }
        let pow = (int_m & 0x0F) as u32;
        if pow > 3 {
            return Err("unsupported bplist length width".into());
        }
        let width = 1usize << pow;
        let end = pos
            .checked_add(1 + width)
            .ok_or_else(|| "bplist length overflow".to_string())?;
        let slice = data.get(pos + 1..end).ok_or_else(|| "truncated bplist length".to_string())?;
        Ok((read_be_uint(slice), end))
    };

    let read_string = |idx: usize| -> Option<String> {
        let off = obj_offset(idx).ok()?;
        let m = *data.get(off)?;
        match m & 0xF0 {
            0x50 => {
                let (len, start) = read_count(m & 0x0F, off + 1).ok()?;
                let bytes = data.get(start..start.checked_add(len)?)?;
                std::str::from_utf8(bytes).ok().map(str::to_string)
            }
            0x60 => {
                let (chars, start) = read_count(m & 0x0F, off + 1).ok()?;
                let byte_len = chars.checked_mul(2)?;
                let bytes = data.get(start..start.checked_add(byte_len)?)?;
                let units: Vec<u16> = bytes
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16(&units).ok()
            }
            _ => None,
        }
    };

    let top_off = obj_offset(top_obj)?;
    let top_m = *data
        .get(top_off)
        .ok_or_else(|| "truncated bplist root".to_string())?;
    if (top_m & 0xF0) != 0xD0 {
        return Err("bplist root object is not a dict".into());
    }
    let (count, refs_start) = read_count(top_m & 0x0F, top_off + 1)?;
    let total_refs_bytes = count
        .checked_mul(2)
        .and_then(|n| n.checked_mul(ref_size))
        .ok_or_else(|| "bplist dict size overflow".to_string())?;
    let refs_end = refs_start
        .checked_add(total_refs_bytes)
        .ok_or_else(|| "bplist dict bounds overflow".to_string())?;
    let refs = data
        .get(refs_start..refs_end)
        .ok_or_else(|| "truncated bplist dict".to_string())?;

    let mut out = HashMap::new();
    for i in 0..count {
        let k_ref = read_be_uint(&refs[i * ref_size..(i + 1) * ref_size]);
        let v_ref = read_be_uint(&refs[(count + i) * ref_size..(count + i + 1) * ref_size]);
        if let (Some(k), Some(v)) = (read_string(k_ref), read_string(v_ref)) {
            out.insert(k, v);
        }
    }
    Ok(out)
}

fn read_be_u64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn read_be_uint(b: &[u8]) -> usize {
    let mut acc = 0usize;
    for &byte in b {
        acc = (acc << 8) | (byte as usize);
    }
    acc
}
