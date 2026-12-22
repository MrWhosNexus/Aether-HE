//! cmd 33 carries the mode byte that also selects "reset every trigger" and "calibrate": a mode read back from a
//! file must never reach those.
use aether_protocol::build_trigger_raw;

#[test]
fn only_the_three_trigger_modes_can_be_built() {
    for mode in [0, 12, 13] {
        assert!(build_trigger_raw(mode, &[0], 200, 30, 30).is_ok(), "mode {mode}");
    }
    for mode in [-1, 1, 6, 8, 15, 256, 262] {
        assert!(build_trigger_raw(mode, &[0], 200, 30, 30).is_err(), "mode {mode}");
    }
}
