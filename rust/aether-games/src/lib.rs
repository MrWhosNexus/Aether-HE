//! Port of games.py (game detection + per-game profiles) and the launch-on-startup
//! code of app_web.py / tray.py.
//!
//! Privacy (unchanged from Python): process enumeration is transient, only processes
//! whose file name could be a known game are opened, nothing about other processes is
//! kept, and the Discord "detectable" list is only ever DOWNLOADED.
//!
//! * [`util`] — `clean_name`, `norm_exe`, `exe_suffix`, Python-shaped helpers.
//! * [`detectable`] — Discord list parsing, the trailing-segment matcher, the cache
//!   store (injectable fetcher + clock) and the HTTPS fetch.
//! * [`procs`] — the [`procs::ProcessSource`] trait (Toolhelp32 on Windows), `scan`,
//!   `running_programs`.
//! * [`switcher`] — the pure, debounced [`switcher::GameSwitcher`].
//! * [`service`] — [`service::GameService`]: settings.json `games`, the poll thread and
//!   the bridge-facing methods with app_web.py's JSON shapes.
//! * [`autostart`] — the Windows Run-key store trait and `get_autostart` /
//!   `set_autostart`, plus the `--autostart` / `--minimized` start-hidden rules.
pub mod autostart;
pub mod detectable;
pub mod procs;
pub mod service;
pub mod switcher;
pub mod util;
