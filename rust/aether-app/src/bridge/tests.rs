//! Bridge behaviour against an in-memory board (no hardware).

use super::testkit::*;
use super::*;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

const CMD_LIGHT: u8 = 7;
const CMD_TRIGGER: u8 = 33;
const CMD_PRCS: u8 = 36;

fn offline(name: &str) -> Bridge {
    let hw = MockHardware::alive();
    hw.fail_open.store(true, Ordering::SeqCst);
    bridge_with(name, hw)
}

#[test]
fn every_listed_method_has_an_answer() {
    let b = offline("methods");
    for m in &all_methods() {
        // set_poll would wait for a restart; reveal_settings opens Explorer.
        if ["set_poll", "reveal_settings"].contains(m) {
            continue;
        }
        let r = b.call(m, &[]);
        assert!(r.is_object(), "{m} must answer an object");
        assert!(r.get("error").map_or(true, |e| !e.as_str().unwrap_or("").contains("unknown bridge")),
                "{m} is listed but not dispatched");
    }
}

#[test]
fn shim_lists_exactly_the_bridge_methods() {
    let s = shim_script();
    for m in all_methods() {
        assert!(s.contains(&format!("\"{m}\"")), "{m}");
    }
    assert!(s.contains("pywebviewready"));
}

#[test]
fn the_raw_console_is_listed_only_for_debugging() {
    assert!(!methods_for(false).contains(&"send_raw"));
    assert!(methods_for(true).contains(&"send_raw"));
    assert_eq!(methods_for(true).len(), methods_for(false).len() + 1);
}

#[test]
fn device_calls_without_a_device_say_not_connected() {
    let b = offline("offline");
    assert_eq!(b.call("status", &[]), json!({"connected": false}));
    assert_eq!(b.call("connect", &[])["ok"], false);
    for (m, a) in [("set_light", vec![json!(0), json!(255), json!(0), json!(0)]),
                   ("verify_actuation", vec![json!([])]),
                   ("set_trigger_codes", vec![json!(["J"]), json!(1.0)]),
                   ("set_socd", vec![json!([{"model": 1, "key1": "A", "key2": "D"}])]),
                   ("list_macros", vec![])] {
        assert_eq!(b.call(m, &a)["error"], "not connected", "{m}");
    }
}

#[test]
fn argument_validation_happens_before_the_device() {
    let b = offline("validate");
    assert_eq!(b.call("set_trigger_codes", &[json!(["Nope"]), json!(1.0)])["error"], "no keys");
    assert_eq!(b.call("set_trigger_codes", &[json!(["J"]), json!(1.0), json!(0), json!(0), json!(7)])["error"],
               "invalid trigger mode 7");
    assert_eq!(b.call("set_poll", &[json!(3)])["error"],
               "invalid poll-rate code 3 (expected one of [1, 2, 4, 8])");
    assert_eq!(b.call("set_switch_codes", &[json!([]), json!("zz9")])["error"],
               "unknown switch 'zz9' for Aula Win60 HE");
    assert_eq!(b.call("set_switch_codes", &[json!([]), json!(4)])["error"],
               "switch code 4 is not declared by Aula Win60 HE");
    assert_eq!(b.call("set_deadband_codes", &[json!([])])["error"], "no keys");
    assert_eq!(b.call("send_raw", &[json!("01 zz")])["error"], "invalid hex byte 'zz' (expected 00..ff)");
    assert_eq!(b.call("send_raw", &[json!("")])["error"], "empty report");
}

#[test]
fn settings_round_trip_through_the_bridge() {
    let b = offline("settings");
    assert_eq!(b.call("load_settings", &[]), json!({"ok": true, "settings": null}));
    assert_eq!(b.call("save_settings", &[json!({"profiles": [], "globals": {"autoConnect": true}})])["ok"], true);
    assert_eq!(b.call("set_auto_update", &[json!(true)])["autoUpdate"], true);
    let s = b.call("load_settings", &[]);
    assert_eq!(s["settings"]["globals"]["autoConnect"], true);
    assert_eq!(s["settings"]["autoUpdate"], true);
    assert_eq!(b.call("get_auto_update", &[])["autoUpdate"], true);
}

#[test]
fn connect_then_lighting_reaches_the_board_and_disconnect_closes() {
    let hw = MockHardware::alive();
    let w = hw.writes.clone();
    let b = bridge_with("connect", hw);
    let r = b.call("connect", &[]);
    assert_eq!(r, json!({"ok": true, "iface": 2}));
    assert_eq!(b.call("status", &[]), json!({"connected": true}));
    assert_eq!(b.call("set_light", &[json!(2), json!(255), json!(0), json!(0)]), json!({"ok": true}));
    let l = sent(&w, CMD_LIGHT);
    assert_eq!(l.last().unwrap()[6], 2, "mode byte");
    assert_eq!(b.call("disconnect", &[]), json!({"ok": true}));
    assert_eq!(b.call("status", &[]), json!({"connected": false}));
}

