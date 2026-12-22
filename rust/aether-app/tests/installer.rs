//! Static checks of `installer-rust.iss` against the Rust app's run-time needs and the
//! Python installer's upgrade contract. Nothing here runs Inno Setup, the installer or the app.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[path = "../src/resources.rs"]
#[allow(dead_code)]
mod resources;

const PYTHON: &str = include_str!("../../../installer.iss");

fn rust_installer() -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer-rust.iss")).expect("Rust installer script")
}

#[test]
fn rust_installer_preserves_python_upgrade_identity() {
    let script = rust_installer();
    for key in ["AppId=", "DefaultDirName=", "OutputBaseFilename=", "#define MyAppExeName",
                "ArchitecturesInstallIn64BitMode=", "CloseApplications="] {
        let old = PYTHON.lines().find(|line| line.starts_with(key)).unwrap();
        assert!(script.lines().any(|line| line == old), "{old}");
    }
    assert!(script.contains(r#"ValueName: "AetherHE"; ValueData: """{app}\{#MyAppExeName}"" --autostart""#));
    let cleanup = script.split_once("[InstallDelete]").unwrap().1.split('[').next().unwrap();
    assert_eq!(cleanup.trim(), r#"Type: filesandordirs; Name: "{app}\_internal""#);
}

#[test]
fn rust_installer_bundles_runtime_and_relaunches_silently() {
    let script = rust_installer();
    for entry in [
        r#"DestName: "{#MyAppExeName}""#,
        r#"Source: "ui\index_runtime.html""#,
        r#"Source: "data\board_registry.json""#,
        r#"Source: "vendor\ViGEmBus_Setup.exe"; DestDir: "{app}\vendor""#,
        r#"#if FileExists("vendor\ViGEmBus_Setup.exe")"#,
        r#"Filename: "{app}\vendor\ViGEmBus_Setup.exe"; Parameters: "/quiet /norestart""#,
        "Flags: nowait runasoriginaluser; Check: ShouldRelaunchSilently",
        "WizardSilent and not HasSetupSwitch('/NORELAUNCH')",
        "Flags: nowait postinstall skipifsilent runasoriginaluser",
    ] {
        assert!(script.contains(entry), "{entry}");
    }
}

// ---- a small .iss reader: sections, entries, `Key: value; Key: "quoted"` parameters ----

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The entries (non-comment, non-preprocessor lines) of `[section]`, as ordered key/value pairs.
fn entries(script: &str, section: &str) -> Vec<Vec<(String, String)>> {
    let head = format!("[{section}]");
    let mut inside = false;
    let mut out = Vec::new();
    for line in script.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            inside = line.eq_ignore_ascii_case(&head);
        } else if inside && !line.is_empty() && !line.starts_with(';') && !line.starts_with('#') {
            out.push(params(&line.replace("{#MyAppExeName}", "AetherHE.exe")));
        }
    }
    out
}

fn params(line: &str) -> Vec<(String, String)> {
    let (mut out, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ';' if !quoted => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out.iter()
        .filter_map(|p| p.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
        .collect()
}

fn get<'a>(e: &'a [(String, String)], key: &str) -> Option<&'a str> {
    e.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn flags(e: &[(String, String)]) -> BTreeSet<String> {
    get(e, "Flags").unwrap_or("").split_whitespace().map(str::to_string).collect()
}

/// Files `[Files]` puts under `{app}`, as lower-case `/` paths relative to it. Sources that
/// only exist after a build (the exe, the vendored driver installer) are taken as present.
fn installed(script: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for e in entries(script, "Files") {
        let source = get(&e, "Source").unwrap().replace('\\', "/");
        let dest = get(&e, "DestDir").unwrap().replace('\\', "/");
        let dest = dest.strip_prefix("{app}").expect("DestDir under {app}").trim_start_matches('/').to_string();
        let join = |name: &str| if dest.is_empty() { name.to_string() } else { format!("{dest}/{name}") };
        if let Some((dir, pat)) = source.rsplit_once('/').filter(|(_, p)| p.contains('*')) {
            let recurse = flags(&e).contains("recursesubdirs");
            let mut stack = vec![(repo().join(dir), String::new())];
            while let Some((d, rel)) = stack.pop() {
                for f in std::fs::read_dir(&d).unwrap_or_else(|_| panic!("{} missing", d.display())) {
                    let f = f.unwrap();
                    let name = f.file_name().to_string_lossy().to_string();
                    if f.path().is_dir() {
                        if recurse {
                            stack.push((f.path(), format!("{rel}{name}/")));
                        }
                    } else if pat == "*" || name.ends_with(pat.trim_start_matches('*')) {
                        out.insert(join(&format!("{rel}{name}")).to_lowercase());
                    }
                }
            }
        } else {
            let build_output = source.starts_with("{#") || source.starts_with("vendor/");
            assert!(build_output || repo().join(&source).is_file(), "[Files] source {source} does not exist");
            let name = get(&e, "DestName").map(str::to_string)
                .unwrap_or_else(|| source.rsplit('/').next().unwrap().to_string());
            let name = if name.starts_with("{#") { "AetherHE.exe".to_string() } else { name };
            out.insert(join(&name).to_lowercase());
        }
    }
    out
}

fn assert_installed(script: &str, rel: &str, why: &str) {
    assert!(installed(script).contains(&rel.to_lowercase()), "{rel} ({why}) has no [Files] entry in installer-rust.iss");
}

// ---- (a) run-time files ----

#[test]
fn every_file_the_exe_opens_is_installed_at_that_relative_path() {
    let script = rust_installer();
    for rel in resources::RUNTIME_FILES {
        assert_installed(&script, rel, "resources::RUNTIME_FILES");
    }
    // The driver installer: the exe looks for <exe folder>\vendor\ViGEmBus_Setup.exe.
    let vigem = aether_host::gamepad::VIGEM_INSTALLER_REL.join("/");
    assert_installed(&script, &vigem, "aether_host::gamepad::VIGEM_INSTALLER_REL");
    // The silent [Run] step runs the very file the exe expects.
    let want = format!("{{app}}\\{}", aether_host::gamepad::VIGEM_INSTALLER_REL.join("\\"));
    assert!(entries(&script, "Run").iter().any(|e| get(e, "Filename") == Some(want.as_str())));
}

#[test]
fn every_keymap_the_board_registry_names_is_installed() {
    let script = rust_installer();
    let text = std::fs::read_to_string(repo().join(resources::BOARD_REGISTRY)).unwrap();
    let reg: serde_json::Value = serde_json::from_str(&text).unwrap();
    let boards = reg["boards"].as_array().unwrap();
    assert!(!boards.is_empty());
    for b in boards {
        let km = b["keymap"].as_str().unwrap();
        assert!(repo().join(km).is_file(), "{km} named by the registry is not in the repo");
        assert_installed(&script, km, "board_registry.json keymap");
    }
}

#[test]
fn the_build_side_matches_what_the_installer_stages() {
    let script = rust_installer();
    // Static CRT: the installer ships no VC++ redistributable.
    let cfg = std::fs::read_to_string(repo().join(".cargo/config.toml")).unwrap();
    assert!(cfg.contains("[target.x86_64-pc-windows-msvc]") && cfg.contains("target-feature=+crt-static"));
    // The exe's pinned driver hash is read from the same vendor\ file the installer stages.
    let build = std::fs::read_to_string(repo().join("rust/aether-host/build.rs")).unwrap();
    assert!(build.contains(r#".join("vendor").join("ViGEmBus_Setup.exe")"#));
    assert!(script.contains(r#"FileExists("vendor\ViGEmBus_Setup.exe")"#));
    // The compiled exe is the one [Files] installs as AetherHE.exe.
    let manifest = std::fs::read_to_string(repo().join("rust/aether-app/Cargo.toml")).unwrap();
    assert!(manifest.contains(r#"name = "aether-he""#));
    assert!(script.contains(r#"#define MyAppBinary      "rust\target\release\aether-he.exe""#));
    // A release build must fail, not silently drop the driver, when the file is missing.
    assert!(script.contains("#ifdef RequireViGEm") && script.contains("#error vendor"));
}

// ---- (b) upgrade over a Python install ----

#[test]
fn the_autostart_value_is_what_the_app_reads_and_writes() {
    use aether_games::autostart::{autostart_target, AUTOSTART_KEY, AUTOSTART_NAME};
    let script = rust_installer();
    let reg = &entries(&script, "Registry")[0];
    assert_eq!(get(reg, "Root"), Some("HKCU"));
    assert_eq!(get(reg, "Subkey"), Some(AUTOSTART_KEY));
    assert_eq!(get(reg, "ValueName"), Some(AUTOSTART_NAME));
    assert_eq!(get(reg, "ValueData"), Some(autostart_target(r"{app}\AetherHE.exe").as_str()));
    assert!(flags(reg).contains("uninsdeletevalue"));
    let un = &entries(&script, "UninstallRun")[0];
    assert!(get(un, "Parameters").unwrap().contains(&format!("{AUTOSTART_KEY} /v {AUTOSTART_NAME} /f").replace("Software", "HKCU\\Software")));
}

// ---- (c) silent update: relaunch exactly once ----

#[test]
fn a_silent_update_relaunches_exactly_once_as_the_original_user() {
    let script = rust_installer();
    let launches: Vec<_> = entries(&script, "Run").into_iter()
        .filter(|e| get(e, "Filename") == Some("{app}\\AetherHE.exe")).collect();
    assert_eq!(launches.len(), 2, "one interactive and one silent launch entry");
    let (interactive, silent): (Vec<_>, Vec<_>) = launches.iter().partition(|e| flags(e).contains("postinstall"));
    assert_eq!((interactive.len(), silent.len()), (1, 1));
    // Interactive: only when NOT silent. Silent: only through the WizardSilent check.
    assert!(flags(interactive[0]).contains("skipifsilent"));
    assert_eq!(get(silent[0], "Check"), Some("ShouldRelaunchSilently"));
    assert!(!flags(silent[0]).contains("skipifsilent"));
    for e in &launches {
        let f = flags(e);
        assert!(f.contains("runasoriginaluser") && f.contains("nowait"), "{f:?}: never elevated, never waits");
        assert!(!f.contains("runascurrentuser") && !f.contains("shellexec"));
    }
    // The check: silent AND no /NORELAUNCH; nothing else can make it true.
    let code = script.split_once("[Code]").unwrap().1;
    assert!(code.contains("Result := WizardSilent and not HasSetupSwitch('/NORELAUNCH');"));
    assert!(code.contains("function ShouldRelaunchSilently: Boolean;"));
    // Setup stops the running app (single-instance mutex) before the relaunch.
    assert!(script.contains("CloseApplications=force"));
}

#[test]
fn the_updater_runs_the_switches_the_installer_expects() {
    // aether-updater runs [Setup.exe, "/SILENT", "/NOCANCEL"] (WizardSilent is true for both
    // /SILENT and /VERYSILENT; /NOCANCEL only removes the Cancel button).
    let src = std::fs::read_to_string(repo().join("rust/aether-updater/src/lib.rs")).unwrap();
    assert!(src.contains(r#""/SILENT".to_string(),"#) && src.contains(r#""/NOCANCEL".to_string(),"#));
}
