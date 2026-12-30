#!/usr/bin/env python3
"""Offline compatibility harness: every installed Python updater generation vs a Rust release.

Executes every historical updater snapshot in tools/updater_compat/history/ (plus current updater.py)
against fake GitHub Releases JSON payloads with all network and subprocess calls mocked.
Never touches the network, never launches an app or installer, never modifies user state.
"""
from __future__ import annotations

import contextlib
import dataclasses
import hashlib
import importlib.util
import io
import json
import os
import platform as std_platform
import plistlib
import shutil
import struct
import subprocess
import sys
import tempfile
import types
import urllib.error
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parents[2]
HISTORY_DIR = REPO_ROOT / "tools" / "updater_compat" / "history"
CANONICAL_REPO = "MrWhosNexus/Aether-HE"
OLD_REPO = "MrWhosNexus/aether-linux-app"
DEFAULT_RELEASE_TAG = "v0.7.1"
DEFAULT_RELEASE_VERSION = "0.7.1"


@dataclasses.dataclass(frozen=True)
class Generation:
    id: str
    label: str
    file_path: Path
    current_version: str
    github_repo: str
    has_state_filter: bool
    has_integrity_check: bool
    fail_closed_no_metadata: bool
    has_url_pinning: bool
    has_forward_only_apply: bool
    has_macos_support: bool
    cleans_flatpak_bundle: bool


GENERATIONS: tuple[Generation, ...] = (
    Generation(
        id="v0.1.1-v0.3.0",
        label="v0.1.1..v0.3.0 (pre-rename)",
        file_path=HISTORY_DIR / "updater-v0.1.1.py",
        current_version="0.3.0",
        github_repo=OLD_REPO,
        has_state_filter=False,
        has_integrity_check=False,
        fail_closed_no_metadata=False,
        has_url_pinning=False,
        has_forward_only_apply=False,
        has_macos_support=False,
        cleans_flatpak_bundle=False,
    ),
    Generation(
        id="v0.3.1",
        label="v0.3.1 (post-rename, v0.1.1 blob)",
        file_path=HISTORY_DIR / "updater-v0.1.1.py",
        current_version="0.3.1",
        github_repo=CANONICAL_REPO,
        has_state_filter=False,
        has_integrity_check=False,
        fail_closed_no_metadata=False,
        has_url_pinning=False,
        has_forward_only_apply=False,
        has_macos_support=False,
        cleans_flatpak_bundle=False,
    ),
    Generation(
        id="v0.4.0-v0.4.1",
        label="v0.4.0..v0.4.1",
        file_path=HISTORY_DIR / "updater-v0.4.0.py",
        current_version="0.4.1",
        github_repo=CANONICAL_REPO,
        has_state_filter=False,
        has_integrity_check=False,
        fail_closed_no_metadata=False,
        has_url_pinning=False,
        has_forward_only_apply=False,
        has_macos_support=False,
        cleans_flatpak_bundle=False,
    ),
    Generation(
        id="v0.4.2-v0.4.6",
        label="v0.4.2..v0.4.6",
        file_path=HISTORY_DIR / "updater-v0.4.2.py",
        current_version="0.4.6",
        github_repo=CANONICAL_REPO,
        has_state_filter=True,
        has_integrity_check=True,
        fail_closed_no_metadata=False,
        has_url_pinning=False,
        has_forward_only_apply=False,
        has_macos_support=False,
        cleans_flatpak_bundle=False,
    ),
    Generation(
        id="v0.5.0-v0.6.1",
        label="v0.5.0..v0.6.1",
        file_path=HISTORY_DIR / "updater-v0.5.0.py",
        current_version="0.6.1",
        github_repo=CANONICAL_REPO,
        has_state_filter=True,
        has_integrity_check=True,
        fail_closed_no_metadata=True,
        has_url_pinning=False,
        has_forward_only_apply=False,
        has_macos_support=False,
        cleans_flatpak_bundle=True,
    ),
    Generation(
        id="v0.6.2-v0.6.4",
        label="v0.6.2..v0.6.4",
        file_path=HISTORY_DIR / "updater-v0.6.2.py",
        current_version="0.6.4",
        github_repo=CANONICAL_REPO,
        has_state_filter=True,
        has_integrity_check=True,
        fail_closed_no_metadata=True,
        has_url_pinning=True,
        has_forward_only_apply=False,
        has_macos_support=False,
        cleans_flatpak_bundle=True,
    ),
    Generation(
        id="v0.6.5",
        label="v0.6.5 (current updater.py)",
        file_path=REPO_ROOT / "updater.py",
        current_version="0.6.5",
        github_repo=CANONICAL_REPO,
        has_state_filter=True,
        has_integrity_check=True,
        fail_closed_no_metadata=True,
        has_url_pinning=True,
        has_forward_only_apply=True,
        has_macos_support=True,
        cleans_flatpak_bundle=True,
    ),
)

PLATFORMS: tuple[str, ...] = (
    "windows",
    "flatpak",
    "linux",
    "macos-arm64",
    "macos-x86_64",
)


class _FakeResponse:
    """Minimal urlopen response stand-in."""

    def __init__(self, body: bytes, headers: dict[str, str] | None = None):
        self._buf = io.BytesIO(body)
        self.headers = headers if headers is not None else {"Content-Length": str(len(body))}

    def read(self, n: int = -1) -> bytes:
        return self._buf.read(n)

    def __enter__(self) -> "_FakeResponse":
        return self

    def __exit__(self, *args: Any) -> bool:
        return False


class _FakeSys:
    """Module-scoped sys proxy so monkeypatching sys.platform never mutates real sys."""

    def __init__(self, platform: str, frozen: bool = False, executable: str = ""):
        self.platform = platform
        self.frozen = frozen
        self.executable = executable

    def __getattr__(self, name: str) -> Any:
        return getattr(sys, name)