#[test]
fn a_board_that_stops_answering_is_reported_offline_once_idle() {
    let b = bridge_with("silent", MockHardware::silent());
    assert_eq!(b.call("connect", &[])["ok"], true);
    // Never heard from: the first status probes, gets nothing, drops the handle.
    assert_eq!(b.call("status", &[]), json!({"connected": false}));
    assert_eq!(b.call("set_light", &[json!(0), json!(1), json!(2), json!(3)])["error"], "not connected");
}

#[test]
fn socd_sends_model_number_minus_one_and_remembers_the_pairs() {
    let hw = MockHardware::alive();
    let w = hw.writes.clone();
    let b = bridge_with("socd", hw);
    b.call("connect", &[]);
    let r = b.call("set_socd", &[json!([{"model": 2, "key1": "A", "key2": "D"}])]);
    assert_eq!(r, json!({"ok": true}));
    assert!(!sent(&w, CMD_PRCS).is_empty(), "a PRCS frame was written");
    assert_eq!(b.sess().socd_last.as_ref().unwrap()[0], (2, "A".to_string(), "D".to_string()));
    let bad = b.call("set_socd", &[json!([{"model": 5, "key1": "A", "key2": "D"}])]);
    assert_eq!(bad["ok"], false);
    let unknown = b.call("set_socd", &[json!([{"model": 1, "key1": "A", "key2": "Nope"}])]);
    assert!(unknown["error"].as_str().unwrap().starts_with("unknown SOCD key"));
}

#[test]
fn a_game_profile_waits_for_the_board_then_skips_what_it_already_holds() {
    let hw = MockHardware::alive();
    let w = hw.writes.clone();
    let b = bridge_with("pending", hw);
    let spec = json!({"actuation": 1.2, "rtEnabled": false,
                      "socd": [{"model": 1, "key1": "A", "key2": "D"}]});
    assert_eq!(b.call("apply_profile_to_board", &[spec.clone()]), json!({"ok": true, "deferred": true}));
    assert_eq!(b.call("connect", &[])["ok"], true);
    assert!(!sent(&w, CMD_TRIGGER).is_empty(), "actuation written on connect");
    assert!(!sent(&w, CMD_PRCS).is_empty(), "SOCD written on connect");
    let before = w.lock().unwrap().len();
    let r = b.call("apply_profile_to_board", &[spec]);
    assert_eq!(r["actuation"], "unchanged");
    assert_eq!(r["socd"], "unchanged");
    assert_eq!(w.lock().unwrap().len(), before, "nothing re-sent");
    assert_eq!(b.call("apply_profile_to_board", &[json!({"actuation": 99})])["error"], "invalid actuation");
}

#[test]
fn select_board_rebinds_the_keymap_and_resets_caches() {
    let b = bridge_with("select", MockHardware::alive());
    b.call("connect", &[]);
    b.call("set_socd", &[json!([{"model": 1, "key1": "A", "key2": "D"}])]);
    let r = b.call("select_board", &[json!("aula-win68-he")]);
    assert_eq!(r["ok"], true);
    assert_eq!(r["active"]["slug"], "aula-win68-he");
    assert!(r["active"].get("uiLayout").is_none());
    assert_eq!(b.call("get_board", &[])["active"]["uiLayout"], "68");
    assert!(b.sess().socd_last.is_none());
    assert_eq!(b.call("status", &[]), json!({"connected": false}));
    assert_eq!(b.call("select_board", &[json!("nope")])["error"], "unknown board: nope");
}

#[test]
fn a_board_without_a_protocol_answers_unsupported() {
    let b = bridge_with("inert", MockHardware::alive());
    // aula-mini68he: registered, no protocol.
    assert_eq!(b.call("select_board", &[json!("aula-mini68he")])["ok"], true);
    assert_eq!(b.call("connect", &[])["ok"], true);
    let r = b.call("set_light", &[json!(0), json!(1), json!(2), json!(3)]);
    assert_eq!((r["ok"].clone(), r["unsupported"].clone()), (json!(false), json!(true)));
    assert_eq!(r["feature"], "lighting");
}

#[test]
fn host_effects_stream_frames_and_the_mirror_follows() {
    let hw = MockHardware::alive();
    let w = hw.writes.clone();
    let b = bridge_with("fx", hw);
    b.call("connect", &[]);
    let r = b.call("start_multicolor", &[json!("wave"), json!([[255, 0, 0], [0, 0, 255]])]);
    assert_eq!(r["ok"], true);
    std::thread::sleep(std::time::Duration::from_millis(250));
    let frame = b.call("get_light_frame", &[]);
    assert!(frame.as_object().is_some_and(|m| m.contains_key("Escape") || m.len() > 10), "{frame}");
    assert!(!sent(&w, 9).is_empty(), "per-key frames (cmd 9) were streamed");
    assert_eq!(b.call("stop_multicolor", &[]), json!({"ok": true}));
    assert_eq!(b.call("get_light_frame", &[]), json!({}));
}

