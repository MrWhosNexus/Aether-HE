#![allow(dead_code)]
use aether_effects::KeyPos;

/// 5 rows x 13 columns, device index = row * 22 + col (like the real board).
pub fn keys() -> Vec<KeyPos> {
    let mut v = Vec::new();
    for r in 0..5usize {
        for c in 0..13usize {
            v.push(KeyPos { index: r * 22 + c, code: format!("K{r}_{c}"), x: c as f64 * 38.0 + 10.0, y: r as f64 * 38.0 + 15.0 });
        }
    }
    v
}