class _FakeProc:
    """Minimal Popen return stand-in that looks alive without spawning anything."""

    def __init__(self, pid: int = 42424):
        self.pid = pid
        self.returncode = None

    def poll(self) -> int | None:
        return self.returncode


def build_asset_payloads(version: str = DEFAULT_RELEASE_VERSION) -> dict[str, bytes]:
    """Deterministic fake binary payloads for the 5 Rust release assets per spec §2."""
    return {
        "AetherHE-Setup.exe": f"FAKE-INNO-RUST-SETUP-{version}".encode() * 64,
        "AetherHE-windows.zip": f"FAKE-PORTABLE-WIN-ZIP-{version}".encode() * 64,
        "AetherHE.flatpak": f"FAKE-FLATPAK-RUST-BUNDLE-{version}".encode() * 64,
        "AetherHE-macos-arm64.dmg": f"FAKE-MACOS-ARM64-DMG-{version}".encode() * 64,
        "AetherHE-macos-arm64.zip": f"FAKE-MACOS-ARM64-ZIP-{version}".encode() * 64,
    }


def make_release_asset(
    name: str,
    data: bytes,
    *,
    tag: str = DEFAULT_RELEASE_TAG,
    repo: str = CANONICAL_REPO,
    state: str = "uploaded",
    include_size: bool = True,
    include_digest: bool = True,
    url_override: str | None = None,
) -> dict[str, Any]:
    asset: dict[str, Any] = {
        "name": name,
        "state": state,
        "browser_download_url": url_override
        or f"https://github.com/{repo}/releases/download/{tag}/{name}",
    }
    if include_size:
        asset["size"] = len(data)
    if include_digest:
        asset["digest"] = "sha256:" + hashlib.sha256(data).hexdigest()
    return asset


def build_canonical_release(
    *,
    tag: str = DEFAULT_RELEASE_TAG,
    repo: str = CANONICAL_REPO,
    payloads: dict[str, bytes] | None = None,
    extra_assets: list[dict[str, Any]] | None = None,
    include_size: bool = True,
    include_digest: bool = True,
    prerelease: bool = False,
    draft: bool = False,
) -> tuple[dict[str, Any], dict[str, bytes]]:
    """Build a canonical GitHub releases/latest payload per spec §2."""
    ver = tag.lstrip("vV")
    data_map = payloads if payloads is not None else build_asset_payloads(ver)
    assets: list[dict[str, Any]] = []
    if extra_assets:
        assets.extend(extra_assets)
    for name, body in data_map.items():
        assets.append(
            make_release_asset(
                name,
                body,
                tag=tag,
                repo=repo,
                include_size=include_size,
                include_digest=include_digest,
            )
        )
    release = {
        "tag_name": tag,
        "name": f"AETHER HE {tag}",
        "draft": draft,
        "prerelease": prerelease,
        "html_url": f"https://github.com/{repo}/releases/tag/{tag}",
        "body": f"Rust release {tag} (offline test fixture).",
        "assets": assets,
    }
    url_to_bytes = {
        a["browser_download_url"]: data_map[a["name"]]
        for a in assets
        if a["name"] in data_map
    }
    return release, url_to_bytes


def load_generation(gen: Generation, current_version: str | None = None, repo: str | None = None) -> types.ModuleType:
    """Import a generation's updater snapshot in isolation with a synthetic `version` module."""
    fake_ver = types.ModuleType("version")
    fake_ver.__version__ = current_version or gen.current_version
    fake_ver.GITHUB_REPO = repo or gen.github_repo

    prev_version = sys.modules.get("version")
    mod_name = f"_updater_compat_{gen.id.replace('.', '_').replace('-', '_')}"
    sys.modules["version"] = fake_ver
    try:
        spec = importlib.util.spec_from_file_location(mod_name, gen.file_path)
        if spec is None or spec.loader is None:
            raise RuntimeError(f"cannot load {gen.file_path}")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod
    finally:
        if prev_version is None:
            sys.modules.pop("version", None)
        else:
            sys.modules["version"] = prev_version
        sys.modules.pop(mod_name, None)


def make_macho_header(arch: str) -> bytes:
    """Build a minimal valid 64-bit thin or universal Mach-O header for _macho_archs()."""
    if arch == "arm64":
        return b"\xcf\xfa\xed\xfe" + struct.pack("<I", 0x0100000C) + b"\x00" * 32
    if arch == "x86_64":
        return b"\xcf\xfa\xed\xfe" + struct.pack("<I", 0x01000007) + b"\x00" * 32
    if arch == "universal2":
        header = b"\xca\xfe\xba\xbe" + struct.pack(">I", 2)
        e1 = struct.pack(">I", 0x0100000C) + b"\x00" * 16
        e2 = struct.pack(">I", 0x01000007) + b"\x00" * 16
        return header + e1 + e2
    raise ValueError(f"unsupported arch: {arch}")


def build_synthetic_macos_app(
    dest_dir: Path,
    *,
    bundle_id: str = "io.github.mrwhosnexus.AetherHE",
    short_version: str = DEFAULT_RELEASE_VERSION,
    executable_name: str = "AetherHE",
    macho_arch: str = "arm64",
) -> Path:
    """Create a synthetic AetherHE.app bundle with valid Info.plist and Mach-O header."""
    app_dir = dest_dir / "AetherHE.app"
    macos_dir = app_dir / "Contents" / "MacOS"
    macos_dir.mkdir(parents=True, exist_ok=True)
    plist_data = {
        "CFBundleIdentifier": bundle_id,
        "CFBundleName": "AETHER HE",
        "CFBundleDisplayName": "AETHER HE",
        "CFBundleShortVersionString": short_version,
        "CFBundleVersion": short_version,
        "CFBundleExecutable": executable_name,
    }
    with open(app_dir / "Contents" / "Info.plist", "wb") as f:
        plistlib.dump(plist_data, f)
    exe_path = macos_dir / executable_name
    exe_path.write_bytes(make_macho_header(macho_arch))
    try:
        os.chmod(exe_path, 0o755)
    except OSError:
        pass
    return app_dir