#[test]
fn a_press_reactive_effect_claims_the_live_reader_and_releases_it() {
    let b = bridge_with("reactive", MockHardware::alive());
    b.call("connect", &[]);
    assert_eq!(b.call("start_multicolor", &[json!("ripple"), json!([[255, 255, 255]])])["ok"], true);
    assert!(b.sess().users.contains("reactive"));
    assert!(b.depth.read().unwrap().is_some());
    assert_eq!(b.call("start_multicolor", &[json!("wave"), json!([[255, 255, 255]])])["ok"], true);
    assert!(!b.sess().users.contains("reactive"));
    b.call("stop_multicolor", &[]);
}

#[test]
fn analog_tab_and_calibration_share_the_stream_by_the_rules() {
    let b = bridge_with("analog", MockHardware::alive());
    // On by default only on Windows; set before connecting, so connect has to start the reader.
    b.call("set_stats_enabled", &[json!(true)]);
    b.call("connect", &[]);
    // Key statistics already own the stream: a shared reader covers the whole board.
    let all = keymap().indices().len();
    assert_eq!(b.call("open_analog_codes", &[json!(["W", "A"])])["keys"], all);
    b.call("set_stats_enabled", &[json!(false)]);
    assert_eq!(b.call("open_analog_codes", &[json!(["W", "A"])])["keys"], 2);
    assert_eq!(b.call("read_live", &[]), json!({}));
    // Calibration parks the reader (owners kept) and restores it after.
    assert_eq!(b.call("calibrate", &[json!(true)]), json!({"ok": true}));
    assert!(b.sess().reader.is_none() && b.sess().users.contains("analog"));
    assert_eq!(b.call("open_analog_codes", &[json!([])])["deferred"], "calibrating");
    let rc = b.call("read_calibrated", &[]);
    assert_eq!((rc["ok"].clone(), rc["done"].clone()), (json!(true), json!(false)));
    assert_eq!(b.call("verify_actuation", &[json!([])])["error"], "Calibration in progress - finish it first");
    // Mode 0 reads the stored RT pair back first: refused, like Python's _reader_paused.
    let busy = "Calibration in progress - finish it first";
    assert_eq!(b.call("set_trigger_codes", &[json!(["J"]), json!(1.5), json!(0.0), json!(0.0), json!(0)])["error"], busy);
    assert_eq!(b.call("set_trigger_all", &[json!(1.5), json!(0.0), json!(0.0), json!(64), json!(0)])["error"], busy);
    assert_eq!(b.call("apply_profile_to_board", &[json!({"actuation": 1.5})])["error"], busy);
    // Rapid trigger is a pure write: allowed.
    assert_eq!(b.call("set_trigger_codes", &[json!(["J"]), json!(1.5), json!(0.2), json!(0.2), json!(12)])["ok"], true);
    // save_macro is a pure write (allowed); read_macro needs the stream (refused).
    assert_eq!(b.call("save_macro", &[json!(1), json!("m"), json!([{"delay": 0, "hid": 4, "down": true}])])["ok"], true);
    assert_eq!(b.call("read_macro", &[json!(1)])["error"], busy);
    assert_eq!(b.call("calibrate", &[json!(false)]), json!({"ok": true}));
    assert!(b.sess().reader.is_some());
    assert_eq!(b.call("close_analog", &[]), json!({"ok": true}));
    assert!(b.sess().reader.is_none());
}

#[test]
fn a_silent_read_back_is_no_reply_not_an_empty_success() {
    let b = bridge_with("readback", MockHardware::alive());
    b.call("connect", &[]);
    let r = b.call("verify_actuation", &[json!([])]);
    assert_eq!(r["no_reply"], true, "{r}");
}

#[test]
fn trigger_writes_clamp_and_record_actuation() {
    let hw = MockHardware::alive();
    let w = hw.writes.clone();
    let b = bridge_with("trigger", hw);
    b.call("connect", &[]);
    let r = b.call("set_trigger_codes", &[json!(["J"]), json!(9.0), json!(0.01), json!(5.0), json!(12)]);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["keys"], 1);
    let idx = keymap().index_of_code["J"];
    assert_eq!(b.sess().act_mm.lock().unwrap().get(&idx), Some(&3.4), "clamped to travelRange");
    assert_eq!(b.sess().trig_mode.get(&idx), Some(&(12, Some(0.05), Some(2.0))), "clamped to rtRange");
    assert!(!sent(&w, CMD_TRIGGER).is_empty());
}

