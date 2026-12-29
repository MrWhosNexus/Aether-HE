//! Prints what a WIN 60 HE sends during its travel test, and on a Mac when the computer sees each key go down and up.
//! Changes nothing on the board. Quit Aether first: one program at a time can hold the keyboard.
//! `cargo run -p aether-device --features hid --example travel_log -- <seconds>`

use std::collections::HashMap;
use std::io::Write;
use std::time::{Duration, Instant};

use aether_device::{link::{self, hid, Link}, live::hid_to_mac, KeyMap};
use aether_protocol as proto;

#[cfg(target_os = "macos")]
fn is_down(code: u16) -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    }
    // SAFETY: plain values; 1 is kCGEventSourceStateHIDSystemState.
    unsafe { CGEventSourceKeyState(1, code) }
}
#[cfg(not(target_os = "macos"))]
fn is_down(_: u16) -> bool {
    false
}

fn main() {
    let seconds: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(60);
    let map = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/keymap.json");
    let km = KeyMap::from_json(&std::fs::read_to_string(map).unwrap()).unwrap();
    let mut api = hidapi::HidApi::new().unwrap();
    let found = hid::enumerate(&mut api, link::AULA_VID, link::WIN60_PID);
    let info = link::find_vendor_interface(&found, link::VENDOR_USAGE_PAGE, cfg!(target_os = "macos"))
        .unwrap().expect("no WIN 60 HE");
    let mut dev = hid::open(&api, &info).unwrap();
    let all: Vec<i64> = km.indices().iter().map(|&i| i as i64).collect();
    let arm = proto::build_open_trigger_test(&all).unwrap();
    let mut out = std::io::stdout();
    let (start, mut armed, mut down) = (Instant::now(), None::<Instant>, HashMap::new());
    println!("recording for {seconds} s");
    while start.elapsed() < Duration::from_secs(seconds) {
        if armed.is_none_or(|t| t.elapsed() > Duration::from_millis(800)) {
            armed = Some(Instant::now());
            dev.write(&arm).unwrap();
        }
        let t = start.elapsed().as_secs_f64();
        for k in &km.keys {
            let Some(code) = hid_to_mac(k.hid) else { continue };
            let now = is_down(code);
            if down.insert(k.index, now).unwrap_or(false) != now {
                println!("{t:8.3} OS    {:<12} {}", km.code_of(k.index).unwrap_or("?"), if now { "DOWN" } else { "UP" });
            }
        }
        let Some(r) = dev.read(2).unwrap() else { continue };
        let t = start.elapsed().as_secs_f64();
        if proto::is_travel_frame(&r) {
            let i = r[7] as usize * proto::ROW_STRIDE + r[8] as usize;
            let mm = f64::from(u16::from_le_bytes([r[9], r[10]])) / 100.0;
            println!("{t:8.3} depth {:<12} {mm:.2} (length {})", km.code_of(i).unwrap_or("?"), r[5]);
        } else {
            println!("{t:8.3} other {:02x?}", &r[..r.len().min(16)]);
        }
        let _ = out.flush();
    }
    dev.write(&proto::build_close_trigger_test()).unwrap();
    println!("done");
}