@contextlib.contextmanager
def _patched_platform(
    mod: types.ModuleType,
    plat: str,
    sandbox_dir: Path,
    *,
    macos_frozen_app: Path | None = None,
):
    """Configure module-scoped platform detection and temp/XDG directories inside sandbox_dir."""
    old_sys = mod.sys
    old_machine = std_platform.machine
    old_env = {
        k: os.environ.get(k)
        for k in ("FLATPAK_ID", "XDG_DATA_HOME", "HOME", "USERPROFILE")
    }
    old_exists = mod.os.path.exists
    old_download_dir = mod._download_dir

    xdg_data = sandbox_dir / "xdg_data"
    tmp_dir = sandbox_dir / "tmp"
    home_dir = sandbox_dir / "home"
    downloads_dir = home_dir / "Downloads"
    for d in (xdg_data, tmp_dir, downloads_dir):
        d.mkdir(parents=True, exist_ok=True)

    if plat == "windows":
        mod.sys = _FakeSys("win32")
        os.environ.pop("FLATPAK_ID", None)
        machine_val = "AMD64"
    elif plat == "flatpak":
        mod.sys = _FakeSys("linux")
        os.environ["FLATPAK_ID"] = "io.github.mrwhosnexus.AetherHE"
        machine_val = "x86_64"
    elif plat == "linux":
        mod.sys = _FakeSys("linux")
        os.environ.pop("FLATPAK_ID", None)
        machine_val = "x86_64"
    elif plat == "macos-arm64":
        exe = str(macos_frozen_app / "Contents" / "MacOS" / "AetherHE") if macos_frozen_app else ""
        mod.sys = _FakeSys("darwin", frozen=bool(macos_frozen_app), executable=exe)
        os.environ.pop("FLATPAK_ID", None)
        machine_val = "arm64"
    elif plat == "macos-x86_64":
        exe = str(macos_frozen_app / "Contents" / "MacOS" / "AetherHE") if macos_frozen_app else ""
        mod.sys = _FakeSys("darwin", frozen=bool(macos_frozen_app), executable=exe)
        os.environ.pop("FLATPAK_ID", None)
        machine_val = "x86_64"
    else:
        raise ValueError(f"unknown platform: {plat}")

    os.environ["XDG_DATA_HOME"] = str(xdg_data)
    os.environ["HOME"] = str(home_dir)
    os.environ["USERPROFILE"] = str(home_dir)

    def _safe_exists(path: Any) -> bool:
        if str(path) == "/.flatpak-info":
            return plat == "flatpak"
        return old_exists(path)

    def _sandbox_download_dir(kind: str) -> str:
        if kind == "flatpak":
            return str(xdg_data)
        if kind == "macos":
            return str(downloads_dir)
        return str(tmp_dir)

    std_platform.machine = lambda: machine_val  # type: ignore[assignment]
    mod.os.path.exists = _safe_exists  # type: ignore[assignment]
    mod._download_dir = _sandbox_download_dir  # type: ignore[assignment]
    if hasattr(mod, "time"):
        old_sleep = mod.time.sleep
        mod.time.sleep = lambda _s: None
    else:
        old_sleep = None

    try:
        yield {
            "xdg_data": xdg_data,
            "tmp_dir": tmp_dir,
            "home_dir": home_dir,
            "downloads_dir": downloads_dir,
            "cache_dir": home_dir / "Library" / "Caches" / "AetherHE" / "updates",
        }
    finally:
        mod.sys = old_sys
        std_platform.machine = old_machine  # type: ignore[assignment]
        mod.os.path.exists = old_exists  # type: ignore[assignment]
        mod._download_dir = old_download_dir  # type: ignore[assignment]
        if old_sleep is not None:
            mod.time.sleep = old_sleep
        for k, v in old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v