#[test]
fn macro_validation_matches_python() {
    let b = bridge_with("macros", MockHardware::alive());
    b.call("connect", &[]);
    assert_eq!(b.call("save_macro", &[json!(10), json!("x"), json!([])])["error"], "macro slot must be 0..9");
    assert_eq!(b.call("save_macro", &[json!(0), json!("x"), json!([])])["error"],
               "a macro needs at least one event");
    assert_eq!(b.call("save_macro", &[json!(0), json!("x"), json!([{"delay": 0, "hid": 300, "down": true}])])["error"],
               "macro HID usage must be 0..255, got 300");
    assert_eq!(b.call("save_macro", &[json!(0), json!("x"), json!([{"delay": 1, "hid": 4, "down": true}]),
                                      json!(9)])["error"],
               "play mode must be one of [0, 1, 2, 3]");
    assert_eq!(b.call("bind_macro", &[json!("Nope"), json!(0)])["error"], "could not resolve every key: ['Nope']");
}

#[test]
fn saving_a_macro_writes_the_slot_and_keeps_the_name_in_settings() {
    let hw = MockHardware::alive();
    let w = hw.writes.clone();
    let b = bridge_with("macro-save", hw);
    b.call("connect", &[]);
    let r = b.call("save_macro", &[json!(3), json!("  Combo  "),
                                   json!([{"delay": 0, "hid": 4, "down": true}, {"delay": 20, "hid": 4, "down": false}])]);
    assert_eq!(r, json!({"ok": true, "slot": 3, "events": 2}));
    assert!(!sent(&w, 25).is_empty(), "cmd 25 pages written");
    assert_eq!(b.call("load_settings", &[])["settings"]["macroNames"]["3"], "Combo");
}

#[test]
fn stats_methods_answer_with_the_telemetry_shapes() {
    let b = offline("stats");
    let s = b.call("get_stats", &[json!(1)]);
    assert_eq!(s["ok"], true);
    assert_eq!(s["board"], "aula-win60-he");
    assert_eq!(s["supported"], true);
    assert_eq!(b.call("set_stats_enabled", &[json!(false)]), json!({"ok": true, "enabled": false}));
    assert_eq!(b.call("load_settings", &[])["settings"]["collectKeyStats"], false);
    assert_eq!(b.call("get_analytics", &[json!(14)])["ok"], true);
    assert_eq!(b.call("get_tune_suggestions", &[])["ok"], true);
}

#[test]
fn capture_borrows_the_known_board_and_gives_the_reader_back() {
    let b = bridge_with("capture", MockHardware::alive());
    b.call("connect", &[]);
    b.call("open_analog_codes", &[json!([])]);
    assert!(b.sess().reader.is_some());
    assert_eq!(b.call("open_capture", &[json!("p"), json!("0x2e3c"), json!("0xc365")]), json!({"ok": true}));
    assert!(b.sess().reader.is_none(), "the live reader pauses during the capture");
    assert_eq!(b.call("status", &[]), json!({"connected": true}));
    assert_eq!(b.call("read_capture", &[])["ok"], true);
    assert_eq!(b.call("stop_capture", &[]), json!({"ok": true}));
    assert!(b.sess().reader.is_some(), "restored for the analog owner");
    // An unknown board is captured read-only on its own handle.
    assert_eq!(b.call("open_capture", &[json!("other"), json!("0x1234"), json!("0x5678")]), json!({"ok": true}));
    assert!(b.sess().reader.is_some(), "the app's reader is untouched");
    assert_eq!(b.call("read_capture", &[]), json!({"ok": true, "reports": [], "count": 0}));
    b.call("stop_capture", &[]);
}

#[test]
fn submissions_are_validated_and_written_under_the_data_folder() {
    let b = offline("submission");
    let bad = b.call("save_submission", &[json!({"schema": "x"})]);
    assert_eq!(bad["ok"], false);
    assert!(bad["errors"].as_array().unwrap().len() >= 3);
    let good = json!({"schema": "aether-board-submission/1", "device": {"vid": "0x1", "pid": "0x2"},
                      "meta": {"brand": " Aula ", "model": "Win 60", "size": "60"},
                      "input_capture": {"reports": []}});
    let r = b.call("save_submission", &[good]);
    assert_eq!(r["ok"], true, "{r}");
    let path = std::path::PathBuf::from(r["path"].as_str().unwrap());
    assert!(path.starts_with(b.udd.join("submissions")));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["meta"]["brand"], "Aula");
    assert_eq!(b.call("open_submission_url", &[json!("https://example.com")])["error"],
               "refused: not the Aether issue form");
}

/// A board whose replies arrive through a running reader (rx bookkeeping only).
struct PingBoard {
    last_rx: Mutex<Instant>,
    answers: bool,
    probed: AtomicBool,
}

impl aether_device::Driver for PingBoard {
    fn name(&self) -> &str {
        "ping"
    }
    fn supports(&self, _: &str) -> bool {
        true
    }
    fn rx_age(&self) -> Option<Duration> {
        Some(self.last_rx.lock().unwrap().elapsed())
    }
    fn probe_link(&self, _: Duration) -> Option<bool> {
        self.probed.store(true, Ordering::SeqCst);
        Some(true)
    }
    fn ping_link(&self) -> Option<bool> {
        if self.answers {
            // The reader thread receives the heartbeat reply a moment later.
            *self.last_rx.lock().unwrap() = Instant::now();
        }
        Some(true)
    }
}

