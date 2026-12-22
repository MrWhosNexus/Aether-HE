//! The original-state backup through the bridge, against the stateful fake Win60 board (no hardware).

use super::testkit::*;
use super::*;
use crate::backups::{BackupStore, ORIGINAL_FILE};
use aether_device::fake_board::FakeBoard;
use aether_device::{LightRange, Win60};
use std::time::Duration;

struct Rig {
    b: Bridge,
    board: FakeBoard,
}

fn rig(name: &str) -> Rig {
    let indices = keymap().indices();
    let board = FakeBoard::new(&indices);
    let mut win = Win60::new(Box::new(board.link()), LightRange::default());
    win.table_read_timeout = Duration::from_millis(80);
    win.trigger_read_timeout = Duration::from_millis(5);
    win.trigger_read_grace = Duration::from_millis(10);
    win.restore_pause = Duration::ZERO;
    let hw = MockHardware::with_driver(Arc::new(win)).with_backups();
    let b = bridge_with(name, hw);
    assert_eq!(b.call("connect", &[])["ok"], true);
    board.clear_log();
    Rig { b, board }
}

fn light(b: &Bridge) -> Value {
    b.call("set_light", &[json!(0), json!(255), json!(0), json!(0)])
}

fn original_path(r: &Rig) -> std::path::PathBuf {
    let s = r.b.sess();
    s.backup.as_ref().unwrap().dir().join(ORIGINAL_FILE)
}

/// Every table the backup covers, for before/after comparisons.
fn tables(r: &Rig) -> Vec<(String, Vec<u8>)> {
    let mut names: Vec<String> = ["keymap.base", "keymap.fn", "trigger", "deadband", "switch", "paint.active",
                                  "paint.slot0", "paint.slot1"].map(String::from).to_vec();
    names.extend((0..10).map(|i| format!("macro.{i}")));
    names.into_iter().map(|n| { let t = r.board.table(&n); (n, t) }).collect()
}

fn scramble(r: &Rig) {
    let mut base = r.board.table("keymap.base");
    base[4 * 15 + 1] = 0x2A;
    r.board.set_table("keymap.base", base);
    let mut f = r.board.table("keymap.fn");
    f[4 * 20] = 9;
    r.board.set_table("keymap.fn", f);
    let mut m = vec![0u8; 256];
    m[..8].copy_from_slice(&[2, 0, 0, 4, 0, 1, 0, 0]);
    m[8..12].copy_from_slice(&[4, 0x10, 0, 20]);
    r.board.set_table("macro.2", m);
    r.board.set_trigger(keymap().indices()[3], (12, 90, 15, 20));
    let mut d = r.board.table("deadband");
    d[10] ^= 7;
    r.board.set_table("deadband", d);
    let mut sw = r.board.table("switch");
    sw[5] ^= 3;
    r.board.set_table("switch", sw);
    let mut p = r.board.table("paint.slot1");
    p[0] ^= 0xFF;
    r.board.set_table("paint.slot1", p);
    r.board.set_table("paint.active", vec![1]);
}

#[test]
fn the_first_write_takes_the_original_first_and_later_writes_do_not_touch_it() {
    let r = rig("backup-first");
    let before = tables(&r);
    assert!(!original_path(&r).exists());
    assert_eq!(light(&r.b), json!({"ok": true}));
    let store = BackupStore::new(&r.b.udd);
    let dir = r.b.sess().backup.as_ref().unwrap().dir().to_path_buf();
    let original = store.load_original(&dir).unwrap().expect("the original exists after the first write");
    for (name, bytes) in &before {
        assert_eq!(original.state.table(name).unwrap(), &bytes[..], "{name}");
    }
    assert!(r.board.write_log().iter().any(|w| w.kind == "other"), "the write itself went out");
    // A later write after the board changed does not replace it.
    scramble(&r);
    let hash = original.sha256.clone();
    assert_eq!(light(&r.b), json!({"ok": true}));
    assert_eq!(store.load_original(&dir).unwrap().unwrap().sha256, hash);
}

#[test]
fn an_incomplete_snapshot_refuses_the_first_write_and_a_retry_can_succeed() {
    let r = rig("backup-incomplete");
    let key = keymap().indices()[5];
    // 3 sweeps of one silent key = one failed attempt.
    r.board.silence_key(key, 3);
    let refused = light(&r.b);
    assert_eq!(refused["ok"], false);
    let msg = refused["error"].as_str().unwrap();
    assert!(msg.contains("Nothing was written to the keyboard"), "{msg}");
    assert!(r.board.write_log().is_empty(), "no byte reached the board");
    assert!(!original_path(&r).exists());
    let status = r.b.call("backup_status", &[]);
    assert!(status["pending"].as_str().unwrap().contains("Nothing was written"));
    // The next attempt reads everything and the write goes through.
    assert_eq!(light(&r.b), json!({"ok": true}));
    assert!(original_path(&r).exists());
    assert!(r.b.call("backup_status", &[])["pending"].is_null());
}

