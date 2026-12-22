//! Key statistics (port of telemetry.py): per-key, per-day aggregates built from the
//! live travel stream.
//!
//! PRIVACY ANTI-GOAL: Aether must never become a keylogger. This module keeps per-key
//! COUNTERS only (presses, bottom-outs, a 34-bin peak-depth histogram, shallow attempts,
//! barely-over presses, summed time-to-peak). It never stores or transmits key
//! sequences, text, or per-keystroke timestamps; the only times it looks at are the two
//! ends of one press, and only their difference survives.
//!
//! Press segmentation (integer hundredths of a millimetre, `raw = round(mm*100)`, ties
//! to even like Python): see the constants below and `Telemetry::feed`. The day-file
//! format is exactly Python's: `{"boards":{slug:{"idx" | "idx@act": agg}},"date":...,
//! "games":{name:{slug:{...}}},"version":1}`, compact, sorted keys, ASCII only.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::de::{Deserializer, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::date::{local_today, Date};
use crate::pyfmt::{dump_json_string, py_round, py_round_int};

pub const NOISE_RAW: i64 = 5;
pub const ATTEMPT_MIN_RAW: i64 = 15;
pub const BOTTOM_RAW: i64 = 330;
pub const BARELY_RAW: i64 = 10;
pub const REPRESS_RAW: i64 = 30;
pub const TTP_CAP_MS: i64 = 1000;
pub const HIST_BINS: usize = 34;
pub const FIELDS: [&str; 6] = ["presses", "shallow", "barely", "bottom", "unrated", "ttp_ms"];
pub const FILE_VERSION: i64 = 1;
pub const KEEP_DAYS: i64 = 90;
pub const FLUSH_INTERVAL_S: f64 = 60.0;
pub const MAX_GAMES: usize = 40;
pub const GAME_NAME_MAX: usize = 64;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- games

/// Python's `str.isprintable` for one char. Exact for ASCII/Latin-1 and the format,
/// separator and private-use ranges; unassigned code points (category Cn) other than
/// the noncharacters are NOT detected (no Unicode tables in std).
fn is_printable(ch: char) -> bool {
    if ch == ' ' {
        return true;
    }
    let c = ch as u32;
    if ch.is_control() || ch.is_whitespace() {
        return false; // Cc, Zs, Zl, Zp
    }
    let cf = matches!(c,
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF
        | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F);
    let co = matches!(c, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD);
    let nonchar = (0xFDD0..=0xFDEF).contains(&c) || (c & 0xFFFE) == 0xFFFE;
    !(cf || co || nonchar)
}

