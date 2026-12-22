//! Colour helpers: port of `_scale/_gamma/_lerp/_palette_at/_gradient/pressure_level`.
//! Every helper reproduces Python's int()/round()/% semantics exactly.

use std::sync::OnceLock;

/// One colour, 0..=255 per channel.
pub type Rgb = [u8; 3];

pub const GAMMA: f64 = 1.6;

/// Python's float `%` (result takes the sign of the divisor).
#[inline]
pub fn pymod(a: f64, b: f64) -> f64 {
    let r = a % b;
    if r != 0.0 && ((r < 0.0) != (b < 0.0)) {
        r + b
    } else {
        r
    }
}

/// `_scale`: darken by `f` (truncating), clamped like the original.
pub fn scale(rgb: Rgb, f: f64) -> Rgb {
    if f >= 1.0 {
        return rgb;
    }
    if f <= 0.0 {
        return [0, 0, 0];
    }
    [
        (rgb[0] as f64 * f) as u8,
        (rgb[1] as f64 * f) as u8,
        (rgb[2] as f64 * f) as u8,
    ]
}

fn gamma_lut() -> &'static [u8; 256] {
    static LUT: OnceLock<[u8; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut l = [0u8; 256];
        for (i, v) in l.iter_mut().enumerate() {
            // Python round() is round-half-to-even.
            *v = (((i as f64 / 255.0).powf(GAMMA)) * 255.0).round_ties_even() as u8;
        }
        l
    })
}

/// The 256-entry output gamma table (exposed for the golden test).
pub fn gamma_table() -> &'static [u8; 256] {
    gamma_lut()
}

/// `_gamma`: per-channel gamma of one colour.
pub fn gamma(rgb: Rgb) -> Rgb {
    let l = gamma_lut();
    [l[rgb[0] as usize], l[rgb[1] as usize], l[rgb[2] as usize]]
}

/// `_lerp`: truncating per-channel blend.
pub fn lerp(a: Rgb, b: Rgb, t: f64) -> Rgb {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let ch = |i: usize| (a[i] as f64 + (b[i] as f64 - a[i] as f64) * t) as u8;
    [ch(0), ch(1), ch(2)]
}

/// `_palette_at`: sample a looping palette at fractional position `pos`.
pub fn palette_at(pal: &[Rgb], pos: f64) -> Rgb {
    let n = pal.len();
    if n == 1 {
        return pal[0];
    }
    let pos = pymod(pos, n as f64);
    let i = pos as usize;
    // `% n`: pymod can round up to exactly n for a tiny negative `pos`
    // (Python would raise IndexError there; we wrap instead).
    lerp(pal[i % n], pal[(i + 1) % n], pos - i as f64)
}

/// `_gradient`: non-looping palette gradient (first colour at 0, last at 1).
pub fn gradient(pal: &[Rgb], u: f64) -> Rgb {
    let n = pal.len();
    if n == 1 {
        return pal[0];
    }
    let p = u.clamp(0.0, 1.0) * (n - 1) as f64;
    let i = (p as usize).min(n - 2);
    lerp(pal[i], pal[i + 1], p - i as f64)
}

// ---- "pressure" effect constants ----
pub const PRESSURE_DECAY_S: f64 = 0.12;
pub const PRESSURE_DEFAULT_ACT_MM: f64 = 1.70;
pub const PRESSURE_MAX_MM: f64 = 3.40;
pub const PRESSURE_NOISE_MM: f64 = 0.05;
pub const PRESSURE_RAMP_STEPS: usize = 64;
pub const PRESSURE_ACT_REFRESH_S: f64 = 0.5;

/// `pressure_level`: depth -> 0..1 (0 released, 0.5 at actuation, 1 bottomed out).
pub fn pressure_level(mm: f64, act: f64, max_mm: f64) -> f64 {
    if !(mm >= PRESSURE_NOISE_MM) {
        return 0.0; // also NaN and negatives
    }
    if mm >= max_mm {
        return 1.0;
    }
    let act = if act.is_nan() { PRESSURE_DEFAULT_ACT_MM } else { act };
    let act = act.max(0.08).min(max_mm - 0.10);
    if mm < act {
        return 0.5 * mm / act;
    }
    0.5 + 0.5 * (mm - act) / (max_mm - act)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pymod_matches_python() {
        assert_eq!(pymod(-0.25, 1.0), 0.75);
        assert_eq!(pymod(5.5, 2.0), 1.5);
        assert_eq!(pymod(-5.5, 2.0), 0.5);
    }

    #[test]
    fn palette_at_wraps_instead_of_panicking() {
        let pal = [[1, 2, 3], [4, 5, 6], [7, 8, 9]];
        let _ = palette_at(&pal, -1e-20);
    }

    #[test]
    fn pressure_level_nan() {
        assert_eq!(pressure_level(f64::NAN, 1.0, PRESSURE_MAX_MM), 0.0);
        let a = pressure_level(1.0, f64::NAN, PRESSURE_MAX_MM);
        assert_eq!(a, pressure_level(1.0, PRESSURE_DEFAULT_ACT_MM, PRESSURE_MAX_MM));
    }
}