#[test]
fn with_the_reader_running_status_only_pings_and_watches_for_the_reply() {
    let stale = Instant::now() - Duration::from_secs(10);
    let live = PingBoard { last_rx: Mutex::new(stale), answers: true, probed: AtomicBool::new(false) };
    assert_eq!(Bridge::probe(true, &live), Some(true));
    assert!(!live.probed.load(Ordering::SeqCst), "the reader keeps the handle");
    let dead = PingBoard { last_rx: Mutex::new(stale), answers: false, probed: AtomicBool::new(false) };
    assert_eq!(Bridge::probe(true, &dead), Some(false));
    // No reader: the driver's own request/reply probe.
    assert_eq!(Bridge::probe(false, &dead), Some(true));
    assert!(dead.probed.load(Ordering::SeqCst));
}

#[test]
fn an_engine_frame_that_hits_a_dead_handle_is_reported_lost_once() {
    let hw = MockHardware::alive();
    let gone = hw.gone.clone();
    let b = bridge_with("io-dead", hw);
    b.call("connect", &[]);
    let r = b.call("start_multicolor", &[json!("wave"), json!(["#ff0000", "#0000ff"])]);
    assert_eq!(r["ok"], true, "{r}");
    gone.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !b.io_dead.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(b.io_dead.load(Ordering::SeqCst), "the engine flagged the failed frame");
    assert_eq!(b.call("status", &[]), json!({"connected": false}));
    assert_eq!(b.call("set_light", &[json!(0), json!(1), json!(2), json!(3)])["error"], "not connected");
}

#[test]
fn a_second_connect_reuses_the_handle_and_still_resumes_the_session() {
    let hw = MockHardware::alive();
    let opens = hw.opens.clone();
    let b = bridge_with("reconnect", hw);
    assert_eq!(b.call("connect", &[]), json!({"ok": true, "iface": 2}));
    b.call("set_stats_enabled", &[json!(false)]);
    b.call("open_analog_codes", &[json!(["W"])]);
    // A reader dropped underneath (e.g. parked) comes back on the next connect.
    b.park_readers(&mut b.sess(), true);
    assert!(b.sess().reader.is_none());
    assert_eq!(b.call("connect", &[]), json!({"ok": true, "iface": 2}));
    assert_eq!(opens.load(Ordering::SeqCst), 1, "the open handle is reused");
    assert!(b.sess().reader.is_some(), "resume brought the reader back");
}

#[test]
fn an_offline_global_dead_zone_board_says_not_connected_not_no_keys() {
    let b = offline("deadband-global");
    assert_eq!(b.call("select_board", &[json!("aula-mini60he-pro")])["ok"], true);
    assert_eq!(b.call("set_deadband_codes", &[json!([]), json!(0.1), json!(0.1)])["error"], "not connected");
    assert_eq!(b.call("select_board", &[json!("aula-win60-he")])["ok"], true);
    assert_eq!(b.call("set_deadband_codes", &[json!([]), json!(0.1), json!(0.1)])["error"], "no keys");
}

#[test]
fn a_status_overlay_carries_firmware_lighting_and_gives_it_back() {
    let hw = MockHardware::alive();
    let w = hw.writes.clone();
    let b = bridge_with("overlays", hw);
    // Offline: the board can draw overlays (its protocol streams per-key frames).
    let g = b.call("get_overlays", &[]);
    assert_eq!((g["ok"].clone(), g["supported"].clone()), (json!(true), json!(true)), "{g}");
    let gpu = g["overlays"].as_array().unwrap().iter().find(|o| o["id"] == "gpu").unwrap().clone();
    assert_eq!(gpu["available"], false);
    assert_eq!(gpu["reason"], "nvidia-smi not found (NVIDIA GPU only)");
    b.call("connect", &[]);
    assert_eq!(b.call("set_light", &[json!(0), json!(255), json!(0), json!(0)]), json!({"ok": true}));
    assert_eq!(b.call("set_overlay", &[json!("nope"), json!(true)])["error"], "unknown overlay 'nope'");
    assert_eq!(b.call("set_overlay", &[json!("gpu"), json!(true)])["error"], "nvidia-smi not found (NVIDIA GPU only)");
    assert_eq!(b.call("flash", &[json!([255, 255, 255])])["error"],
               "flash needs a host effect or a status overlay running");
    // RAM bar on over a static colour: the host engine carries the lighting.
    assert_eq!(b.call("set_overlay", &[json!("ram"), json!(true)]), json!({"ok": true, "id": "ram", "on": true}));
    assert!(b.sess().carrier_on);
    assert!(b.fx_lock().as_ref().unwrap().is_running());
    assert_eq!(b.call("flash", &[json!([255, 255, 255]), json!(300)]), json!({"ok": true}));
    assert_eq!(b.call("load_settings", &[])["settings"]["overlays"]["profiles"]["p1"]["ram"], true);
    // A firmware lighting change while carried goes to the carrier, not the board.
    let lights = sent(&w, CMD_LIGHT).len();
    b.call("set_light", &[json!(0), json!(0), json!(0), json!(255)]);
    assert!(b.sess().carrier_on);
    // Last overlay off: the carrier stops and the firmware lighting is re-sent once.
    assert_eq!(b.call("set_overlay", &[json!("ram"), json!(false)])["on"], false);
    assert!(!b.sess().carrier_on);
    let after = sent(&w, CMD_LIGHT);
    let last = after.last().unwrap();
    // report id first: [6] mode, [9..12] foreground.
    assert_eq!((last[6], last[9], last[10], last[11]), (0, 0, 0, 255), "the last firmware lighting is back");
    assert!(after.len() > lights);
}

