//! The check `build.rs` runs over the packed files: it must refuse a changed one.

#[path = "../verify.rs"]
mod verify;

const PINS: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  a.bin\r\n";

#[test]
fn accepts_the_pinned_bytes() {
    assert_eq!(verify::check(PINS, "a.bin", b"abc"), Ok(()));
}

#[test]
fn refuses_changed_bytes() {
    assert!(verify::check(PINS, "a.bin", b"abd").is_err());
    assert!(verify::check(PINS, "a.bin", b"").is_err());
}

#[test]
fn refuses_a_file_with_no_pin() {
    assert!(verify::check(PINS, "b.bin", b"abc").is_err());
    assert!(verify::check("", "a.bin", b"abc").is_err());
}