#[test]
fn a_damaged_original_refuses_every_write_and_is_never_replaced() {
    let r = rig("backup-damaged");
    let path = original_path(&r);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"{ not json").unwrap();
    let refused = light(&r.b);
    assert_eq!(refused["ok"], false);
    assert!(refused["error"].as_str().unwrap().contains("damaged"), "{refused}");
    assert!(r.board.write_log().is_empty(), "written: {:02x?}", r.board.write_log());
    assert_eq!(std::fs::read(&path).unwrap(), b"{ not json");
    assert!(r.b.call("backup_status", &[])["damaged"].is_string());
}

#[test]
fn a_tampered_original_fails_its_checksum() {
    let r = rig("backup-tamper");
    assert_eq!(light(&r.b)["ok"], true);
    let path = original_path(&r);
    let text = std::fs::read_to_string(&path).unwrap();
    let edited = text.replacen("\"keymap.base\": \"", "\"keymap.base\": \"ff", 1);
    assert_ne!(text, edited);
    std::fs::write(&path, edited).unwrap();
    // A fresh connection builds a fresh gate, which loads the file and finds it untrustworthy.
    r.b.call("disconnect", &[]);
    assert_eq!(r.b.call("connect", &[])["ok"], true);
    r.board.clear_log();
    let refused = light(&r.b);
    assert_eq!(refused["ok"], false);
    assert!(refused["error"].as_str().unwrap().contains("damaged"));
    assert!(r.board.write_log().is_empty(), "written: {:02x?}", r.board.write_log());
}

#[test]
fn restore_needs_the_confirmation_and_writes_nothing_without_it() {
    let r = rig("backup-confirm");
    assert_eq!(light(&r.b)["ok"], true);
    scramble(&r);
    r.board.clear_log();
    for args in [vec![], vec![json!(false)], vec![json!("yes")], vec![json!(1)]] {
        let out = r.b.call("restore_original", &args);
        assert_eq!(out["ok"], false);
        assert_eq!(out["error"], "restoring needs confirmation");
    }
    assert!(r.board.write_log().is_empty(), "written: {:02x?}", r.board.write_log());
}

#[test]
fn restore_original_puts_every_table_back_after_a_safety_copy_and_can_be_undone() {
    let r = rig("backup-restore");
    let before = tables(&r);
    assert_eq!(light(&r.b)["ok"], true);
    scramble(&r);
    let changed = tables(&r);
    assert_ne!(before, changed);
    r.board.clear_log();

    let out = r.b.call("restore_original", &[json!(true)]);
    assert_eq!(out["ok"], true, "{out}");
    assert!(out["failed"].as_array().unwrap().is_empty());
    assert!(out["notRestorable"].as_array().unwrap().len() >= 3, "lighting, SOCD and poll rate are listed");
    // The board holds the original again (keymap.base is compared composed: zero entries are the default).
    let after = tables(&r);
    for ((name, old), (_, now)) in before.iter().zip(&after) {
        if name == "keymap.base" {
            let ctx = r.b.keymap_ctx(&r.b.sess()).unwrap();
            let none = std::collections::BTreeMap::new();
            let c = |t: &[u8]| aether_protocol::compose_base_keymap(t, &ctx.default_hids, &ctx.layer_indices, &none);
            assert_eq!(c(old), c(now), "{name}");
        } else if name.starts_with("macro.") {
            // A never-written slot (all 0xFF) comes back as the unused image (all 0x00): both mean "no macro".
            assert!(aether_protocol::parse_macro_table(old).is_none() == aether_protocol::parse_macro_table(now).is_none(),
                    "{name}");
            if aether_protocol::parse_macro_table(old).is_some() {
                assert_eq!(old, now, "{name}");
            }
        } else {
            assert_eq!(old, now, "{name}");
        }
    }
    let safety = out["safety"].as_str().unwrap().to_string();
    assert!(safety.starts_with("safety-"));
    let status = r.b.call("backup_status", &[]);
    assert_eq!(status["safety"].as_array().unwrap().len(), 1);

    // Undo: the scrambled state comes back.
    let undone = r.b.call("undo_restore_original", &[json!(true)]);
    assert_eq!(undone["ok"], true, "{undone}");
    let again = tables(&r);
    for ((name, was), (_, now)) in changed.iter().zip(&again) {
        if name != "keymap.base" {
            assert_eq!(was, now, "{name}");
        }
    }
    assert_eq!(again[0].1[4 * 15 + 1], 0x2A, "the scrambled base layer is back too");
    assert_eq!(r.b.call("backup_status", &[])["safety"].as_array().unwrap().len(), 2);
}