#[test]
fn overlays_follow_the_active_profile_from_games_sync() {
    let b = bridge_with("overlay-profiles", MockHardware::alive());
    b.call("connect", &[]);
    b.call("set_overlay", &[json!("cpu"), json!(true)]);
    assert!(b.ov.lock().unwrap().as_ref().unwrap().sampler.running(), "a sensor overlay samples");
    b.call("games_sync", &[json!({"activeProfile": "p2", "profiles": [], "handledSeq": 0})]);
    let on = |b: &Bridge, id: &str| b.call("get_overlays", &[])["overlays"].as_array().unwrap()
        .iter().find(|o| o["id"] == id).unwrap()["on"].clone();
    assert_eq!(on(&b, "cpu"), false, "p2 has its own toggles");
    assert!(!b.ov.lock().unwrap().as_ref().unwrap().sampler.running());
    assert!(!b.sess().carrier_on, "nothing on: no carrier");
    b.call("games_sync", &[json!({"activeProfile": "p1"})]);
    assert_eq!(on(&b, "cpu"), true);
    assert!(b.sess().carrier_on);
}

#[test]
fn music_status_reports_the_capture_without_opening_a_device() {
    let b = bridge_with("music", MockHardware::alive());
    let m = b.call("music_status", &[]);
    assert_eq!(m, json!({"ok": true, "available": false, "reason": "no audio in tests",
                         "state": "unavailable", "device": null}));
    b.call("connect", &[]);
    let r = b.call("start_multicolor", &[json!("music"), json!(["#ff0000", "#0000ff"])]);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(b.call("music_status", &[])["state"], "unavailable");
}

#[test]
fn autostart_in_tests_writes_only_the_fake_run_key() {
    let hw = MockHardware::alive();
    let run_key = hw.run_key.clone();
    run_key.0.lock().unwrap().insert("AetherHE".into(), "\"keep.exe\" --autostart".into());
    let b = bridge_with("autostart-fake", hw);
    assert_eq!(b.call("get_autostart", &[])["enabled"], true, "reads the fake key");
    assert_eq!(b.call("set_autostart", &[]), json!({"ok": true, "enabled": false}));
    assert!(run_key.0.lock().unwrap().is_empty(), "the delete landed in the fake key");
    assert_eq!(b.call("set_autostart", &[json!(true)]), json!({"ok": true, "enabled": true}));
    assert_eq!(run_key.0.lock().unwrap().get("AetherHE").map(String::as_str),
               Some("\"aether-test.exe\" --autostart"));
}

// ---- updater (fake GitHub + fake runner, see testkit::MockUpdates) ----

fn sha_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

const SETUP_URL: &str = "https://github.com/MrWhosNexus/Aether-HE/releases/download/v9.0.0/AetherHE-Setup.exe";

fn update_bridge(name: &str, hw: MockHardware) -> (Bridge, Arc<MockUpdates>, Arc<AtomicUsize>) {
    let upd = hw.upd.clone();
    let b = bridge_with(name, hw);
    let exits = Arc::new(AtomicUsize::new(0));
    let e = exits.clone();
    b.set_exit_handler(Arc::new(move || { e.fetch_add(1, Ordering::SeqCst); }));
    (b, upd, exits)
}

#[test]
fn check_update_reports_a_newer_release_in_app_web_shape() {
    let (b, upd, _) = update_bridge("upd-check", MockHardware::alive());
    let exe = b"setup-bytes".to_vec();
    upd.route(LATEST_URL, 200, release_json("v9.0.0", SETUP_URL, &exe, Some(&sha_hex(&exe))));
    let r = b.call("check_update", &[]);
    assert_eq!(r["ok"], true);
    assert_eq!(r["update"], true);
    assert_eq!(r["newer"], true);
    assert_eq!(r["latest"], "9.0.0");
    assert_eq!(r["current"], env!("CARGO_PKG_VERSION"));
    assert_eq!(r["kind"], "windows");
    assert_eq!(r["asset_url"], SETUP_URL);
    assert_eq!(r["asset_name"], "AetherHE-Setup.exe");
    assert_eq!(r["asset_size"], exe.len());
    assert_eq!(r["asset_sha256"], sha_hex(&exe));
    assert_eq!(r["notes"], "notes");
    assert_eq!(upd.gets.lock().unwrap().as_slice(), [LATEST_URL]);
    // Before any download the progress is idle, with the app_web.py keys.
    assert_eq!(b.call("update_progress", &[]), json!({"ok": true, "phase": "idle", "done": 0, "total": 0, "pct": 0}));
    assert!(upd.spawned().is_empty() && upd.ran().is_empty());
}

