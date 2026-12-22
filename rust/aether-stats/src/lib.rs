//! Port of telemetry.py + analytics.py (key statistics, typing analytics, auto-tune).
//!
//! * [`telemetry`] — the press recorder, the day-file store (`<root>/YYYY-MM-DD.json`,
//!   byte-compatible with the Python writer) and the bridge calls `get_stats`,
//!   `clear_stats`, `set_stats_enabled`.
//! * [`analytics`] — pure functions over telemetry buckets plus the bridge calls
//!   `get_analytics` and `get_tune_suggestions`.
//!
//! PRIVACY: aggregates only. Nothing here stores key sequences, text or per-keystroke
//! timestamps, and nothing touches a HID device.
pub mod analytics;
pub mod date;
pub mod pyfmt;
pub mod telemetry;
