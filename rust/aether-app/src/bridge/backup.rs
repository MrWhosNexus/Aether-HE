//! Original-state backup (bridge side): wraps a freshly opened driver so the first write of any kind takes the
//! original snapshot (see `crate::backups`), and the three methods the Settings page calls.
//!
//! `restore_original` / `undo_restore_original` never write unless `confirm` is `true` (the page asks the user
//! first; the bridge does not trust that). Both run under the session lock, hold the driver link for the whole
//! restore (so reads, writes and read-backs never interleave with the live reader, the host effect engine, the Fn
//! patch or the typing assist), stop the host effect engine first, and take a safety snapshot of the present state
//! before the first write. Contents of a backup (macro events, key bindings) are never logged and never leave this
//! machine: the status answer carries counts and a hash prefix only.

use super::session::Session;
use super::*;
use crate::backups::{BackupStore, Kind, OriginalGate, Stored, Summary};
use aether_device::guarded::Guarded;

pub(crate) const METHODS: &[&str] = &["backup_status", "restore_original", "undo_restore_original"];

/// The registry `protocol` value of the Win60 family (see `aether_device::session::build_driver`).
const WIN60_PROTOCOL: &str = "protocol";
/// Safety copies the status answer lists.
const SAFETY_LISTED: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Original,
    LatestSafety,
}

/// Remarks stored with a snapshot: undo records from other features that were on disk when it was taken (D4).
pub(crate) fn pending_record_notes(settings_path: &std::path::Path) -> Vec<String> {
    let mut notes = Vec::new();
    let value: Option<Value> = std::fs::read_to_string(settings_path).ok().and_then(|t| serde_json::from_str(&t).ok());
    if value.as_ref().is_some_and(|v| v.get("writing").is_some_and(|w| !w["restore"].is_null())) {
        notes.push("a writing-mode undo record was on disk, so this may include writing-mode changes (writing mode saves that record just before its own first write, so it can also be a clean state)".into());
    }
    if value.as_ref().is_some_and(|v| v.get("typing").is_some_and(|t| !t["fn"].is_null())) {
        notes.push("the typing assist's Fn-key undo record was on disk, so this may include its F13/F14 patch on the Fn layer".into());
    }
    notes
}

impl Bridge {
    pub(crate) fn call_backup(&self, method: &str, a: &[Value]) -> Option<Value> {
        Some(match method {
            "backup_status" => self.backup_status(),
            "restore_original" => self.restore_backup(Source::Original, arg(a, 0)),
            "undo_restore_original" => self.restore_backup(Source::LatestSafety, arg(a, 0)),
            _ => return None,
        })
    }

    /// Wrap a freshly opened driver so its first write takes the original snapshot. Boards whose driver cannot
    /// capture (MINI 60, magnet, inert) are returned as they are (D3).
    pub(crate) fn backup_guard(&self, s: &mut Session, drv: Arc<dyn Driver>, serial: Option<&str>)
        -> Arc<dyn Driver> {
        s.backup = None;
        if !self.hw.original_backup() || !drv.supports("original_backup") {
            return drv;
        }
        let store = Arc::new(BackupStore::new(&self.udd));
        let dir = store.board_dir(&s.board.slug, serial);
        let settings_path = self.settings.path();
        let gate = Arc::new(OriginalGate::new(
            store,
            dir,
            &s.board.slug,
            s.km.clone(),
            Box::new(move || pending_record_notes(&settings_path)),
        ));
        s.backup = Some(gate.clone());
        Arc::new(Guarded::new(drv, gate))
    }

    fn store(&self) -> BackupStore {
        BackupStore::new(&self.udd)
    }

    pub(crate) fn backup_status(&self) -> Value {
        let s = self.sess();
        let board = s.board.clone();
        let supported = match &s.drv {
            Some(d) => d.supports("original_backup"),
            None => board.protocol.as_deref() == Some(WIN60_PROTOCOL),
        };
        let mut out = json!({
            "ok": true, "supported": supported, "connected": s.drv.is_some(), "board": board.slug,
            "original": null, "damaged": null, "safety": [], "pending": null,
            "notReadable": aether_device::win60::BACKUP_NOT_READABLE,
        });
        if !supported {
            return out;
        }
        let store = self.store();
        let dir = match &s.backup {
            Some(g) => g.dir().to_path_buf(),
            None => store.board_dir(&board.slug, s.serial.as_deref()),
        };
        match store.load_original(&dir) {
            Ok(Some(o)) => out["original"] = json!(Summary::of(crate::backups::ORIGINAL_FILE, &o)),
            Ok(None) => {}
            Err(e) => out["damaged"] = json!(e.to_string()),
        }
        let safety: Vec<Summary> = store
            .list_safety(&dir)
            .iter()
            .take(SAFETY_LISTED)
            .map(|(file, st)| Summary::of(file, st))
            .collect();
        out["safety"] = json!(safety);
        out["pending"] = json!(s.backup.as_ref().and_then(|g| g.refusal()));
        out
    }