def run_cell(
    gen: Generation,
    plat: str,
    *,
    release: dict[str, Any],
    url_to_bytes: dict[str, bytes],
    sandbox_root: Path,
    allow_old_repo_redirect: bool = True,
    macos_in_place: bool = True,
    macos_staged_version: str = DEFAULT_RELEASE_VERSION,
    macos_staged_arch: str = "arm64",
    macos_staged_bundle_id: str = "io.github.mrwhosnexus.AetherHE",
    macos_codesign_ok: bool = True,
    macos_failed_version_seed: str | None = None,
    manual: bool = False,
) -> dict[str, Any]:
    """Execute one (generation, platform) scenario offline and capture (a)-(d) evidence."""
    cell_dir = sandbox_root / f"{gen.id}__{plat}"
    if cell_dir.exists():
        shutil.rmtree(cell_dir)
    cell_dir.mkdir(parents=True, exist_ok=True)

    mod = load_generation(gen)
    api_url_expected = f"https://api.github.com/repos/{gen.github_repo}/releases/latest"
    canonical_api_url = f"https://api.github.com/repos/{CANONICAL_REPO}/releases/latest"
    requested_urls: list[str] = []
    popen_calls: list[dict[str, Any]] = []
    run_calls: list[dict[str, Any]] = []

    def fake_urlopen(req: Any, timeout: Any = None) -> _FakeResponse:
        url = req.full_url if hasattr(req, "full_url") else str(req)
        requested_urls.append(url)
        if url == canonical_api_url:
            return _FakeResponse(json.dumps(release).encode("utf-8"))
        if url == f"https://api.github.com/repos/{OLD_REPO}/releases/latest":
            if allow_old_repo_redirect:
                return _FakeResponse(json.dumps(release).encode("utf-8"))
            raise urllib.error.HTTPError(url, 404, "Not Found", {}, io.BytesIO(b""))
        if url in url_to_bytes:
            return _FakeResponse(url_to_bytes[url])
        raise urllib.error.HTTPError(url, 404, f"Unexpected mock URL: {url}", {}, io.BytesIO(b""))

    installed_mac_app: Path | None = None
    if plat.startswith("macos") and macos_in_place:
        apps_dir = cell_dir / "Applications"
        installed_mac_app = build_synthetic_macos_app(
            apps_dir,
            short_version=gen.current_version,
            macho_arch="arm64" if plat == "macos-arm64" else "x86_64",
        )

    def fake_popen(cmd: Any, *args: Any, **kwargs: Any) -> _FakeProc:
        popen_calls.append({"cmd": list(cmd), "kwargs": dict(kwargs)})
        return _FakeProc()

    def fake_run(cmd: Any, *args: Any, **kwargs: Any) -> subprocess.CompletedProcess[str]:
        cmd_list = list(cmd)
        run_calls.append({"cmd": cmd_list, "kwargs": dict(kwargs)})
        if cmd_list and cmd_list[0] == "/usr/bin/ditto":
            payload_dir = Path(cmd_list[4])
            build_synthetic_macos_app(
                payload_dir,
                bundle_id=macos_staged_bundle_id,
                short_version=macos_staged_version,
                macho_arch=macos_staged_arch,
            )
            return subprocess.CompletedProcess(cmd_list, 0, "", "")
        if cmd_list and cmd_list[0] == "/usr/bin/codesign":
            rc = 0 if macos_codesign_ok else 1
            stderr = "" if macos_codesign_ok else "invalid signature"
            return subprocess.CompletedProcess(cmd_list, rc, "", stderr)
        return subprocess.CompletedProcess(cmd_list, 0, "Installed", "")

    with _patched_platform(mod, plat, cell_dir, macos_frozen_app=installed_mac_app) as dirs:
        old_urlopen = mod.urllib.request.urlopen
        old_popen = mod.subprocess.Popen
        old_run = mod.subprocess.run
        mod.urllib.request.urlopen = fake_urlopen  # type: ignore[assignment]
        mod.subprocess.Popen = fake_popen  # type: ignore[assignment]
        mod.subprocess.run = fake_run  # type: ignore[assignment]

        old_mac_cache = getattr(mod, "_macos_cache_dir", None)
        old_mac_ro = getattr(mod, "_volume_read_only", None)
        if old_mac_cache is not None:
            def _sandbox_mac_cache() -> str:
                dirs["cache_dir"].mkdir(parents=True, exist_ok=True)
                return str(dirs["cache_dir"])

            mod._macos_cache_dir = _sandbox_mac_cache  # type: ignore[assignment]
            if macos_failed_version_seed is not None:
                dirs["cache_dir"].mkdir(parents=True, exist_ok=True)
                (dirs["cache_dir"] / "failed-version").write_text(
                    macos_failed_version_seed + "\n", encoding="utf-8"
                )
        if old_mac_ro is not None:
            mod._volume_read_only = lambda _p: False  # type: ignore[assignment]

        try:
            check_res = mod.check_for_update()
            apply_res: dict[str, Any] | None = None
            if check_res.get("ok") and check_res.get("asset_url"):
                if gen.id in ("v0.1.1-v0.3.0", "v0.3.1", "v0.4.0-v0.4.1"):
                    apply_res = mod.apply_update(
                        check_res.get("asset_url"),
                        check_res.get("asset_name"),
                    )
                elif gen.id == "v0.6.5":
                    apply_res = mod.apply_update(
                        check_res.get("asset_url"),
                        check_res.get("asset_name"),
                        check_res.get("asset_size"),
                        check_res.get("asset_sha256"),
                        manual=manual,
                    )
                else:
                    apply_res = mod.apply_update(
                        check_res.get("asset_url"),
                        check_res.get("asset_name"),
                        check_res.get("asset_size"),
                        check_res.get("asset_sha256"),
                    )
            else:
                apply_res = mod.apply_update(None)
        finally:
            mod.urllib.request.urlopen = old_urlopen  # type: ignore[assignment]
            mod.subprocess.Popen = old_popen  # type: ignore[assignment]
            mod.subprocess.run = old_run  # type: ignore[assignment]
            if old_mac_cache is not None:
                mod._macos_cache_dir = old_mac_cache
            if old_mac_ro is not None:
                mod._volume_read_only = old_mac_ro

        flatpak_leftover = (dirs["xdg_data"] / "AetherHE.flatpak").exists()
        downloaded_tmp_files = sorted(p.name for p in dirs["tmp_dir"].iterdir())
        downloaded_mac_files = sorted(p.name for p in dirs["downloads_dir"].iterdir())

    return {
        "generation": gen.id,
        "platform": plat,
        "api_url_expected": api_url_expected,
        "requested_urls": requested_urls,
        "check": check_res,
        "apply": apply_res,
        "popen_calls": popen_calls,
        "run_calls": run_calls,
        "flatpak_leftover": flatpak_leftover,
        "downloaded_tmp_files": downloaded_tmp_files,
        "downloaded_mac_files": downloaded_mac_files,
    }