#[test]
fn a_digest_mismatch_never_reaches_the_runner() {
    let (b, upd, exits) = update_bridge("upd-digest", MockHardware::alive());
    let exe = b"setup-bytes".to_vec();
    upd.route(LATEST_URL, 200, release_json("v9.0.0", SETUP_URL, &exe, Some(&sha_hex(b"something else"))));
    upd.route(SETUP_URL, 200, exe.clone());
    let r = b.call("apply_update", &[json!(SETUP_URL), json!("AetherHE-Setup.exe"), json!(null), json!(null), json!(true)]);
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().starts_with("integrity check failed"), "{r}");
    assert!(upd.spawned().is_empty() && upd.ran().is_empty(), "nothing may run");
    assert_eq!(exits.load(Ordering::SeqCst), 0);
    assert!(!upd.temp.join("dl").join("AetherHE-Setup.exe").exists());
    assert_eq!(b.call("update_progress", &[])["phase"], "idle");
}

#[test]
fn windows_apply_runs_the_installer_with_silent_flags_then_asks_the_app_to_exit() {
    let (b, upd, exits) = update_bridge("upd-apply", MockHardware::alive());
    let exe = b"setup-bytes".to_vec();
    upd.route(LATEST_URL, 200, release_json("v9.0.0", SETUP_URL, &exe, Some(&sha_hex(&exe))));
    upd.route(SETUP_URL, 200, exe.clone());
    let r = b.call("apply_update", &[json!(SETUP_URL)]);
    assert_eq!(r, json!({"ok": true, "action": "installer_launched", "quit": true}));
    // A randomly named folder, so the path is whatever was launched.
    let dest = std::path::PathBuf::from(&upd.spawned()[0][0]);
    assert!(dest.ends_with("AetherHE-Setup.exe"), "{}", dest.display());
    assert_eq!(std::fs::read(&dest).unwrap(), exe);
    assert_eq!(upd.spawned(), vec![vec![dest.display().to_string(), "/SILENT".to_string(), "/NOCANCEL".to_string()]]);
    assert!(upd.ran().is_empty());
    assert_eq!(exits.load(Ordering::SeqCst), 1);
    assert_eq!(b.call("update_progress", &[])["phase"], "installing");
    // A second click while the installer is "running" is refused, nothing new is spawned.
    let again = b.call("apply_update", &[json!(SETUP_URL)]);
    assert_eq!(again, json!({"ok": false, "error": "update already in progress"}));
    assert_eq!(upd.spawned().len(), 1);
}

#[test]
fn a_failed_check_runs_nothing_and_auto_update_is_null_until_answered() {
    let (b, upd, exits) = update_bridge("upd-fail", MockHardware::alive());
    let r = b.call("apply_update", &[json!(SETUP_URL)]);
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().starts_with("could not verify the update ("), "{r}");
    assert!(upd.spawned().is_empty() && upd.ran().is_empty());
    assert_eq!(exits.load(Ordering::SeqCst), 0);
    assert_eq!(b.call("get_auto_update", &[]), json!({"ok": true, "autoUpdate": null}));
    assert_eq!(b.call("set_auto_update", &[json!(false)]), json!({"ok": true, "autoUpdate": false}));
    assert_eq!(b.call("get_auto_update", &[]), json!({"ok": true, "autoUpdate": false}));
}

#[test]
fn app_version_matches_app_web_and_the_ui_ready_signal_is_wired() {
    let (b, upd, _) = update_bridge("upd-version", MockHardware::alive());
    assert_eq!(b.call("app_version", &[]),
               json!({"ok": true, "version": env!("CARGO_PKG_VERSION"), "kind": "windows"}));
    // The page-side probe calls report_ui_ready once #root has children.
    let shim = shim_script();
    assert!(shim.contains("report_ui_ready()") && shim.contains("root.children.length > 0"));
    // Not an installed macOS build: nothing is written, nothing runs.
    assert_eq!(b.call("report_ui_ready", &[]), json!({"ok": true, "healthy": false}));
    assert!(upd.spawned().is_empty() && upd.ran().is_empty());
    assert!(!upd.temp.join("home").exists());
}

// ---- review 1 findings #4 / #8 / #10 / #11 ----