    /// What stops a restore from running now (a feature whose own undo record the restore would orphan). The typing
    /// assist is not a blocker: the restore turns it off first and it undoes its own Fn patch and board changes.
    fn restore_blockers(&self, _s: &Session) -> Option<String> {
        None
    }

    fn restore_backup(&self, source: Source, confirm: &Value) -> Value {
        if confirm != &Value::Bool(true) {
            return fail("restoring needs confirmation");
        }
        let mut s = self.sess();
        let d = match self.need_drv(&s) {
            Ok(d) => d,
            Err(e) => return e,
        };
        if !d.supports("original_backup") {
            return dfail(&DriverError::Unsupported("original_backup"));
        }
        if s.calibrating {
            return fail("Calibration in progress - finish it first");
        }
        if self.capture_running() {
            return fail("Stop the board-submission capture first");
        }
        let (Some(gate), Some(km), Some(ctx)) = (s.backup.clone(), s.km.clone(), self.keymap_ctx(&s)) else {
            return fail("no backup is available for this board");
        };
        if let Some(why) = self.restore_blockers(&s) {
            return fail(why);
        }
        let store = self.store();
        let (target, label) = match source {
            Source::Original => match store.load_original(gate.dir()) {
                Ok(Some(o)) => (o, "before restoring the original"),
                Ok(None) => return fail("no original state has been saved for this keyboard yet"),
                Err(e) => return fail(format!("the saved original is unusable: {e}")),
            },
            Source::LatestSafety => match store.list_safety(gate.dir()).into_iter().next() {
                Some((_, st)) => (st, "before undoing a restore"),
                None => return fail("there is no earlier restore to undo"),
            },
        };
        // The typing assist undoes itself first (hook out, its board changes and Fn patch undone, in its own order) and
        // stays off until the owner turns it on again.
        if let Err(error) = self.typing_off_for_restore(&mut s) {
            return error;
        }
        // Nothing may stream into the pages the restore rewrites.
        self.stop_engine(&mut s);

        let board = s.board.slug.clone();
        let mut safety_file: Option<String> = None;
        let dir = gate.dir().to_path_buf();
        let mut persist = |state: &aether_device::backup::DeviceState| -> Result<(), String> {
            let stored = Stored::new(Kind::Safety, &board, vec![label.to_string()], state.clone());
            safety_file = Some(store.save_safety(&dir, &stored).map_err(|e| e.to_string())?);
            Ok(())
        };
        let result = d.restore_state(&km, &ctx, &target.state, &mut persist);
        let report = match result {
            Ok(r) => r,
            Err(e) => return fail(e),
        };
        // A restore that changed nothing must not bury the copy "Undo" should bring back: the safety copy it
        // just took is the target again (equal by the driver's own comparison), so drop that one file, which
        // this call created a moment ago.
        if report.complete() && report.restored.is_empty() {
            if let Some(file) = safety_file.take() {
                let _ = std::fs::remove_file(gate.dir().join(file));
            }
        }
        // What the app remembered about the board is no longer true.
        s.trig_mode.clear();
        s.socd_last = None;
        s.light_src = None;
        s.remaps.clear();
        s.deadband.clear();
        s.act_mm.lock().unwrap_or_else(|e| e.into_inner()).clear();
        s.fn_layer = d.read_keymap_layer(true).ok().flatten();

        let mut out = json!({
            "ok": report.complete(),
            "restored": report.restored, "unchanged": report.unchanged,
            "failed": report.failed, "notes": report.notes, "notRestorable": report.not_restorable,
            "safety": safety_file, "source": if source == Source::Original { "original" } else { "safety" },
        });
        if !report.complete() {
            let names: Vec<&str> = report.failed.iter().map(|f| f.table.as_str()).collect();
            out["error"] = json!(format!(
                "{} table(s) could not be restored: {}. The earlier state is saved; the others were restored.",
                names.len(),
                names.join(", ")
            ));
        }
        out
    }
}

#[cfg(test)]
#[path = "backup_tests.rs"]
mod tests;
