//! Finding the bundled UI and data folder.

use std::path::{Path, PathBuf};

/// Every file the exe opens relative to its own folder, `/`-separated. The ONE list the
/// installer test (`tests/installer.rs`) checks `installer-rust.iss` against: add a path
/// here whenever the app starts reading a new bundled file. Files the board registry names
/// (`keymap` per board) are checked separately, from the registry itself.
pub const INDEX_HTML: &str = "ui/index_runtime.html";
pub const TRAY_PANEL_HTML: &str = "ui/tray_panel.html";
pub const TRAY_ICON: &str = "ui/assets/logo.ico";
pub const DEFAULT_KEYMAP: &str = "ui/keymap.json";
pub const BOARD_REGISTRY: &str = "data/board_registry.json";
#[allow(dead_code)] // read by tests/installer.rs through `#[path]`
pub const RUNTIME_FILES: &[&str] = &[INDEX_HTML, TRAY_PANEL_HTML, TRAY_ICON, DEFAULT_KEYMAP, BOARD_REGISTRY];

/// `path` (one of the constants above) under `dir`.
pub fn under(dir: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(dir.to_path_buf(), |p, c| p.join(c))
}

/// Is this a developer's copy: a debug build, or an exe inside a cargo build
/// tree (some folder above it is named `target` and sits beside a `Cargo.toml`)?
/// Only such a copy may look for
/// files outside its own folder or be redirected by `AETHER_RESOURCE_DIR` /
/// `AETHER_DATA_DIR`. An installed copy uses its own folder and nothing else:
/// whatever page it loads gets the whole bridge.
pub fn developer_exe(exe: &Path, debug_build: bool) -> bool {
    debug_build
        || exe.ancestors().skip(1).any(|d| {
            d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("target"))
                && d.parent().is_some_and(|p| p.join("Cargo.toml").is_file())
        })
}

/// The folder that holds `ui/index_runtime.html` and `data/board_registry.json`:
/// next to the exe, or `Contents/Resources` of the macOS app the exe is in (files next to
/// it, in `Contents/MacOS`, would break the signature). A developer's copy ([`developer_exe`]) may name it with
/// `AETHER_RESOURCE_DIR`, or find it up from the exe (a build in
/// `rust/target/<profile>/` finds the repo root).
pub fn resource_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let named = std::env::var_os("AETHER_RESOURCE_DIR").map(PathBuf::from);
    find_resource_dir(&exe, developer_exe(&exe, cfg!(debug_assertions)), named)
}

fn find_resource_dir(exe: &Path, developer: bool, named: Option<PathBuf>) -> Option<PathBuf> {
    let ok = |d: &Path| under(d, INDEX_HTML).is_file() && under(d, BOARD_REGISTRY).is_file();
    if let Some(d) = named.filter(|_| developer) {
        return ok(&d).then_some(d);
    }
    if let Some(d) = bundle_resources(exe) {
        return ok(&d).then_some(d);
    }
    let levels = if developer { 6 } else { 1 };
    exe.ancestors().skip(1).take(levels).find(|d| ok(d)).map(Path::to_path_buf)
}

/// `<x>.app/Contents/Resources` when `exe` is `<x>.app/Contents/MacOS/<exe>`.
fn bundle_resources(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent().filter(|d| d.ends_with("Contents/MacOS"))?;
    let contents = macos.parent()?;
    contents.parent()?.extension().is_some_and(|e| e == "app").then(|| contents.join("Resources"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(dir: &Path) {
        for rel in [INDEX_HTML, BOARD_REGISTRY] {
            let p = under(dir, rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
    }

    #[test]
    fn a_developer_exe_is_a_debug_build_or_in_a_build_tree() {
        let root = std::env::temp_dir().join(format!("aether-dev-{}", std::process::id()));
        std::fs::create_dir_all(root.join("rust")).unwrap();
        std::fs::write(root.join("rust").join("Cargo.toml"), "x").unwrap();
        let built = root.join("rust").join("target").join("release").join("aether-he.exe");
        let installed = root.join("Program Files").join("AetherHE").join("aether-he.exe");
        assert!(developer_exe(&built, false));
        assert!(!developer_exe(&installed, false));
        assert!(developer_exe(&installed, true));
        // A folder that is only named `target` (a user account, say) is not a build tree.
        assert!(!developer_exe(&root.join("target").join("AetherHE").join("aether-he.exe"), false));
        // The exe's own name does not count, only the folders above it.
        assert!(!developer_exe(&root.join("rust").join("target"), false));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_mac_app_uses_its_own_resources_folder_only() {
        let root = std::env::temp_dir().join(format!("aether-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let contents = root.join("AetherHE.app").join("Contents");
        let exe = contents.join("MacOS").join("AetherHE");
        bundle(&root); // planted beside the app
        bundle(&contents.join("MacOS"));
        assert_eq!(find_resource_dir(&exe, false, None), None);
        bundle(&contents.join("Resources"));
        assert_eq!(find_resource_dir(&exe, false, None), Some(contents.join("Resources")));
        // Only the bundle layout counts.
        assert_eq!(bundle_resources(&root.join("Contents").join("MacOS").join("AetherHE")), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_installed_copy_accepts_only_its_own_folder() {
        let root = std::env::temp_dir().join(format!("aether-res-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = root.join("apps").join("AetherHE").join("aether-he.exe");
        let other = root.join("other");
        bundle(&root); // planted above the install
        bundle(&other);
        assert_eq!(find_resource_dir(&exe, false, None), None);
        assert_eq!(find_resource_dir(&exe, false, Some(other.clone())), None);
        assert_eq!(find_resource_dir(&exe, true, None), Some(root.clone()));
        assert_eq!(find_resource_dir(&exe, true, Some(other.clone())), Some(other.clone()));
        bundle(exe.parent().unwrap());
        assert_eq!(find_resource_dir(&exe, false, Some(other)), exe.parent().map(Path::to_path_buf));
        let _ = std::fs::remove_dir_all(&root);
    }
}