def run_edge_probes(sandbox_root: Path) -> dict[str, Any]:
    """Run targeted failure-mode and boundary probes across all generations."""
    probes: dict[str, Any] = {}

    # 1. Pre-rename repo redirect failure on v0.1.1-v0.3.0
    rel, blobs = build_canonical_release()
    gen_old = GENERATIONS[0]
    res_404 = run_cell(
        gen_old,
        "windows",
        release=rel,
        url_to_bytes=blobs,
        sandbox_root=sandbox_root / "probe_old_repo_404",
        allow_old_repo_redirect=False,
    )
    probes["old_repo_404"] = {
        "requested_url": res_404["requested_urls"][0],
        "check": res_404["check"],
    }

    # 2. Prerelease / -rc / -dev version parsing across EVERY generation
    prerelease_results: dict[str, Any] = {}
    for gen in GENERATIONS:
        mod = load_generation(gen)
        prerelease_results[gen.id] = {
            "v0.7.0_gt_current": mod.is_newer("v0.7.0", gen.current_version),
            "v1.0.0_gt_current": mod.is_newer("v1.0.0", gen.current_version),
            "v0.7.0_gt_0.7.0-rc.1": mod.is_newer("v0.7.0", "0.7.0-rc.1"),
            "v0.7.0_gt_0.7.0-dev": mod.is_newer("v0.7.0", "0.7.0-dev"),
            "v0.7.0-rc.1_gt_0.7.0": mod.is_newer("v0.7.0-rc.1", "0.7.0"),
            "v0.7.0_gt_0.6.90": mod.is_newer("v0.7.0", "0.6.90"),
            "parse_0.7.0-rc.1": list(mod._parse("v0.7.0-rc.1")),
            "parse_0.7.0-dev": list(mod._parse("0.7.0-dev")),
        }
    probes["version_compare"] = prerelease_results

    # 3. Corrupted (1-byte flip) and truncated downloads across EVERY generation (Windows)
    tampered_results: dict[str, Any] = {}
    truncated_results: dict[str, Any] = {}
    for gen in GENERATIONS:
        rel_good, blobs_good = build_canonical_release()
        win_url = next(
            a["browser_download_url"]
            for a in rel_good["assets"]
            if a["name"] == "AetherHE-Setup.exe"
        )
        orig = blobs_good[win_url]
        tampered_blobs = dict(blobs_good)
        tampered_blobs[win_url] = bytes([orig[0] ^ 0xFF]) + orig[1:]
        r_tamp = run_cell(
            gen,
            "windows",
            release=rel_good,
            url_to_bytes=tampered_blobs,
            sandbox_root=sandbox_root / "probe_tampered",
        )
        tampered_results[gen.id] = {
            "apply_ok": r_tamp["apply"]["ok"],
            "error": r_tamp["apply"].get("error"),
            "launched": bool(r_tamp["popen_calls"]),
        }

        trunc_blobs = dict(blobs_good)
        trunc_blobs[win_url] = orig[:-16]
        r_trunc = run_cell(
            gen,
            "windows",
            release=rel_good,
            url_to_bytes=trunc_blobs,
            sandbox_root=sandbox_root / "probe_truncated",
        )
        truncated_results[gen.id] = {
            "apply_ok": r_trunc["apply"]["ok"],
            "error": r_trunc["apply"].get("error"),
            "launched": bool(r_trunc["popen_calls"]),
        }
    probes["tampered_sha256"] = tampered_results
    probes["truncated_size"] = truncated_results

    # 4. Missing digest (size-only fallback) and missing both digest+size
    size_only_results: dict[str, Any] = {}
    no_meta_results: dict[str, Any] = {}
    rel_nodig, blobs_nodig = build_canonical_release(include_digest=False, include_size=True)
    rel_nometa, blobs_nometa = build_canonical_release(include_digest=False, include_size=False)
    for gen in GENERATIONS:
        r_so = run_cell(
            gen,
            "windows",
            release=rel_nodig,
            url_to_bytes=blobs_nodig,
            sandbox_root=sandbox_root / "probe_size_only",
        )
        size_only_results[gen.id] = {
            "apply_ok": r_so["apply"]["ok"],
            "launched": bool(r_so["popen_calls"]),
        }
        r_nm = run_cell(
            gen,
            "windows",
            release=rel_nometa,
            url_to_bytes=blobs_nometa,
            sandbox_root=sandbox_root / "probe_no_meta",
        )
        no_meta_results[gen.id] = {
            "apply_ok": r_nm["apply"]["ok"],
            "error": r_nm["apply"].get("error"),
            "launched": bool(r_nm["popen_calls"]),
        }
    probes["size_only_fallback"] = size_only_results
    probes["no_metadata_guard"] = no_meta_results

    # 5. Untrusted external CDN URL
    untrusted_results: dict[str, Any] = {}
    ext_payload = build_asset_payloads()["AetherHE-Setup.exe"]
    ext_url = "https://cdn.example.invalid/downloads/AetherHE-Setup.exe"
    ext_rel = {
        "tag_name": DEFAULT_RELEASE_TAG,
        "name": f"AETHER HE {DEFAULT_RELEASE_TAG}",
        "html_url": f"https://github.com/{CANONICAL_REPO}/releases/tag/{DEFAULT_RELEASE_TAG}",
        "body": "",
        "assets": [
            make_release_asset("AetherHE-Setup.exe", ext_payload, url_override=ext_url),
        ],
    }
    for gen in GENERATIONS:
        r_ext = run_cell(
            gen,
            "windows",
            release=ext_rel,
            url_to_bytes={ext_url: ext_payload},
            sandbox_root=sandbox_root / "probe_untrusted_url",
        )
        untrusted_results[gen.id] = {
            "apply_ok": r_ext["apply"]["ok"],
            "error": r_ext["apply"].get("error"),
            "launched": bool(r_ext["popen_calls"]),
        }
    probes["untrusted_asset_url"] = untrusted_results

    # 6. Extra *setup*.exe ordering hazard (e.g. ViGEmBus_Setup.exe before AetherHE-Setup.exe)
    extra_setup_results: dict[str, Any] = {}
    decoy_bytes = b"DECOY-VIGEM-SETUP" * 32
    decoy_asset = make_release_asset("ViGEmBus_Setup.exe", decoy_bytes)
    rel_decoy, blobs_decoy = build_canonical_release(extra_assets=[decoy_asset])
    blobs_decoy[decoy_asset["browser_download_url"]] = decoy_bytes
    for gen in GENERATIONS:
        r_dec = run_cell(
            gen,
            "windows",
            release=rel_decoy,
            url_to_bytes=blobs_decoy,
            sandbox_root=sandbox_root / "probe_extra_setup",
        )
        extra_setup_results[gen.id] = {
            "picked_name": r_dec["check"].get("asset_name"),
        }
    probes["extra_setup_exe_hazard"] = extra_setup_results

    # 7. Asset state="starter" (incomplete upload) before real uploaded asset
    state_results: dict[str, Any] = {}
    starter_bytes = b"HALF-UPLOADED" * 10
    starter_asset = make_release_asset(
        "AetherHE-Setup-partial.exe",
        starter_bytes,
        state="starter",
    )
    rel_state, blobs_state = build_canonical_release(extra_assets=[starter_asset])
    blobs_state[starter_asset["browser_download_url"]] = starter_bytes
    for gen in GENERATIONS:
        r_st = run_cell(
            gen,
            "windows",
            release=rel_state,
            url_to_bytes=blobs_state,
            sandbox_root=sandbox_root / "probe_asset_state",
        )
        state_results[gen.id] = {
            "picked_name": r_st["check"].get("asset_name"),
        }
    probes["asset_state_starter"] = state_results

    # 8. v0.6.5 macOS-specific verification probes
    gen_65 = GENERATIONS[-1]
    rel_mac, blobs_mac = build_canonical_release()
    mac_dev_ver = run_cell(
        gen_65,
        "macos-arm64",
        release=rel_mac,
        url_to_bytes=blobs_mac,
        sandbox_root=sandbox_root / "probe_mac_dev_ver",
        macos_staged_version="0.7.0-dev",
    )
    mac_wrong_arch = run_cell(
        gen_65,
        "macos-arm64",
        release=rel_mac,
        url_to_bytes=blobs_mac,
        sandbox_root=sandbox_root / "probe_mac_wrong_arch",
        macos_staged_arch="x86_64",
    )
    mac_bad_sig = run_cell(
        gen_65,
        "macos-arm64",
        release=rel_mac,
        url_to_bytes=blobs_mac,
        sandbox_root=sandbox_root / "probe_mac_bad_sig",
        macos_codesign_ok=False,
    )
    mac_bad_bid = run_cell(
        gen_65,
        "macos-arm64",
        release=rel_mac,
        url_to_bytes=blobs_mac,
        sandbox_root=sandbox_root / "probe_mac_bad_bid",
        macos_staged_bundle_id="com.example.wrong",
    )
    mac_failed_auto_skip = run_cell(
        gen_65,
        "macos-arm64",
        release=rel_mac,
        url_to_bytes=blobs_mac,
        sandbox_root=sandbox_root / "probe_mac_failed_skip",
        macos_failed_version_seed=DEFAULT_RELEASE_VERSION,
        manual=False,
    )
    mac_failed_manual_retry = run_cell(
        gen_65,
        "macos-arm64",
        release=rel_mac,
        url_to_bytes=blobs_mac,
        sandbox_root=sandbox_root / "probe_mac_failed_retry",
        macos_failed_version_seed=DEFAULT_RELEASE_VERSION,
        manual=True,
    )
    mac_manual_fallback = run_cell(
        gen_65,
        "macos-arm64",
        release=rel_mac,
        url_to_bytes=blobs_mac,
        sandbox_root=sandbox_root / "probe_mac_manual",
        macos_in_place=False,
    )
    # Also test x86_64 Mac with a universal2 asset added
    uni_bytes = b"FAKE-MACOS-UNIVERSAL2-ZIP" * 64
    uni_asset = make_release_asset("AetherHE-macos-universal2.zip", uni_bytes)
    rel_uni, blobs_uni = build_canonical_release(extra_assets=[uni_asset])
    blobs_uni[uni_asset["browser_download_url"]] = uni_bytes
    mac_x86_uni = run_cell(
        gen_65,
        "macos-x86_64",
        release=rel_uni,
        url_to_bytes=blobs_uni,
        sandbox_root=sandbox_root / "probe_mac_x86_uni",
        macos_staged_arch="universal2",
    )
    probes["macos_v0.6.5"] = {
        "dev_version_rejected": {
            "apply_ok": mac_dev_ver["apply"]["ok"],
            "error": mac_dev_ver["apply"].get("error"),
        },
        "wrong_macho_arch_rejected": {
            "apply_ok": mac_wrong_arch["apply"]["ok"],
            "error": mac_wrong_arch["apply"].get("error"),
        },
        "bad_codesign_rejected": {
            "apply_ok": mac_bad_sig["apply"]["ok"],
            "error": mac_bad_sig["apply"].get("error"),
        },
        "wrong_bundle_id_rejected": {
            "apply_ok": mac_bad_bid["apply"]["ok"],
            "error": mac_bad_bid["apply"].get("error"),
        },
        "failed_version_auto_skipped": {
            "apply_ok": mac_failed_auto_skip["apply"]["ok"],
            "action": mac_failed_auto_skip["apply"].get("action"),
            "downloaded": any(
                u.endswith(".zip") for u in mac_failed_auto_skip["requested_urls"]
            ),
        },
        "failed_version_manual_retries": {
            "apply_ok": mac_failed_manual_retry["apply"]["ok"],
            "action": mac_failed_manual_retry["apply"].get("action"),
            "swap_launched": bool(mac_failed_manual_retry["popen_calls"]),
        },
        "non_bundle_manual_fallback": {
            "apply": mac_manual_fallback["apply"],
            "popen_calls": mac_manual_fallback["popen_calls"],
            "downloaded_mac_files": mac_manual_fallback["downloaded_mac_files"],
        },
        "x86_64_with_universal2": {
            "picked_name": mac_x86_uni["check"].get("asset_name"),
            "apply_ok": mac_x86_uni["apply"]["ok"],
            "action": mac_x86_uni["apply"].get("action"),
        },
    }

    # 9. Same-version direct apply_update (forward-only guard in v0.6.5)
    same_ver_results: dict[str, Any] = {}
    for gen in GENERATIONS:
        rel_same, blobs_same = build_canonical_release(tag=f"v{gen.current_version}")
        r_same = run_cell(
            gen,
            "windows",
            release=rel_same,
            url_to_bytes=blobs_same,
            sandbox_root=sandbox_root / "probe_same_version",
        )
        same_ver_results[gen.id] = {
            "check_update": r_same["check"].get("update"),
            "apply_ok": r_same["apply"]["ok"],
            "error": r_same["apply"].get("error"),
            "launched": bool(r_same["popen_calls"]),
        }
    probes["same_version_direct_apply"] = same_ver_results

    return probes