#[test]
fn an_overlay_on_does_not_hide_a_disconnected_set_light() {
    let b = offline("ov-offline-light");
    assert_eq!(b.call("set_overlay", &[json!("ram"), json!(true)])["ok"], true);
    assert_eq!(b.call("set_light", &[json!(0), json!(1), json!(2), json!(3)]),
               json!({"ok": false, "error": "not connected"}));
    assert_eq!(b.call("set_custom_colors", &[json!({"A": [1, 2, 3]})]),
               json!({"ok": false, "error": "not connected"}));
}

#[test]
fn a_dead_link_under_an_overlay_fails_set_light_and_drops_the_handle() {
    let hw = MockHardware::alive();
    let gone = hw.gone.clone();
    let b = bridge_with("ov-dead-link", hw);
    b.call("connect", &[]);
    assert_eq!(b.call("set_overlay", &[json!("ram"), json!(true)])["ok"], true);
    assert!(b.sess().carrier_on);
    gone.store(true, Ordering::SeqCst);
    let r = b.call("set_light", &[json!(0), json!(1), json!(2), json!(3)]);
    assert_eq!(r["ok"], false, "{r}");
    assert!(!b.connected.load(Ordering::SeqCst), "the dead handle was dropped");
    let r = b.call("set_custom_colors", &[json!({"A": [1, 2, 3]})]);
    assert_eq!(r, json!({"ok": false, "error": "not connected"}));
}

#[test]
fn offline_overlay_support_follows_the_protocol() {
    let b = offline("ov-supported");
    let supported = |slug: &str| {
        assert_eq!(b.call("select_board", &[json!(slug)])["ok"], true);
        b.call("get_overlays", &[])["supported"].clone()
    };
    assert_eq!(supported("aula-win60-he"), true);
    assert_eq!(supported("aula-win68he-max"), true);
    assert_eq!(supported("aula-mini60he-pro"), true);
    assert_eq!(supported("aula-mini60he-pro-24g"), false, "hostEngine is false on the dongle");
    assert_eq!(supported("aula-mini60he-max"), false, "lighting only: no host stream");
    assert_eq!(supported("aula-win60he-pro"), false, "sayo is inert");
    assert_eq!(supported("aula-mini68he"), false, "no protocol");
    assert_eq!(b.call("set_overlay", &[json!("ram"), json!(true)])["error"],
               "status on keys needs a board with host effects");
}

#[test]
fn get_overlays_reflects_the_gpu_probe_going_dark() {
    let b = bridge_with("ov-gpu-live", MockHardware::alive());
    let gpu = |b: &Bridge| {
        b.call("get_overlays", &[])["overlays"].as_array().unwrap()
            .iter().find(|o| o["id"] == "gpu").unwrap().clone()
    };
    let live = b.ov.lock().unwrap().as_ref().unwrap().gpu_live.clone();
    *live.lock().unwrap() = aether_effects::overlays::GpuInfo { available: true, reason: None };
    let g = gpu(&b);
    assert_eq!((g["available"].clone(), g["reason"].clone()), (json!(true), json!(null)));
    *live.lock().unwrap() = aether_effects::overlays::GpuInfo {
        available: false, reason: Some("nvidia-smi is not answering".into()) };
    let g = gpu(&b);
    assert_eq!((g["available"].clone(), g["reason"].clone()), (json!(false), json!("nvidia-smi is not answering")));
    assert_eq!(b.call("set_overlay", &[json!("gpu"), json!(true)])["error"], "nvidia-smi is not answering");
}

#[test]
fn light_frames_are_not_blocked_while_the_carrier_starts_and_stops() {
    let b = bridge_with("ov-fx-lock", MockHardware::alive());
    b.call("connect", &[]);
    for on in [true, false, true, false] {
        assert_eq!(b.call("set_overlay", &[json!("ram"), json!(on)])["ok"], true);
        assert_eq!(b.fx_lock().is_some(), true, "the engine is back in its slot after every op");
    }
    assert!(b.call("get_light_frame", &[]).is_object());
}

#[test]
fn a_failed_remap_or_reset_leaves_the_cached_keymap_as_it_was() {
    // Connected but the keymap read gets no reply, and not connected at all.
    for (b, connect) in [(bridge_with("remap-fail", MockHardware::alive()), true),
                         (offline("remap-offline"), false)] {
        if connect {
            assert_eq!(b.call("connect", &[])["ok"], true);
        }
        let z = b.sess().km.as_ref().unwrap().indices_for_codes(&["Z".to_string()])[0] as i64;
        let before = std::collections::BTreeMap::from([(z, 5i64)]);
        b.sess().remaps = before.clone();
        for (m, a) in [("set_remap", vec![json!(["X"]), json!(41)]),
                       ("set_remap", vec![json!(["Z"]), json!(41)]),
                       ("reset_remap", vec![json!(["Z"])]),
                       ("reset_remap", vec![json!([])])] {
            assert_eq!(b.call(m, &a)["ok"], false, "{m}");
            assert_eq!(b.sess().remaps, before, "{m} {a:?} (connected: {connect})");
        }
    }
}