/// A game label safe to store, or None (printable chars only, trimmed, <= 64 chars).
pub fn clean_game(name: &str) -> Option<String> {
    let filtered: String = name.chars().filter(|c| is_printable(*c)).collect();
    let s: String = filtered.trim().chars().take(GAME_NAME_MAX).collect();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

// ---------------------------------------------------------------- aggregates

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agg {
    pub presses: u64,
    pub shallow: u64,
    pub barely: u64,
    pub bottom: u64,
    pub unrated: u64,
    pub ttp_ms: u64,
    pub hist: [u64; HIST_BINS],
}

impl Default for Agg {
    fn default() -> Self {
        Agg::new()
    }
}

impl Agg {
    pub fn new() -> Agg {
        Agg { presses: 0, shallow: 0, barely: 0, bottom: 0, unrated: 0, ttp_ms: 0, hist: [0; HIST_BINS] }
    }

    pub fn is_empty(&self) -> bool {
        self.presses == 0
            && self.shallow == 0
            && self.barely == 0
            && self.bottom == 0
            && self.unrated == 0
            && self.ttp_ms == 0
            && self.hist.iter().all(|&h| h == 0)
    }

    /// Add `src` into `self` (Python `merge_agg`).
    pub fn merge(&mut self, src: &Agg) -> &mut Agg {
        self.presses = self.presses.saturating_add(src.presses);
        self.shallow = self.shallow.saturating_add(src.shallow);
        self.barely = self.barely.saturating_add(src.barely);
        self.bottom = self.bottom.saturating_add(src.bottom);
        self.unrated = self.unrated.saturating_add(src.unrated);
        self.ttp_ms = self.ttp_ms.saturating_add(src.ttp_ms);
        for i in 0..HIST_BINS {
            self.hist[i] = self.hist[i].saturating_add(src.hist[i]);
        }
        self
    }

    /// The day-file / bridge shape: the six counters plus `hist`.
    pub fn to_value(&self) -> Value {
        json!({
            "presses": self.presses, "shallow": self.shallow, "barely": self.barely,
            "bottom": self.bottom, "unrated": self.unrated, "ttp_ms": self.ttp_ms,
            "hist": self.hist.to_vec(),
        })
    }

    /// Python `_sanitise`: only known counters survive; wrong types become 0 / an
    /// all-zero histogram.
    fn sanitise(rec: &J) -> Agg {
        let mut agg = Agg::new();
        let obj = match rec {
            J::Obj(o) => o,
            _ => return agg,
        };
        let get = |k: &str| obj.iter().find(|(n, _)| n == k).map(|(_, v)| v);
        let nonneg = |v: Option<&J>| -> Option<u64> {
            match v {
                Some(J::Int(i)) if *i >= 0 => Some((*i).min(u64::MAX as i128) as u64),
                _ => None,
            }
        };
        agg.presses = nonneg(get("presses")).unwrap_or(0);
        agg.shallow = nonneg(get("shallow")).unwrap_or(0);
        agg.barely = nonneg(get("barely")).unwrap_or(0);
        agg.bottom = nonneg(get("bottom")).unwrap_or(0);
        agg.unrated = nonneg(get("unrated")).unwrap_or(0);
        agg.ttp_ms = nonneg(get("ttp_ms")).unwrap_or(0);
        if let Some(J::Arr(h)) = get("hist") {
            if h.len() == HIST_BINS {
                let vals: Option<Vec<u64>> = h.iter().map(|v| nonneg(Some(v))).collect();
                if let Some(vals) = vals {
                    agg.hist.copy_from_slice(&vals);
                }
            }
        }
        agg
    }
}

/// q-quantile (0..1) of the peak depth in mm, linear inside the 0.1 mm bin; None when
/// the histogram is empty.
pub fn peak_percentile(hist: &[u64], q: f64) -> Option<f64> {
    let total: u64 = hist.iter().sum();
    if total == 0 {
        return None;
    }
    let target = q * total as f64;
    let mut cb = 0u64;
    for (i, &c) in hist.iter().enumerate() {
        if c > 0 && (cb + c) as f64 >= target {
            return Some(py_round((i as f64 + (target - cb as f64) / c as f64) * 0.1, 2));
        }
        cb += c;
    }
    None
}

// ---------------------------------------------------------------- buckets

/// An aggregate bucket: a device index, plus the actuation (0.01 mm) the key had when
/// the runs ended; `act == None` = actuation unknown ("unrated").
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Bucket {
    pub idx: u32,
    pub act: Option<u32>,
}

impl Bucket {
    fn day_key(&self) -> String {
        match self.act {
            Some(a) => format!("{}@{}", self.idx, a),
            None => self.idx.to_string(),
        }
    }

    /// `^(\d{1,3})(?:@(\d{1,3}))?$` on a day-file key.
    fn parse(k: &str) -> Option<Bucket> {
        let k = k.strip_suffix('\n').unwrap_or(k); // Python's `$` allows one trailing \n
        let num = |s: &str| -> Option<u32> {
            if (1..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) {
                s.parse().ok()
            } else {
                None
            }
        };
        match k.split_once('@') {
            None => Some(Bucket { idx: num(k)?, act: None }),
            Some((a, b)) => Some(Bucket { idx: num(a)?, act: Some(num(b)?) }),
        }
    }
}

pub type Buckets = BTreeMap<Bucket, Agg>;
type Boards = BTreeMap<String, Buckets>;
/// Insertion-ordered name -> boards (file order matters for the per-day game cap).
type Games = Vec<(String, Boards)>;

/// Add every bucket of `src` into `dst` (summing equal buckets).
pub fn merge_buckets(dst: &mut Buckets, src: &Buckets) {
    for (b, a) in src {
        dst.entry(*b).or_default().merge(a);
    }
}

// ---------------------------------------------------------------- JSON tree

/// Order-preserving JSON tree (Python dicts keep file order; the game cap and the
/// games_seen tie order depend on it).
#[allow(dead_code)]
pub(crate) enum J {
    Null,
    Bool(bool),
    Int(i128),
    Float(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

struct JVisitor;

impl<'de> Visitor<'de> for JVisitor {
    type Value = J;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("any JSON value")
    }
    fn visit_bool<E>(self, v: bool) -> Result<J, E> {
        Ok(J::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<J, E> {
        Ok(J::Int(v as i128))
    }
    fn visit_u64<E>(self, v: u64) -> Result<J, E> {
        Ok(J::Int(v as i128))
    }
    fn visit_f64<E>(self, v: f64) -> Result<J, E> {
        Ok(J::Float(v))
    }
    fn visit_str<E>(self, v: &str) -> Result<J, E> {
        Ok(J::Str(v.to_owned()))
    }
    fn visit_string<E>(self, v: String) -> Result<J, E> {
        Ok(J::Str(v))
    }
    fn visit_unit<E>(self) -> Result<J, E> {
        Ok(J::Null)
    }
    fn visit_none<E>(self) -> Result<J, E> {
        Ok(J::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<J, A::Error> {
        let mut v = Vec::new();
        while let Some(e) = seq.next_element::<J>()? {
            v.push(e);
        }
        Ok(J::Arr(v))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<J, A::Error> {
        let mut v: Vec<(String, J)> = Vec::new();
        while let Some((k, val)) = map.next_entry::<String, J>()? {
            // Python dict: a repeated key keeps its first position, last value wins.
            match v.iter_mut().find(|(n, _)| *n == k) {
                Some(slot) => slot.1 = val,
                None => v.push((k, val)),
            }
        }
        Ok(J::Obj(v))
    }
}

impl<'de> Deserialize<'de> for J {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<J, D::Error> {
        d.deserialize_any(JVisitor)
    }
}

fn parse_boards(boards: &[(String, J)]) -> Boards {
    let mut out = Boards::new();
    for (slug, keys) in boards {
        let keys = match keys {
            J::Obj(k) => k,
            _ => continue,
        };
        let part = out.entry(slug.clone()).or_default();
        for (k, rec) in keys {
            if let Some(b) = Bucket::parse(k) {
                part.insert(b, Agg::sanitise(rec));
            }
        }
    }
    out
}

/// Python `_read_doc`: (boards, games) of one day file; empty when missing/corrupt.
fn parse_doc(text: &str) -> (Boards, Games) {
    let doc: J = match serde_json::from_str(text) {
        Ok(d) => d,
        Err(_) => return (Boards::new(), Games::new()),
    };
    let obj = match doc {
        J::Obj(o) => o,
        _ => return (Boards::new(), Games::new()),
    };
    let get = |k: &str| obj.iter().find(|(n, _)| n == k).map(|(_, v)| v);
    // `doc.get("version") != 1` (Python: True and 1.0 also equal 1).
    let version_ok = match get("version") {
        Some(J::Int(i)) => *i == FILE_VERSION as i128,
        Some(J::Float(f)) => *f == FILE_VERSION as f64,
        Some(J::Bool(b)) => *b,
        _ => false,
    };
    if !version_ok {
        return (Boards::new(), Games::new());
    }
    let mut games: Games = Vec::new();
    if let Some(J::Obj(raw)) = get("games") {
        for (name, gboards) in raw.iter().take(MAX_GAMES) {
            if let (Some(g), J::Obj(gb)) = (clean_game(name), gboards) {
                let parsed = parse_boards(gb);
                match games.iter_mut().find(|(n, _)| *n == g) {
                    Some(slot) => slot.1 = parsed,
                    None => games.push((g, parsed)),
                }
            }
        }
    }
    match get("boards") {
        Some(J::Obj(b)) => (parse_boards(b), games),
        _ => (Boards::new(), games),
    }
}

fn ser_boards(bs: &Boards) -> Value {
    let mut m = Map::new();
    for (slug, keys) in bs {
        let mut k = Map::new();
        for (b, a) in keys {
            k.insert(b.day_key(), a.to_value());
        }
        m.insert(slug.clone(), Value::Object(k));
    }
    Value::Object(m)
}

/// The exact text Python writes for one day file.
fn dump_doc(date: &str, boards: &Boards, games: &Games) -> String {
    let mut doc = Map::new();
    doc.insert("version".into(), json!(FILE_VERSION));
    doc.insert("date".into(), json!(date));
    doc.insert("boards".into(), ser_boards(boards));
    if !games.is_empty() {
        let mut g = Map::new();
        for (name, bs) in games {
            g.insert(name.clone(), ser_boards(bs));
        }
        doc.insert("games".into(), Value::Object(g));
    }
    dump_json_string(&Value::Object(doc))
}

/// Parse a day file's text and write it back the way the recorder would (no pending
/// data). For a file Python wrote this returns the same text.
pub fn rewrite_day_text(text: &str, date: &str) -> String {
    let (boards, games) = parse_doc(text);
    dump_doc(date, &boards, &games)
}

// ---------------------------------------------------------------- recorder

/// The "today" source: an ISO `YYYY-MM-DD` string, like Python's injected callable.
pub type TodayFn = Arc<dyn Fn() -> String + Send + Sync>;

pub struct Options {
    pub enabled: bool,
    pub board: Option<String>,
    pub today: Option<TodayFn>,
    /// Seconds between background flushes; 0 disables the flusher thread (tests).
    pub flush_interval_s: f64,
    pub keep_days: i64,
}

impl Default for Options {
    fn default() -> Self {
        Options { enabled: true, board: None, today: None, flush_interval_s: FLUSH_INTERVAL_S, keep_days: KEEP_DAYS }
    }
}

struct Run {
    t_start: f64,
    peak: i64,
    t_peak: f64,
    trough: i64,
}

type PendKey = (String, String, Option<String>); // (date, board, game)

struct State {
    enabled: bool,
    board: Option<String>,
    game: Option<String>,
    open: HashMap<u32, Run>,
    act: HashMap<u32, u32>,
    pending: Vec<(PendKey, Buckets)>,
}

struct Flusher {
    stop: Arc<(Mutex<bool>, Condvar)>,
    handle: JoinHandle<()>,
}

struct Inner {
    root: PathBuf,
    today: TodayFn,
    flush_interval_s: f64,
    keep_days: i64,
    state: Mutex<State>,
    io: Mutex<()>,
    flusher: Mutex<Option<Flusher>>,
}

/// The recorder. Cheap to clone (shared state); feed it from the reader thread and call
/// the rest from bridge threads.
#[derive(Clone)]
pub struct Telemetry {
    inner: Arc<Inner>,
}

fn pending_slot<'a>(pending: &'a mut Vec<(PendKey, Buckets)>, key: &PendKey) -> &'a mut Buckets {
    if let Some(i) = pending.iter().position(|(k, _)| k == key) {
        return &mut pending[i].1;
    }
    pending.push((key.clone(), Buckets::new()));
    &mut pending.last_mut().unwrap().1
}

impl Telemetry {
    pub fn new(root: impl Into<PathBuf>) -> Telemetry {
        Telemetry::with_options(root, Options::default())
    }

    pub fn with_options(root: impl Into<PathBuf>, o: Options) -> Telemetry {
        let today: TodayFn = o.today.unwrap_or_else(|| Arc::new(|| local_today().iso()));
        Telemetry {
            inner: Arc::new(Inner {
                root: root.into(),
                today,
                flush_interval_s: o.flush_interval_s,
                keep_days: o.keep_days,
                state: Mutex::new(State {
                    enabled: o.enabled,
                    board: o.board,
                    game: None,
                    open: HashMap::new(),
                    act: HashMap::new(),
                    pending: Vec::new(),
                }),
                io: Mutex::new(()),
                flusher: Mutex::new(None),
            }),
        }
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    // ---- state ----
    pub fn enabled(&self) -> bool {
        lock(&self.inner.state).enabled
    }

    pub fn board(&self) -> Option<String> {
        lock(&self.inner.state).board.clone()
    }

    pub fn set_enabled(&self, on: bool) {
        let mut st = lock(&self.inner.state);
        st.enabled = on;
        if !on {
            st.open.clear();
        }
    }

    pub fn set_board(&self, slug: Option<&str>) {
        let mut st = lock(&self.inner.state);
        st.board = slug.map(str::to_owned);
        st.open.clear();
        st.act.clear();
    }

    pub fn game(&self) -> Option<String> {
        lock(&self.inner.state).game.clone()
    }

    /// The foreground game (None = none): later runs are also counted under it. A press
    /// in flight is filed under the game at its end.
    pub fn set_game(&self, name: Option<&str>) {
        lock(&self.inner.state).game = name.and_then(clean_game);
    }

    /// Hand the firmware read-back ({device index: mm}) over. Non-finite and
    /// non-positive values are skipped.
    pub fn set_actuation(&self, mm_by_idx: impl IntoIterator<Item = (u32, f64)>) {
        let mut st = lock(&self.inner.state);
        for (idx, mm) in mm_by_idx {
            if !mm.is_finite() || mm <= 0.0 {
                continue;
            }
            st.act.insert(idx, py_round_int(mm * 100.0).clamp(0, u32::MAX as i64) as u32);
        }
    }

    /// Copy of the read-back actuation map ({device index: 0.01 mm}).
    pub fn actuation(&self) -> HashMap<u32, u32> {
        lock(&self.inner.state).act.clone()
    }

    pub fn forget_actuation(&self, idxs: impl IntoIterator<Item = u32>) {
        let mut st = lock(&self.inner.state);
        for i in idxs {
            st.act.remove(&i);
        }
    }

    /// Drop in-flight presses (reader replaced / paused): never stuck.
    pub fn abort_open(&self) {
        lock(&self.inner.state).open.clear();
    }

    // ---- sample intake ----

    /// One travel sample: key `idx` at `mm` depth, `t` seconds on any monotonic clock
    /// (only differences within one press are used). Ignored while disabled or without a
    /// board; non-finite depths are dropped.
    pub fn feed(&self, idx: u32, mm: f64, t: f64) {
        let mut st = lock(&self.inner.state);
        if !st.enabled || st.board.is_none() || !mm.is_finite() {
            return;
        }
        let raw = py_round_int(mm * 100.0);
        if raw < NOISE_RAW {
            if let Some(run) = st.open.remove(&idx) {
                self.record(&mut st, idx, &run);
            }
            return;
        }
        let run = match st.open.get_mut(&idx) {
            None => {
                st.open.insert(idx, Run { t_start: t, peak: raw, t_peak: t, trough: raw });
                return;
            }
            Some(r) => r,
        };
        if run.trough <= run.peak - REPRESS_RAW && raw >= run.trough + REPRESS_RAW {
            // re-press without release: close the run at its peak, start a new one
            let old = Run { t_start: run.t_start, peak: run.peak, t_peak: run.t_peak, trough: run.trough };
            *run = Run { t_start: t, peak: raw, t_peak: t, trough: raw };
            self.record(&mut st, idx, &old);
        } else if raw > run.peak {
            run.peak = raw;
            run.t_peak = t;
            run.trough = raw;
        } else if raw < run.trough {
            run.trough = raw;
        }
    }

    /// Fold one finished run into the pending aggregates (state lock held).
    fn record(&self, st: &mut State, idx: u32, run: &Run) {
        if run.peak <= ATTEMPT_MIN_RAW {
            return;
        }
        let board = match &st.board {
            Some(b) => b.clone(),
            None => return,
        };
        let act = st.act.get(&idx).copied();
        let bucket = Bucket { idx, act };
        let date = (self.inner.today)();
        let games: Vec<Option<String>> = match &st.game {
            Some(g) => vec![None, Some(g.clone())],
            None => vec![None],
        };
        for game in games {
            let slot = pending_slot(&mut st.pending, &(date.clone(), board.clone(), game));
            let agg = slot.entry(bucket).or_default();
            fold(agg, run.peak, act.map(|a| a as i64), run.t_start, run.t_peak);
        }
        self.ensure_flusher();
    }

    /// Start the daemon flusher on the first recorded run.
    fn ensure_flusher(&self) {
        let interval = self.inner.flush_interval_s;
        if !(interval > 0.0) {
            return;
        }
        let mut f = lock(&self.inner.flusher);
        if let Some(fl) = f.as_ref() {
            if !fl.handle.is_finished() {
                return;
            }
        }
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        let stop2 = stop.clone();
        let dur = Duration::from_secs_f64(interval);
        let handle = std::thread::Builder::new().name("aether-stats-flush".into()).spawn(move || loop {
            {
                let (m, cv) = &*stop2;
                let g = lock(m);
                let (g, _) = cv.wait_timeout_while(g, dur, |s| !*s).unwrap_or_else(|e| e.into_inner());
                if *g {
                    return;
                }
            }
            match weak.upgrade() {
                Some(inner) => {
                    Telemetry { inner }.flush();
                }
                None => return,
            }
        });
        if let Ok(handle) = handle {
            *f = Some(Flusher { stop, handle });
        }
    }

    // ---- storage ----
    fn path(&self, date: &str) -> PathBuf {
        self.inner.root.join(format!("{date}.json"))
    }

    fn read_doc(&self, date: &str) -> (Boards, Games) {
        match fs::read(self.path(date)).ok().and_then(|b| String::from_utf8(b).ok()) {
            Some(text) => parse_doc(&text),
            None => (Boards::new(), Games::new()),
        }
    }

    /// bucket -> aggregate for one day (file + pending) on the current board. `game`:
    /// only the runs counted while that game was in front.
    pub fn load_day_buckets(&self, date: &str, game: Option<&str>) -> Buckets {
        let _io = lock(&self.inner.io);
        let (boards, games) = self.read_doc(date);
        let st = lock(&self.inner.state);
        let src: Option<&Boards> = match game {
            None => Some(&boards),
            Some(g) => games.iter().find(|(n, _)| n == g).map(|(_, b)| b),
        };
        let mut out: Buckets = match (src, &st.board) {
            (Some(s), Some(b)) => s.get(b).cloned().unwrap_or_default(),
            _ => Buckets::new(),
        };
        if let Some(board) = &st.board {
            let key = (date.to_owned(), board.clone(), game.map(str::to_owned));
            if let Some((_, p)) = st.pending.iter().find(|(k, _)| *k == key) {
                merge_buckets(&mut out, p);
            }
        }
        out
    }

    /// idx -> aggregate for one day, every actuation bucket of a key merged.
    pub fn load_day(&self, date: &str) -> BTreeMap<u32, Agg> {
        merge_by_idx([self.load_day_buckets(date, None)].iter())
    }

    /// Write the pending deltas into their day files. True = nothing is left unwritten;
    /// false = a write failed (that delta is kept for the next flush).
    pub fn flush(&self) -> bool {
        let _io = lock(&self.inner.io);
        let snap = std::mem::take(&mut lock(&self.inner.state).pending);
        // by_date: first-seen date order, each with its ((board, game), keys) in order.
        let mut by_date: Vec<(String, Vec<((String, Option<String>), Buckets)>)> = Vec::new();
        for ((date, slug, game), keys) in snap {
            match by_date.iter_mut().find(|(d, _)| *d == date) {
                Some((_, v)) => v.push(((slug, game), keys)),
                None => by_date.push((date, vec![((slug, game), keys)])),
            }
        }
        let mut ok = true;
        let mut failed: Vec<usize> = Vec::new();
        let mut attempt = true;
        if !by_date.is_empty() {
            if let Err(e) = fs::create_dir_all(&self.inner.root) {
                log_warn(&format!("key statistics: cannot create {}: {e}", self.inner.root.display()));
                ok = false;
                failed = (0..by_date.len()).collect();
                attempt = false;
            }
        }
        if attempt {
            for (i, (date, boards)) in by_date.iter().enumerate() {
                let (mut cur, mut cur_games) = self.read_doc(date);
                for ((slug, game), keys) in boards {
                    let part: &mut Buckets = match game {
                        None => cur.entry(slug.clone()).or_default(),
                        Some(g) => {
                            let pos = cur_games.iter().position(|(n, _)| n == g);
                            let pos = match pos {
                                Some(p) => p,
                                None if cur_games.len() < MAX_GAMES => {
                                    cur_games.push((g.clone(), Boards::new()));
                                    cur_games.len() - 1
                                }
                                None => continue, // per-day game cap
                            };
                            cur_games[pos].1.entry(slug.clone()).or_default()
                        }
                    };
                    merge_buckets(part, keys);
                }
                let text = dump_doc(date, &cur, &cur_games);
                let path = self.path(date);
                let tmp = PathBuf::from(format!("{}.tmp", path.display()));
                let res = fs::write(&tmp, text.as_bytes()).and_then(|_| fs::rename(&tmp, &path));
                if let Err(e) = res {
                    log_warn(&format!("key statistics: write {date} failed: {e}"));
                    ok = false;
                    failed.push(i);
                }
            }
        }
        if !failed.is_empty() {
            let mut st = lock(&self.inner.state);
            for i in failed {
                let (date, boards) = &by_date[i];
                for ((slug, game), keys) in boards {
                    let key = (date.clone(), slug.clone(), game.clone());
                    merge_buckets(pending_slot(&mut st.pending, &key), keys);
                }
            }
        }
        self.prune();
        ok
    }

    fn prune(&self) {
        let root = &self.inner.root;
        if !root.is_dir() {
            return;
        }
        let today = match Date::parse(&(self.inner.today)()) {
            Some(d) => d,
            None => return,
        };
        let entries = match fs::read_dir(root) {
            Ok(e) => e,
            Err(_) => return,
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = match name.strip_suffix(".json") {
                Some(s) => s,
                None => continue,
            };
            if let Some(d) = Date::parse(stem) {
                if today.days() - d.days() >= self.inner.keep_days {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }

    /// Delete every day file and the in-memory counters. Returns the number of day
    /// files removed.
    pub fn clear(&self) -> u64 {
        let _io = lock(&self.inner.io);
        {
            let mut st = lock(&self.inner.state);
            st.pending.clear();
            st.open.clear();
        }
        let entries = match fs::read_dir(&self.inner.root) {
            Ok(e) => e,
            Err(_) => return 0,
        };
        let mut n = 0;
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let base = name.strip_suffix(".tmp").unwrap_or(&name);
            let is_json = base.len() == 15 && base.ends_with(".json");
            let date_ok = is_json && {
                let b = base.as_bytes();
                b[..10]
                    .iter()
                    .enumerate()
                    .all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
            };
            if !date_ok {
                continue;
            }
            if fs::remove_file(e.path()).is_ok() && name.ends_with(".json") {
                n += 1;
            }
        }
        n
    }

    /// Stop the flusher thread and write what is pending.
    pub fn close(&self) {
        let fl = lock(&self.inner.flusher).take();
        if let Some(fl) = fl {
            {
                let (m, cv) = &*fl.stop;
                *lock(m) = true;
                cv.notify_all();
            }
            let _ = fl.handle.join();
        }
        self.flush();
    }

    // ---- reading ----
    fn today_date(&self) -> Date {
        Date::parse(&(self.inner.today)()).unwrap_or_else(local_today)
    }

    /// `[(date, load_day_buckets(date, game))]` for the last `days` days (at least 1),
    /// newest first, today included.
    pub fn recent_buckets(&self, days: i64, game: Option<&str>) -> Vec<(String, Buckets)> {
        let today = self.today_date();
        (0..days.max(1))
            .map(|k| {
                let d = today.minus_days(k).iso();
                let b = self.load_day_buckets(&d, game);
                (d, b)
            })
            .collect()
    }

    /// `[(name, presses)]` of the games with counted presses on the current board in
    /// the last `days` days, busiest first.
    pub fn games_seen(&self, days: i64) -> Vec<(String, u64)> {
        let today = self.today_date();
        let mut tot: Vec<(String, u64)> = Vec::new();
        fn add(tot: &mut Vec<(String, u64)>, g: &str, n: u64) {
            match tot.iter_mut().find(|(k, _)| k == g) {
                Some(slot) => slot.1 += n,
                None => tot.push((g.to_owned(), n)),
            }
        }
        for k in 0..days.max(1) {
            let d = today.minus_days(k).iso();
            let _io = lock(&self.inner.io);
            let (_, games) = self.read_doc(&d);
            let st = lock(&self.inner.state);
            let board = st.board.clone();
            for (g, bs) in &games {
                if let Some(b) = board.as_ref().and_then(|b| bs.get(b)) {
                    for a in b.values() {
                        add(&mut tot, g, a.presses);
                    }
                }
            }
            for ((dd, slug, g), keys) in &st.pending {
                if *dd == d && Some(slug) == board.as_ref() {
                    if let Some(g) = g {
                        for a in keys.values() {
                            add(&mut tot, g, a.presses);
                        }
                    }
                }
            }
        }
        tot.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        tot
    }

    /// idx -> merged aggregate over the last `days` days (empty aggregates dropped).
    pub fn aggregate(&self, days: i64) -> BTreeMap<u32, Agg> {
        let today = self.today_date();
        let mut out: BTreeMap<u32, Agg> = BTreeMap::new();
        for k in 0..days.max(1) {
            let d = today.minus_days(k).iso();
            for (idx, a) in self.load_day(&d) {
                out.entry(idx).or_default().merge(&a);
            }
        }
        out.retain(|_, a| !a.is_empty());
        out
    }
}

fn log_warn(msg: &str) {
    eprintln!("[aether-stats] {msg}");
}

/// Python `_fold`.
fn fold(agg: &mut Agg, peak: i64, act: Option<i64>, t_start: f64, t_peak: f64) {
    agg.hist[((peak / 10) as usize).min(HIST_BINS - 1)] += 1;
    if peak >= BOTTOM_RAW {
        agg.bottom += 1;
    }
    match act {
        Some(a) if peak < a => agg.shallow += 1,
        _ => {
            agg.presses += 1;
            match act {
                None => agg.unrated += 1,
                Some(a) if peak <= a + BARELY_RAW => agg.barely += 1,
                _ => {}
            }
            agg.ttp_ms += TTP_CAP_MS.min(py_round_int((t_peak - t_start) * 1000.0)).max(0) as u64;
        }
    }
}

/// Merge every bucket of each day into one aggregate per device index.
pub fn merge_by_idx<'a>(days: impl IntoIterator<Item = &'a Buckets>) -> BTreeMap<u32, Agg> {
    let mut out: BTreeMap<u32, Agg> = BTreeMap::new();
    for day in days {
        for (b, a) in day {
            out.entry(b.idx).or_default().merge(a);
        }
    }
    out
}

// ---------------------------------------------------------------- bridge

/// `Api._STATS_UNAVAILABLE`.
pub fn stats_unavailable() -> Value {
    json!({"ok": false, "error": "key statistics are unavailable"})
}

/// `app_web._clamp_stats_days`: bridge `days` -> 1..=90 (non-int, bool -> 1).
pub fn clamp_stats_days(days: &Value) -> i64 {
    match days {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.clamp(1, KEEP_DAYS)
            } else if n.is_u64() {
                KEEP_DAYS
            } else {
                1
            }
        }
        _ => 1,
    }
}

/// `app_web._stats_default_enabled`: a stored bool wins; otherwise ON only on Windows.
/// `setting` is `settings[STATS_SETTING]`; `platform` e.g. "windows"/"win32"/"linux".
pub fn default_enabled(setting: Option<&Value>, platform: &str) -> bool {
    if let Some(Value::Bool(b)) = setting {
        return *b;
    }
    platform.starts_with("win")
}

impl Telemetry {
    /// `Api.get_stats`: per-key aggregates for the last `days` days keyed by design
    /// code (`code_of(idx)`, else `"idx<N>"`), plus totals.
    pub fn get_stats(&self, days: &Value, supported: bool, code_of: &dyn Fn(u32) -> Option<String>) -> Value {
        let days = clamp_stats_days(days);
        let mut keys = Map::new();
        let (mut presses, mut shallow, mut barely, mut bottom) = (0u64, 0u64, 0u64, 0u64);
        for (idx, agg) in self.aggregate(days) {
            let code = code_of(idx).filter(|c| !c.is_empty()).unwrap_or_else(|| format!("idx{idx}"));
            keys.insert(code, agg.to_value());
            presses += agg.presses;
            shallow += agg.shallow;
            barely += agg.barely;
            bottom += agg.bottom;
        }
        json!({
            "ok": true, "enabled": self.enabled(), "supported": supported,
            "board": self.board(), "days": days, "keys": keys,
            "totals": {"presses": presses, "shallow": shallow, "barely": barely, "bottom": bottom},
        })
    }

    /// `Api.clear_stats`.
    pub fn clear_stats(&self) -> Value {
        json!({"ok": true, "deleted": self.clear()})
    }

    /// `Api.set_stats_enabled`'s statistics half. The bridge saves the setting first,
    /// then calls this; with `on` it should then start the reader (owner "telemetry"),
    /// otherwise release the reader (the flush here is Python's final step).
    pub fn set_stats_enabled(&self, on: bool) -> Value {
        self.set_enabled(on);
        if !on {
            self.flush();
        }
        json!({"ok": true, "enabled": on})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_names() {
        assert_eq!(clean_game("  Halo\u{200b} Infinite  ").as_deref(), Some("Halo Infinite"));
        assert_eq!(clean_game("\u{7}\u{200b}"), None);
        assert_eq!(clean_game(&"x".repeat(100)).unwrap().len(), 64);
        assert_eq!(clean_game("Café ☃").as_deref(), Some("Café ☃"));
    }

    #[test]
    fn bucket_keys() {
        assert_eq!(Bucket::parse("12"), Some(Bucket { idx: 12, act: None }));
        assert_eq!(Bucket::parse("12@170"), Some(Bucket { idx: 12, act: Some(170) }));
        assert_eq!(Bucket::parse("1234"), None);
        assert_eq!(Bucket::parse("12@"), None);
        assert_eq!(Bucket::parse("a"), None);
        assert_eq!(Bucket { idx: 3, act: Some(150) }.day_key(), "3@150");
    }
}