#[test]
fn a_restore_that_cannot_confirm_a_table_says_which() {
    let r = rig("backup-partial");
    assert_eq!(light(&r.b)["ok"], true);
    scramble(&r);
    r.board.ignore_writes("switch", true);
    let out = r.b.call("restore_original", &[json!(true)]);
    assert_eq!(out["ok"], false);
    let failed: Vec<&str> = out["failed"].as_array().unwrap().iter().map(|f| f["table"].as_str().unwrap()).collect();
    assert_eq!(failed, ["switch"]);
    assert!(out["error"].as_str().unwrap().contains("switch"));
    assert!(out["restored"].as_array().unwrap().len() >= 5, "the other tables were restored");
    assert!(out["safety"].is_string(), "the earlier state is saved");
}

#[test]
fn restore_without_an_original_or_a_connection_refuses() {
    let r = rig("backup-none");
    let out = r.b.call("restore_original", &[json!(true)]);
    assert_eq!(out["error"], "no original state has been saved for this keyboard yet");
    assert_eq!(r.b.call("undo_restore_original", &[json!(true)])["error"], "there is no earlier restore to undo");
    r.b.call("disconnect", &[]);
    assert_eq!(r.b.call("restore_original", &[json!(true)])["error"], "not connected");
}

#[test]
fn the_status_answer_never_carries_contents() {
    let r = rig("backup-status");
    let mut m = vec![0u8; 256];
    m[..8].copy_from_slice(&[1, 0, 0, 4, 0, 1, 0, 0]);
    m[8..12].copy_from_slice(&[0x1E, 0x10, 0x03, 0x77]);
    r.board.set_table("macro.1", m);
    assert_eq!(light(&r.b)["ok"], true);
    let status = r.b.call("backup_status", &[]);
    assert_eq!(status["supported"], true);
    assert_eq!(status["original"]["macros"], 1);
    let text = status.to_string();
    assert!(!text.contains("1e100377"), "no macro bytes");
    assert!(!text.contains("keymap.base"));
    assert!(status["original"]["hash"].as_str().unwrap().len() == 12);
}

#[test]
fn boards_without_a_capture_are_not_guarded() {
    // The scripted board of the older tests: Hardware::original_backup() is false, so writes pass untouched.
    let b = bridge_with("backup-off", MockHardware::alive());
    assert_eq!(b.call("connect", &[])["ok"], true);
    assert_eq!(b.call("set_light", &[json!(0), json!(255), json!(0), json!(0)]), json!({"ok": true}));
    assert!(!b.udd.join("backups").exists());
    assert_eq!(b.call("backup_status", &[])["original"], Value::Null);
}

#[test]
fn pending_record_notes_see_a_writing_mode_record() {
    let dir = tmp("backup-notes");
    let path = dir.join("settings.json");
    assert!(super::backup::pending_record_notes(&path).is_empty());
    std::fs::write(&path, r#"{"writing": {"restore": null}}"#).unwrap();
    assert!(super::backup::pending_record_notes(&path).is_empty());
    std::fs::write(&path, r#"{"writing": {"restore": {"board": "x", "keys": {}}}}"#).unwrap();
    assert_eq!(super::backup::pending_record_notes(&path).len(), 1);
}

#[test]
fn pending_record_notes_see_the_typing_assist_fn_record() {
    let dir = tmp("backup-notes-typing");
    let path = dir.join("settings.json");
    std::fs::write(&path, r#"{"typing": {"enabled": true}}"#).unwrap();
    assert!(super::backup::pending_record_notes(&path).is_empty());
    std::fs::write(&path, r#"{"typing": {"enabled": true, "fn": {"board": "x"}}}"#).unwrap();
    assert_eq!(super::backup::pending_record_notes(&path).len(), 1);
}

#[test]
fn the_effect_engine_is_stopped_before_a_restore_and_nothing_streams_after_it() {
    let r = rig("backup-engine");
    assert_eq!(light(&r.b)["ok"], true);
    scramble(&r);
    let out = r.b.call("restore_original", &[json!(true)]);
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(r.b.call("get_light_frame", &[]), json!({}), "no host effect is running");
    assert!(r.b.sess().light_src.is_none());
}

#[test]
fn restoring_twice_does_not_bury_the_copy_undo_needs() {
    let r = rig("backup-twice");
    assert_eq!(light(&r.b)["ok"], true);
    scramble(&r);
    let first = r.b.call("restore_original", &[json!(true)]);
    assert_eq!(first["ok"], true, "{first}");
    assert!(first["safety"].is_string());
    // The board already holds the original: this restore changes nothing and saves no new copy.
    let second = r.b.call("restore_original", &[json!(true)]);
    assert_eq!(second["ok"], true, "{second}");
    assert!(second["safety"].is_null(), "{second}");
    assert!(second["restored"].as_array().unwrap().is_empty());
    assert_eq!(r.b.call("backup_status", &[])["safety"].as_array().unwrap().len(), 1);
    // Undo still brings back the scrambled state.
    assert_eq!(r.b.call("undo_restore_original", &[json!(true)])["ok"], true);
    assert_eq!(r.board.table("keymap.base")[4 * 15 + 1], 0x2A);
}
