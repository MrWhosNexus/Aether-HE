//! Behaviour the Python golden cannot show: the HTTPS fetch guards (no network is ever
//! touched), the poll thread, the background list refresh. Files only under temp_dir().

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aether_games::detectable::{decode_body, fetch_url, parse_detectable, DetectableStore, Fetcher, MAX_DECOMPRESSED_BYTES};
use aether_games::procs::ProcessSource;
use aether_games::service::{GameService, ServiceOptions};
use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};

fn gz(data: &[u8]) -> Vec<u8> {
    let mut e = GzEncoder::new(Vec::new(), Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

#[test]
fn only_https_is_fetched() {
    // refused before any socket is opened
    let e = fetch_url("http://example.invalid/x", 1024, Duration::from_secs(1)).unwrap_err();
    assert_eq!(e, "only https URLs are fetched");
    let e = fetch_url("ftp://example.invalid/x", 1024, Duration::from_secs(1)).unwrap_err();
    assert_eq!(e, "only https URLs are fetched");
}

#[test]
fn body_decoding_guards() {
    let raw = br#"[{"id":"1","name":"G","executables":[{"os":"win32","name":"g.exe"}]}]"#;
    assert_eq!(decode_body(raw.to_vec(), "").unwrap(), raw);
    assert_eq!(decode_body(raw.to_vec(), " Identity ").unwrap(), raw);
    assert_eq!(decode_body(gz(raw), "GZIP").unwrap(), raw);
    assert!(parse_detectable(&decode_body(gz(raw), "gzip").unwrap()).is_ok());
    assert_eq!(decode_body(raw.to_vec(), "br").unwrap_err(), "unsupported content encoding 'br'");
    // truncated gzip
    let full = gz(&vec![b'x'; 10_000]);
    assert_eq!(decode_body(full[..full.len() / 2].to_vec(), "gzip").unwrap_err(), "detectable list download was truncated");
    // zip bomb: 33 MB of zeros compresses to a few KB but is refused once unpacked
    let bomb = gz(&vec![0u8; MAX_DECOMPRESSED_BYTES + 1024]);
    assert!(bomb.len() < 200_000);
    assert_eq!(decode_body(bomb, "gzip").unwrap_err(), "detectable list is too large once decompressed");
    // exactly at the limit is fine
    assert_eq!(decode_body(gz(&vec![b' '; 4096]), "gzip").unwrap().len(), 4096);
}

#[test]
fn too_many_entries_is_refused() {
    let mut s = String::from("[");
    for i in 0..100_001 {
        if i > 0 {
            s.push(',');
        }
        s.push('1');
    }
    s.push(']');
    assert_eq!(parse_detectable(s.as_bytes()).unwrap_err(), "detectable list has too many entries");
}

struct Procs {
    list: Mutex<Vec<(u32, String)>>,
}

impl ProcessSource for Procs {
    fn list_processes(&self) -> Vec<(u32, String)> {
        self.list.lock().unwrap().clone()
    }
    fn process_path(&self, pid: u32) -> Option<String> {
        Some(format!("C:\\Games\\Hall\\p{pid}\\hall.exe"))
    }
    fn foreground_pid(&self) -> Option<u32> {
        Some(7)
    }
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("aether-games-beh-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn poll_thread_detects_and_refreshes_in_the_background() {
    let dir = tmp("poll");
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    let fetcher: Fetcher = Arc::new(move |_, _| {
        c2.fetch_add(1, Ordering::SeqCst);
        Ok(json!([{"id": "42", "name": "Hall", "executables": [{"os": "win32", "name": "hall.exe"}]}])
            .to_string()
            .into_bytes())
    });
    let store = Arc::new(DetectableStore::new(dir.join("games"), Some(fetcher), None));
    let settings = Arc::new(Mutex::new(json!({"games": {"autoSwitch": false}})));
    let s1 = settings.clone();
    let read: aether_games::service::ReadFn = Arc::new(move || Some(s1.lock().unwrap().clone()));
    let write: aether_games::service::WriteFn = Arc::new(|_| Ok(()));
    let procs = Arc::new(Procs { list: Mutex::new(vec![(7, "hall.exe".into()), (8, "other.exe".into())]) });
    let svc = GameService::new(
        &dir,
        read,
        write,
        ServiceOptions { platform: Some("win32".into()), store: Some(store.clone()), process_source: Some(procs), ..Default::default() },
    )
    .unwrap();
    let seen = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let s2 = seen.clone();
    svc.set_on_detected(Some(Arc::new(move |n| s2.lock().unwrap().push(n.map(str::to_string)))));
    assert!(svc.start());
    assert!(svc.start(), "second start keeps the one thread");
    // the list is stale (never fetched) -> the loop downloads it in the background, then the
    // NEXT poll (3 s later) would match; poll the status for the refresh itself
    let end = Instant::now() + Duration::from_secs(5);
    while store.games().is_empty() {
        assert!(Instant::now() < end, "background refresh never ran");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(dir.join("games").join("detectable.json").is_file());
    let t0 = Instant::now();
    svc.stop();
    assert!(t0.elapsed() < Duration::from_secs(2), "stop must not wait for the poll interval");
    // a manual tick now sees the new list: hall.exe is running and in front
    let _ = svc.tick();
    let st: Value = svc.status();
    assert_eq!(st["detected"][0]["id"], "42");
    assert_eq!(st["foreground"], "42");
    assert_eq!(seen.lock().unwrap().last().cloned().flatten().as_deref(), Some("Hall"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unsupported_platform_never_polls() {
    let dir = tmp("nopoll");
    let read: aether_games::service::ReadFn = Arc::new(|| None);
    let write: aether_games::service::WriteFn = Arc::new(|_| Ok(()));
    let svc = GameService::new(&dir, read, write, ServiceOptions { platform: Some("linux".into()), ..Default::default() }).unwrap();
    assert!(!svc.available());
    assert!(!svc.start());
    assert!(svc.tick().is_none());
    assert_eq!(svc.list_running_games()["programs"], json!([]));
    assert_eq!(svc.status()["available"], false);
    let _ = std::fs::remove_dir_all(&dir);
}
