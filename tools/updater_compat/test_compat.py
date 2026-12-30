"""Offline unit tests proving every updater generation x platform compatibility outcome."""
from __future__ import annotations

import logging
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from tools.updater_compat import harness


class UpdaterCompatTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        logging.getLogger("aether.update").addHandler(logging.NullHandler())
        logging.getLogger("aether.update").propagate = False
        base_tmp = REPO_ROOT / ".tmp_updater_compat"
        base_tmp.mkdir(parents=True, exist_ok=True)
        cls._sandbox = Path(tempfile.mkdtemp(prefix="unittest-", dir=str(base_tmp)))
        cls.report = harness.run_all(cls._sandbox)
        cls.by_cell = {
            (r["generation"], r["platform"]): r for r in cls.report["matrix"]
        }

    @classmethod
    def tearDownClass(cls) -> None:
        shutil.rmtree(cls._sandbox, ignore_errors=True)
        parent = cls._sandbox.parent
        try:
            if parent.name == ".tmp_updater_compat" and not any(parent.iterdir()):
                parent.rmdir()
        except OSError:
            pass

    def test_v0_6_5_history_snapshot_matches_root_updater(self) -> None:
        self.assertTrue(self.report["packaging"]["updater_v0.6.5_matches_root"])

    def test_crlf_lf_normalization_is_checkout_independent(self) -> None:
        lf_file = self._sandbox / "sample_lf.py"
        crlf_file = self._sandbox / "sample_crlf.py"
        diff_file = self._sandbox / "sample_diff.py"
        lf_file.write_bytes(b"line1\nline2\nline3\n")
        crlf_file.write_bytes(b"line1\r\nline2\r\nline3\r\n")
        diff_file.write_bytes(b"line1\nchanged\nline3\n")
        self.assertTrue(harness.files_match_normalized(lf_file, crlf_file))
        self.assertFalse(harness.files_match_normalized(lf_file, diff_file))

    def test_all_generations_see_v0_7_0_as_newer_and_pick_windows_installer(self) -> None:
        for gen in harness.GENERATIONS:
            row = self.by_cell[(gen.id, "windows")]
            self.assertTrue(row["check"]["ok"], gen.id)
            self.assertTrue(row["check"]["newer"], gen.id)
            self.assertTrue(row["check"]["update"], gen.id)
            self.assertEqual(row["check"]["asset_name"], "AetherHE-Setup.exe", gen.id)
            self.assertTrue(row["apply"]["ok"], gen.id)
            self.assertEqual(row["apply"]["action"], "installer_launched", gen.id)
            self.assertTrue(row["apply"]["quit"], gen.id)
            self.assertEqual(len(row["popen_calls"]), 1, gen.id)
            cmd = row["popen_calls"][0]["cmd"]
            self.assertTrue(cmd[0].endswith("AetherHE-Setup.exe"), cmd)
            self.assertEqual(cmd[1:], ["/SILENT", "/NOCANCEL"], gen.id)

    def test_v0_1_1_to_v0_3_0_hits_pre_rename_repo_and_strands_if_redirect_fails(self) -> None:
        row = self.by_cell[("v0.1.1-v0.3.0", "windows")]
        self.assertEqual(
            row["requested_urls"][0],
            "https://api.github.com/repos/MrWhosNexus/aether-linux-app/releases/latest",
        )
        probe_404 = self.report["probes"]["old_repo_404"]
        self.assertEqual(
            probe_404["requested_url"],
            "https://api.github.com/repos/MrWhosNexus/aether-linux-app/releases/latest",
        )
        self.assertTrue(probe_404["check"]["ok"])
        self.assertFalse(probe_404["check"]["update"])
        self.assertEqual(probe_404["check"]["reason"], "no releases yet")

    def test_all_generations_flatpak_install_and_cleanup_boundary(self) -> None:
        for gen in harness.GENERATIONS:
            row = self.by_cell[(gen.id, "flatpak")]
            self.assertTrue(row["check"]["update"], gen.id)
            self.assertEqual(row["check"]["asset_name"], "AetherHE.flatpak", gen.id)
            self.assertTrue(row["apply"]["ok"], gen.id)
            self.assertEqual(row["apply"]["action"], "installed", gen.id)
            self.assertTrue(row["apply"]["restart"], gen.id)
            self.assertEqual(len(row["run_calls"]), 1, gen.id)
            cmd = row["run_calls"][0]["cmd"]
            self.assertEqual(cmd[:2], ["flatpak-spawn", "--host"], gen.id)
            self.assertEqual(
                cmd[3:9],
                ["flatpak", "install", "--user", "--reinstall", "--noninteractive", "-y"],
                gen.id,
            )
            self.assertTrue(cmd[9].endswith("AetherHE.flatpak"), cmd)
            # v0.1.1..v0.4.6 leave AetherHE.flatpak behind; v0.5.0+ delete it.
            self.assertEqual(row["flatpak_leftover"], not gen.cleans_flatpak_bundle, gen.id)

    def test_all_generations_bare_linux_downloads_without_installing(self) -> None:
        for gen in harness.GENERATIONS:
            row = self.by_cell[(gen.id, "linux")]
            self.assertTrue(row["check"]["update"], gen.id)
            self.assertEqual(row["check"]["asset_name"], "AetherHE.flatpak", gen.id)
            self.assertTrue(row["apply"]["ok"], gen.id)
            self.assertEqual(row["apply"]["action"], "downloaded", gen.id)
            self.assertEqual(row["popen_calls"], [], gen.id)
            self.assertEqual(row["run_calls"], [], gen.id)

    def test_macos_arm64_only_works_on_v0_6_5(self) -> None:
        for gen in harness.GENERATIONS:
            row = self.by_cell[(gen.id, "macos-arm64")]
            self.assertTrue(row["check"]["newer"], gen.id)
            if gen.has_macos_support:
                self.assertTrue(row["check"]["update"], gen.id)
                self.assertEqual(row["check"]["asset_name"], "AetherHE-macos-arm64.zip")
                self.assertTrue(row["apply"]["ok"])
                self.assertEqual(row["apply"]["action"], "installer_launched")
                self.assertTrue(row["apply"]["quit"])
                # Verify ditto, codesign, and detached swap.sh launch
                run_bins = [c["cmd"][0] for c in row["run_calls"]]
                self.assertEqual(run_bins, ["/usr/bin/ditto", "/usr/bin/codesign"])
                self.assertEqual(len(row["popen_calls"]), 1)
                swap_cmd = row["popen_calls"][0]["cmd"]
                self.assertEqual(swap_cmd[0], "/bin/sh")
                self.assertTrue(swap_cmd[1].endswith("swap.sh"))
                self.assertEqual(swap_cmd[11], harness.DEFAULT_RELEASE_VERSION)
                self.assertTrue(swap_cmd[12].endswith("healthy-" + harness.DEFAULT_RELEASE_VERSION))
                self.assertEqual(swap_cmd[13], "90")
                self.assertTrue(swap_cmd[14].endswith("launching-" + harness.DEFAULT_RELEASE_VERSION))
            else:
                self.assertFalse(row["check"]["update"], gen.id)
                self.assertIsNone(row["check"]["asset_name"], gen.id)
                self.assertFalse(row["apply"]["ok"], gen.id)
                self.assertIn("no installable asset", row["apply"]["error"])

    def test_macos_x86_64_refused_on_arm64_only_release_for_all_generations(self) -> None:
        for gen in harness.GENERATIONS:
            row = self.by_cell[(gen.id, "macos-x86_64")]
            self.assertTrue(row["check"]["newer"], gen.id)
            self.assertFalse(row["check"]["update"], gen.id)
            self.assertIsNone(row["check"]["asset_name"], gen.id)
            self.assertFalse(row["apply"]["ok"], gen.id)

        # Adding a universal2 zip enables v0.6.5 x86_64 macOS
        uni_probe = self.report["probes"]["macos_v0.6.5"]["x86_64_with_universal2"]
        self.assertEqual(uni_probe["picked_name"], "AetherHE-macos-universal2.zip")
        self.assertTrue(uni_probe["apply_ok"])
        self.assertEqual(uni_probe["action"], "installer_launched")

    def test_prerelease_and_dev_suffixes_compare_equal_to_final_in_all_generations(self) -> None:
        for gen in harness.GENERATIONS:
            vc = self.report["probes"]["version_compare"][gen.id]
            self.assertTrue(vc["v0.7.0_gt_current"], gen.id)
            self.assertTrue(vc["v1.0.0_gt_current"], gen.id)
            self.assertFalse(vc["v0.7.0_gt_0.7.0-rc.1"], gen.id)
            self.assertFalse(vc["v0.7.0_gt_0.7.0-dev"], gen.id)
            self.assertFalse(vc["v0.7.0-rc.1_gt_0.7.0"], gen.id)
            self.assertTrue(vc["v0.7.0_gt_0.6.90"], gen.id)

    def test_integrity_boundaries_across_generations(self) -> None:
        for gen in harness.GENERATIONS:
            tamp = self.report["probes"]["tampered_sha256"][gen.id]
            trunc = self.report["probes"]["truncated_size"][gen.id]
            so = self.report["probes"]["size_only_fallback"][gen.id]
            nm = self.report["probes"]["no_metadata_guard"][gen.id]
            ext = self.report["probes"]["untrusted_asset_url"][gen.id]

            if gen.has_integrity_check:
                self.assertFalse(tamp["apply_ok"], gen.id)
                self.assertFalse(tamp["launched"], gen.id)
                self.assertFalse(trunc["apply_ok"], gen.id)
                self.assertFalse(trunc["launched"], gen.id)
                # Size-only fallback succeeds when digest is absent but size matches
                self.assertTrue(so["apply_ok"], gen.id)
                self.assertTrue(so["launched"], gen.id)
            else:
                # v0.1.1..v0.4.1 perform zero integrity checks
                self.assertTrue(tamp["apply_ok"], gen.id)
                self.assertTrue(tamp["launched"], gen.id)
                self.assertTrue(trunc["apply_ok"], gen.id)
                self.assertTrue(trunc["launched"], gen.id)

            # Fail-closed guard when BOTH digest and size are absent (v0.5.0+)
            if gen.fail_closed_no_metadata:
                self.assertFalse(nm["apply_ok"], gen.id)
                self.assertFalse(nm["launched"], gen.id)
            else:
                self.assertTrue(nm["apply_ok"], gen.id)
                self.assertTrue(nm["launched"], gen.id)

            # URL pinning (v0.6.2+)
            if gen.has_url_pinning:
                self.assertFalse(ext["apply_ok"], gen.id)
                self.assertFalse(ext["launched"], gen.id)
            else:
                self.assertTrue(ext["apply_ok"], gen.id)
                self.assertTrue(ext["launched"], gen.id)

    def test_extra_setup_exe_and_asset_state_hazards(self) -> None:
        for gen in harness.GENERATIONS:
            # Uploading another *setup*.exe before AetherHE-Setup.exe breaks EVERY generation
            self.assertEqual(
                self.report["probes"]["extra_setup_exe_hazard"][gen.id]["picked_name"],
                "ViGEmBus_Setup.exe",
                gen.id,
            )
            # Half-uploaded asset (state="starter") is picked by v0.1.1..v0.4.1 and skipped by v0.4.2+
            picked_state = self.report["probes"]["asset_state_starter"][gen.id]["picked_name"]
            if gen.has_state_filter:
                self.assertEqual(picked_state, "AetherHE-Setup.exe", gen.id)
            else:
                self.assertEqual(picked_state, "AetherHE-Setup-partial.exe", gen.id)

    def test_macos_v0_6_5_staged_bundle_rejections_and_manual_fallback(self) -> None:
        mp = self.report["probes"]["macos_v0.6.5"]
        self.assertFalse(mp["dev_version_rejected"]["apply_ok"])
        self.assertIn("0.7.0-dev", mp["dev_version_rejected"]["error"])
        self.assertFalse(mp["wrong_macho_arch_rejected"]["apply_ok"])
        self.assertIn("x86_64", mp["wrong_macho_arch_rejected"]["error"])
        self.assertFalse(mp["bad_codesign_rejected"]["apply_ok"])
        self.assertIn("code signature", mp["bad_codesign_rejected"]["error"])
        self.assertFalse(mp["wrong_bundle_id_rejected"]["apply_ok"])
        self.assertIn("bundle id", mp["wrong_bundle_id_rejected"]["error"])
        self.assertTrue(mp["failed_version_auto_skipped"]["apply_ok"])
        self.assertEqual(mp["failed_version_auto_skipped"]["action"], "skipped")
        self.assertFalse(mp["failed_version_auto_skipped"]["downloaded"])
        self.assertTrue(mp["failed_version_manual_retries"]["apply_ok"])
        self.assertEqual(mp["failed_version_manual_retries"]["action"], "installer_launched")
        self.assertTrue(mp["failed_version_manual_retries"]["swap_launched"])
        self.assertTrue(mp["non_bundle_manual_fallback"]["apply"]["ok"])
        self.assertEqual(mp["non_bundle_manual_fallback"]["apply"]["action"], "downloaded")
        self.assertTrue(mp["non_bundle_manual_fallback"]["apply"]["manual"])
        self.assertEqual(
            mp["non_bundle_manual_fallback"]["downloaded_mac_files"],
            ["AetherHE-macos-arm64.zip"],
        )

    def test_same_version_direct_apply_only_blocked_by_v0_6_5(self) -> None:
        for gen in harness.GENERATIONS:
            sv = self.report["probes"]["same_version_direct_apply"][gen.id]
            self.assertFalse(sv["check_update"], gen.id)
            if gen.has_forward_only_apply:
                self.assertFalse(sv["apply_ok"], gen.id)
                self.assertFalse(sv["launched"], gen.id)
            else:
                self.assertTrue(sv["apply_ok"], gen.id)
                self.assertTrue(sv["launched"], gen.id)

    def test_static_packaging_findings(self) -> None:
        pkg = self.report["packaging"]
        self.assertTrue(pkg["installer_iss"]["has_appid"])
        self.assertTrue(pkg["installer_iss"]["has_default_dir"])
        self.assertTrue(pkg["installer_iss"]["has_output_base"])
        self.assertTrue(pkg["installer_iss"]["has_close_applications_force"])
        self.assertTrue(pkg["installer_iss"]["has_restart_applications_no"])
        self.assertTrue(pkg["installer_iss"]["has_skipifsilent_launch"])
        self.assertFalse(pkg["installer_iss"]["has_install_delete"])
        self.assertTrue(pkg["installer_iss"]["vigem_points_into_internal"])
        rust_iss = pkg["installer_rust_iss"]
        self.assertTrue(rust_iss["exists"])
        self.assertTrue(rust_iss["has_appid"])
        self.assertTrue(rust_iss["has_default_dir"])
        self.assertTrue(rust_iss["has_output_base"])
        self.assertTrue(rust_iss["has_close_applications_force"])
        self.assertTrue(rust_iss["has_install_delete_internal"])
        self.assertTrue(rust_iss["has_exe_destname"])
        self.assertTrue(rust_iss["has_interactive_skipifsilent"])
        self.assertTrue(rust_iss["has_silent_relaunch"])
        self.assertTrue(rust_iss["vigem_points_into_vendor"])
        self.assertTrue(rust_iss["vigem_guarded_by_fileexists"])
        self.assertTrue(rust_iss["default_version_is_release"])
        self.assertFalse(pkg["release_yml"]["uses_rust_installer"])
        self.assertTrue(pkg["rust_workspace"]["version_is_release"])
        self.assertTrue(pkg["rust_workspace"]["bin_name_is_aether_he"])
        self.assertTrue(pkg["rust_workspace"]["calls_macos_note_launch"])
        self.assertTrue(pkg["rust_workspace"]["shim_probe_calls_report_ui_ready"])
        self.assertTrue(pkg["rust_workspace"]["report_ui_ready_reaches_note_healthy"])
        self.assertTrue(pkg["rust_workspace"]["main_rs_no_longer_marks_healthy"])
        self.assertFalse(pkg["rust_workspace"]["handles_aether_selftest"])


if __name__ == "__main__":
    unittest.main()