def normalize_eol(data: bytes) -> bytes:
    """Normalize CRLF/CR line endings to LF for checkout-independent source comparisons."""
    return data.replace(b"\r\n", b"\n").replace(b"\r", b"\n")


def files_match_normalized(path_a: Path, path_b: Path) -> bool:
    """Return True when two source files are identical after normalizing CRLF to LF."""
    return normalize_eol(path_a.read_bytes()) == normalize_eol(path_b.read_bytes())


def inspect_packaging_files() -> dict[str, Any]:
    """Read-only static checks on packaging and Rust manifests inside the worktree."""
    installer_text = (REPO_ROOT / "installer.iss").read_text(encoding="utf-8")
    installer_rust_path = REPO_ROOT / "installer-rust.iss"
    installer_rust_text = (
        installer_rust_path.read_text(encoding="utf-8")
        if installer_rust_path.is_file()
        else ""
    )
    cargo_ws = (REPO_ROOT / "rust" / "Cargo.toml").read_text(encoding="utf-8")
    cargo_app = (REPO_ROOT / "rust" / "aether-app" / "Cargo.toml").read_text(encoding="utf-8")
    main_rs = (REPO_ROOT / "rust" / "aether-app" / "src" / "main.rs").read_text(encoding="utf-8")
    bridge_mod_rs = (REPO_ROOT / "rust" / "aether-app" / "src" / "bridge" / "mod.rs").read_text(
        encoding="utf-8"
    )
    release_yml = (REPO_ROOT / ".github" / "workflows" / "release.yml").read_text(encoding="utf-8")
    flatpak_yml = (
        REPO_ROOT / "flatpak" / "io.github.mrwhosnexus.AetherHE.yml"
    ).read_text(encoding="utf-8")

    return {
        "updater_v0.6.5_matches_root": files_match_normalized(
            REPO_ROOT / "updater.py",
            HISTORY_DIR / "updater-v0.6.5.py",
        ),
        "installer_iss": {
            "has_appid": "AppId={{F3A4D8C2-6E22-4F4B-8C5E-7B8A1E2D3F40}" in installer_text,
            "has_default_dir": r"DefaultDirName={autopf}\AetherHE" in installer_text,
            "has_output_base": "OutputBaseFilename=AetherHE-Setup" in installer_text,
            "has_close_applications_force": "CloseApplications=force" in installer_text,
            "has_restart_applications_no": "RestartApplications=no" in installer_text,
            "has_skipifsilent_launch": "postinstall skipifsilent" in installer_text,
            "has_install_delete": "[InstallDelete]" in installer_text,
            "vigem_points_into_internal": r"{app}\_internal\vendor\ViGEmBus_Setup.exe"
            in installer_text,
        },
        "installer_rust_iss": {
            "exists": installer_rust_path.is_file(),
            "has_appid": "AppId={{F3A4D8C2-6E22-4F4B-8C5E-7B8A1E2D3F40}" in installer_rust_text,
            "has_default_dir": r"DefaultDirName={autopf}\AetherHE" in installer_rust_text,
            "has_output_base": "OutputBaseFilename=AetherHE-Setup" in installer_rust_text,
            "has_close_applications_force": "CloseApplications=force" in installer_rust_text,
            "has_install_delete_internal": (
                "[InstallDelete]" in installer_rust_text
                and r'Type: filesandordirs; Name: "{app}\_internal"' in installer_rust_text
            ),
            "has_exe_destname": (
                '#define MyAppExeName     "AetherHE.exe"' in installer_rust_text
                and 'DestName: "{#MyAppExeName}"' in installer_rust_text
            ),
            "has_interactive_skipifsilent": (
                "Flags: nowait postinstall skipifsilent runasoriginaluser" in installer_rust_text
            ),
            "has_silent_relaunch": (
                "Flags: nowait runasoriginaluser; Check: ShouldRelaunchSilently"
                in installer_rust_text
                and "WizardSilent and not HasSetupSwitch('/NORELAUNCH')" in installer_rust_text
            ),
            "vigem_points_into_vendor": (
                r'Filename: "{app}\vendor\ViGEmBus_Setup.exe"' in installer_rust_text
                and r"{app}\_internal\vendor\ViGEmBus_Setup.exe" not in installer_rust_text
            ),
            "vigem_guarded_by_fileexists": (
                r'#if FileExists("vendor\ViGEmBus_Setup.exe")' in installer_rust_text
            ),
            "default_version_is_release": (
                '#define MyAppVersion     "0.7.1"' in installer_rust_text
            ),
        },
        "rust_workspace": {
            "version_is_release": 'version = "0.7.1"' in cargo_ws,
            "bin_name_is_aether_he": 'name = "aether-he"' in cargo_app,
            "calls_macos_note_launch": "macos_note_launch()" in main_rs,
            # The healthy marker is written when the PAGE reports its UI mounted, not by
            # main.rs: shim ready probe -> api.report_ui_ready() -> bridge "report_ui_ready"
            # -> Updater::macos_note_healthy().
            "shim_probe_calls_report_ui_ready": (
                "window.pywebview.api.report_ui_ready()" in bridge_mod_rs
                and "root.children.length > 0" in bridge_mod_rs
            ),
            "report_ui_ready_reaches_note_healthy": (
                '"report_ui_ready" => json!({"ok": true, "healthy": self.updater.macos_note_healthy()})'
                in bridge_mod_rs
            ),
            "main_rs_no_longer_marks_healthy": "macos_note_healthy()" not in main_rs.replace(
                "(bridge `report_ui_ready`)", ""
            ),
            "handles_aether_selftest": "SELFTEST OK" in main_rs,
        },
        "release_yml": {
            "linux_continue_on_error": "continue-on-error: true" in release_yml,
            "requires_windows_setup": "artifacts/windows/AetherHE-Setup.exe" in release_yml,
            "requires_windows_zip": "artifacts/windows/AetherHE-windows.zip" in release_yml,
            "uses_rust_installer": "installer-rust.iss" in release_yml,
        },
        "flatpak_manifest": {
            "app_id_ok": "app-id: io.github.mrwhosnexus.AetherHE" in flatpak_yml,
            "has_talk_flatpak": "--talk-name=org.freedesktop.Flatpak" in flatpak_yml,
            "has_talk_portal": "--talk-name=org.freedesktop.portal.Flatpak" in flatpak_yml,
            "runtime_gnome_49": "runtime-version: '49'" in flatpak_yml,
        },
    }


def run_all(sandbox_root: Path | None = None) -> dict[str, Any]:
    """Execute the full generation x platform matrix, edge probes, and static checks."""
    created_temp = sandbox_root is None
    if sandbox_root is None:
        base_tmp = REPO_ROOT / ".tmp_updater_compat"
        base_tmp.mkdir(parents=True, exist_ok=True)
        sandbox_root = Path(tempfile.mkdtemp(prefix="run-", dir=str(base_tmp)))
    try:
        release, url_to_bytes = build_canonical_release()
        matrix: list[dict[str, Any]] = []
        for gen in GENERATIONS:
            for plat in PLATFORMS:
                matrix.append(
                    run_cell(
                        gen,
                        plat,
                        release=release,
                        url_to_bytes=url_to_bytes,
                        sandbox_root=sandbox_root / "matrix",
                    )
                )
        probes = run_edge_probes(sandbox_root / "probes")
        packaging = inspect_packaging_files()
        return {
            "release_fixture": release,
            "matrix": matrix,
            "probes": probes,
            "packaging": packaging,
        }
    finally:
        if created_temp:
            shutil.rmtree(sandbox_root, ignore_errors=True)
            parent = sandbox_root.parent
            try:
                if parent.name == ".tmp_updater_compat" and not any(parent.iterdir()):
                    parent.rmdir()
            except OSError:
                pass


def main(argv: list[str] | None = None) -> int:
    args = argv if argv is not None else sys.argv[1:]
    report = run_all()
    if "--json" in args:
        print(json.dumps(report, indent=2, default=str))
        return 0

    print("=== Updater Compatibility Matrix (canonical Rust release " + DEFAULT_RELEASE_TAG + ") ===")
    print(f"{'Generation':<16} {'Platform':<14} {'(a)Newer':<9} {'(b)Asset':<28} {'(c/d)Apply':<22}")
    print("-" * 95)
    for row in report["matrix"]:
        chk = row["check"]
        app = row["apply"]
        newer = "YES" if chk.get("newer") else "NO"
        asset = chk.get("asset_name") or "NONE"
        if app and app.get("ok"):
            app_str = f"OK:{app.get('action')}"
        else:
            app_str = f"FAIL:{(app or {}).get('error', '?')[:16]}"
        print(f"{row['generation']:<16} {row['platform']:<14} {newer:<9} {asset:<28} {app_str:<22}")

    print("\n=== Key Failure / Hazard Probes ===")
    print("old_repo_404:", report["probes"]["old_repo_404"]["check"])
    print(
        "tampered_sha256 accepted by:",
        [g for g, r in report["probes"]["tampered_sha256"].items() if r["launched"]],
    )
    print(
        "size_only_fallback accepted by:",
        [g for g, r in report["probes"]["size_only_fallback"].items() if r["launched"]],
    )
    print(
        "no_metadata fail-open:",
        [g for g, r in report["probes"]["no_metadata_guard"].items() if r["launched"]],
    )
    print(
        "untrusted_url refused by:",
        [g for g, r in report["probes"]["untrusted_asset_url"].items() if not r["apply_ok"]],
    )
    print(
        "extra_setup_exe picked wrong asset in:",
        [
            g
            for g, r in report["probes"]["extra_setup_exe_hazard"].items()
            if r["picked_name"] != "AetherHE-Setup.exe"
        ],
    )
    print("macos_v0.6.5 probes:", json.dumps(report["probes"]["macos_v0.6.5"]))
    print("packaging static audit:", json.dumps(report["packaging"]))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
