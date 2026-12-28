//! An in-memory, STATEFUL Win60 board for tests (no hardware, no timing).
//!
//! [`FakeBoard::link`] hands out a [`Link`] the real [`crate::win60::Win60`] driver can use: write reports
//! are decoded with the inverse of the `aether_protocol::build_*` functions and change the board's tables;
//! read requests are answered with reports the matching `parse_*` function accepts. Every write is logged
//! ([`WriteEvent`]) and deterministic faults can be injected (a dropped or cut-short page, a silent key, a
//! stale read, a failing write, a table that does not stick). Many links can share one board; each link has
//! its own reply queue.
//!
//! Tables are plain byte vectors keyed by name:
//! `keymap.base`, `keymap.fn` (528 bytes), `macro.0` .. `macro.9` (256, initially all 0xFF), `trigger`
//! (8 bytes per key: `[idx, mode, travel lo, hi, interval1 lo, hi, interval2 lo, hi]`, sorted by idx),
//! `deadband` (264), `switch` (132), `paint.slot0`, `paint.slot1` (396) and `paint.active` (1 byte).

use crate::link::Link;
use aether_protocol as proto;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

/// Device keys are `row * 22 + col` with 8 mask bits per column.
const KEY_INDEX_LIMIT: usize = 22 * 8;
const TRIGGER_RECORD: usize = 8;
const KEYMAP_PAGE: usize = 56;
const TABLE_PAGE: usize = 58;
const SWITCH_IDS: [u8; 4] = [1, 2, 3, 5];

/// One write report the board received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteEvent {
    /// 0-based, counted per board since the last [`FakeBoard::clear_log`].
    pub seq: usize,
    /// Table name (`keymap.base`, `macro.3`, `trigger`, ...) or `"other"`.
    pub kind: String,
    /// Page number of a paged table write; `None` for trigger and other writes.
    pub page: Option<usize>,
    /// False when the report was refused (injected failure) or ignored ([`FakeBoard::ignore_writes`]).
    pub applied: bool,
}

/// A paged table a request addresses.
struct Paged {
    name: String,
    cmd: u8,
    sub: u8,
    stride: usize,
}

/// What a report asks of the board.
enum Req {
    ReadPaged(Paged),
    ReadTrigger(usize),
    ReadPaintActive,
    ReadSwitchList,
    Heartbeat,
    DeviceInfo,
    FnKeys,
    /// Open or close the key-travel stream: changes nothing on the board, so it is not a write.
    TravelStream,
    WritePaged { name: String, stride: usize, page: usize, data: Vec<u8> },
    WriteTrigger { mode: u8, keys: Vec<usize>, travel: u16, interval1: u16, interval2: u16 },
    Other,
}

fn paged(name: &str, cmd: u8, sub: u8, stride: usize) -> Paged {
    Paged { name: name.to_string(), cmd, sub, stride }
}

fn write_page(name: &str, stride: usize, page: usize, data: Vec<u8>) -> Req {
    Req::WritePaged { name: name.to_string(), stride, page, data }
}

/// The inverse of the driver's `build_*` functions (and of its read requests).
fn decode(r: &[u8]) -> Req {
    if r.first() != Some(&proto::REPORT_ID) {
        return Req::Other;
    }
    // Body byte `i` (the report id is not part of the body).
    let b = |i: usize| r.get(i + 1).copied().unwrap_or(0);
    let page = ((b(2) as usize) << 8) | b(3) as usize;
    let data = || {
        let end = (6 + b(4) as usize).min(r.len());
        r.get(6..end).unwrap_or(&[]).to_vec()
    };
    // Only the exact frames of `build_open_trigger_test` (a key mask in body 6..28) and
    // `build_close_trigger_test`; anything else stays an unknown write.
    let zero_from = |i: usize| r.len() == proto::REPORT_LEN && r[i + 1..].iter().all(|&x| x == 0);
    let travel_stream = (b(0), b(1), b(2), b(3), b(4)) == (33, 0, 0, 0, 24)
        && ((b(5) == 2 && zero_from(28)) || (b(5) == 3 && zero_from(6)));
    if travel_stream {
        return Req::TravelStream;
    }
    match (b(0), b(1)) {
        (24, 128) => Req::ReadPaged(paged("keymap.base", 24, 128, KEYMAP_PAGE)),
        (24, 130) => Req::ReadPaged(paged("keymap.fn", 24, 130, KEYMAP_PAGE)),
        (24, 0) => write_page("keymap.base", KEYMAP_PAGE, page, data()),
        (24, 2) => write_page("keymap.fn", KEYMAP_PAGE, page, data()),
        (25, sub @ 0x80..=0x89) => {
            Req::ReadPaged(paged(&format!("macro.{}", sub & 0x7F), 25, sub, TABLE_PAGE))
        }
        (25, slot @ 0..=9) => write_page(&format!("macro.{slot}"), TABLE_PAGE, page, data()),
        (38, 0) => Req::ReadPaged(paged("deadband", 38, 0, TABLE_PAGE)),
        (38, 1) => write_page("deadband", TABLE_PAGE, page, data()),
        (37, 0) => Req::ReadSwitchList,
        (37, 2) => Req::ReadPaged(paged("switch", 37, 2, TABLE_PAGE)),
        (37, 1) => write_page("switch", TABLE_PAGE, page, data()),
        (9, 0x20) => Req::ReadPaintActive,
        (9, sub @ (0x80 | 0x81)) => {
            Req::ReadPaged(paged(&format!("paint.slot{}", sub & 1), 9, sub, proto::CUSTOM_LIGHT_CHUNK))
        }
        (9, slot @ (0 | 1)) => {
            write_page(&format!("paint.slot{slot}"), proto::CUSTOM_LIGHT_CHUNK, page, data())
        }
        (33, _) if b(4) == 24 => match b(5) {
            5 => Req::ReadTrigger(b(6) as usize * proto::ROW_STRIDE + b(7) as usize),
            mode @ (0 | 12 | 13) => {
                let keys = (0..KEY_INDEX_LIMIT)
                    .filter(|i| b(6 + i % proto::ROW_STRIDE) >> (i / proto::ROW_STRIDE) & 1 == 1)
                    .collect();
                let word = |lo: usize, hi: usize| b(lo) as u16 | (b(hi) as u16) << 8;
                Req::WriteTrigger {
                    mode,
                    keys,
                    travel: word(28, 32),
                    interval1: word(30, 34),
                    interval2: word(31, 35),
                }
            }
            _ => Req::Other,
        },
        (13, _) => Req::DeviceInfo,
        (1, _) => Req::Heartbeat,
        (14, _) => Req::FnKeys,
        _ => Req::Other,
    }
}

type TriggerCfg = (u8, u16, u16, u16);

fn encode_trigger(idx: usize, (mode, travel, i1, i2): TriggerCfg) -> [u8; TRIGGER_RECORD] {
    let (t, a, c) = (travel.to_le_bytes(), i1.to_le_bytes(), i2.to_le_bytes());
    [idx as u8, mode, t[0], t[1], a[0], a[1], c[0], c[1]]
}

fn decode_triggers(table: &[u8]) -> BTreeMap<usize, TriggerCfg> {
    table
        .chunks_exact(TRIGGER_RECORD)
        .map(|r| {
            let word = |i: usize| u16::from_le_bytes([r[i], r[i + 1]]);
            (r[0] as usize, (r[1], word(2), word(4), word(6)))
        })
        .collect()
}

fn encode_triggers(map: &BTreeMap<usize, TriggerCfg>) -> Vec<u8> {
    map.iter().flat_map(|(&i, &c)| encode_trigger(i, c)).collect()
}

/// A report: report id, then `body` zero-padded to 63 bytes.
fn report(body: &[u8]) -> Vec<u8> {
    let mut r = vec![0u8; proto::REPORT_LEN];
    r[0] = proto::REPORT_ID;
    r[1..1 + body.len()].copy_from_slice(body);
    r
}

/// One page of a paged read reply: `[cmd, sub, page hi, page lo, len, data...]`. `cut` drops the last data
/// byte from the report so the declared length exceeds what is present.
fn page_reply(p: &Paged, page: usize, data: &[u8], cut: bool) -> Vec<u8> {
    let mut body = vec![p.cmd, p.sub, (page >> 8) as u8, page as u8, data.len() as u8];
    body.extend_from_slice(data);
    let mut r = report(&body);
    if cut {
        r.truncate(5 + data.len());
    }
    r
}

/// Spend one use of a fault; `usize::MAX` never runs out.
fn take<K: Ord>(faults: &mut BTreeMap<K, usize>, key: &K) -> bool {
    match faults.get_mut(key) {
        Some(n) if *n == usize::MAX => true,
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    }
}

fn factory_tables(key_indices: &[usize]) -> BTreeMap<String, Vec<u8>> {
    let layer = |every: usize, first: u8, code1: u8| -> Vec<u8> {
        let mut t = vec![0u8; proto::KEYMAP_TABLE_BYTES];
        for i in (0..t.len() / 4).filter(|i| i % every == 0) {
            t[i * 4..i * 4 + 4].copy_from_slice(&[code1, first + (i / every) as u8, 0, 0]);
        }
        t
    };
    let triggers: BTreeMap<usize, TriggerCfg> = key_indices.iter().map(|&i| (i, (0, 170, 1, 1))).collect();
    let mut tables = BTreeMap::new();
    tables.insert("keymap.base".to_string(), layer(7, 4, 0));
    tables.insert("keymap.fn".to_string(), layer(11, 0x3A, 1));
    for slot in 0..proto::MACRO_SLOTS {
        tables.insert(format!("macro.{slot}"), vec![0xFF; proto::MACRO_SLOT_BYTES]);
    }
    tables.insert("trigger".to_string(), encode_triggers(&triggers));
    tables.insert(
        "deadband".to_string(),
        (0..proto::DEADBAND_TABLE_BYTES).map(|i| if i % 2 == 0 { 4 + (i / 2 % 3) as u8 } else { 5 + (i / 2 % 2) as u8 }).collect(),
    );
    tables.insert(
        "switch".to_string(),
        (0..proto::SWITCH_TABLE_BYTES).map(|i| SWITCH_IDS[i % SWITCH_IDS.len()]).collect(),
    );
    tables.insert("paint.slot0".to_string(), (0..proto::CUSTOM_LIGHT_TABLE_BYTES).map(|i| (i % 251) as u8).collect());
    tables.insert("paint.slot1".to_string(), (0..proto::CUSTOM_LIGHT_TABLE_BYTES).map(|i| (250 - i % 251) as u8).collect());
    tables.insert("paint.active".to_string(), vec![0]);
    tables
}

struct Inner {
    tables: BTreeMap<String, Vec<u8>>,
    /// Each table as it was before the most recent write to it began (for `stale_reads`).
    before_write: BTreeMap<String, Vec<u8>>,
    log: Vec<WriteEvent>,
    next_seq: usize,
    reads: BTreeMap<String, usize>,
    drop_page: BTreeMap<(String, usize), usize>,
    short_page: BTreeMap<(String, usize), usize>,
    stale: BTreeMap<String, usize>,
    fail_after: Option<usize>,
    fail_on: BTreeMap<String, usize>,
    ignored: BTreeSet<String>,
    fn_keys: BTreeSet<usize>,
}

impl Inner {
    fn table_mut(&mut self, name: &str) -> &mut Vec<u8> {
        self.tables.get_mut(name).unwrap_or_else(|| panic!("fake board: unknown table {name:?}"))
    }

    /// Count a read of `name` and return what the board answers with: the table, or (stale fault) the
    /// table before its most recent write.
    fn read_source(&mut self, name: &str) -> Vec<u8> {
        *self.reads.entry(name.to_string()).or_default() += 1;
        if take(&mut self.stale, &name.to_string()) {
            if let Some(old) = self.before_write.get(name) {
                return old.clone();
            }
        }
        self.tables[name].clone()
    }

    /// The reports the board sends back for a read request.
    fn answer(&mut self, req: Req) -> Vec<Vec<u8>> {
        match req {
            Req::ReadPaged(p) => {
                let table = self.read_source(&p.name);
                let mut out = Vec::new();
                for (page, data) in table.chunks(p.stride).enumerate() {
                    let key = (p.name.clone(), page);
                    let dropped = take(&mut self.drop_page, &key);
                    let cut = take(&mut self.short_page, &key);
                    if !dropped {
                        out.push(page_reply(&p, page, data, cut));
                    }
                }
                out
            }
            Req::ReadTrigger(idx) => {
                let table = self.read_source("trigger");
                let key = ("trigger".to_string(), idx);
                let dropped = take(&mut self.drop_page, &key);
                let cut = take(&mut self.short_page, &key);
                let Some(&(mode, travel, i1, i2)) = decode_triggers(&table).get(&idx) else { return vec![] };
                if dropped {
                    return vec![];
                }
                let (t, a, c) = (travel.to_le_bytes(), i1.to_le_bytes(), i2.to_le_bytes());
                let mut body = [0u8; 17];
                body[0] = 33;
                body[4] = 0x0c;
                body[5] = 5;
                body[6] = mode;
                body[7..15].copy_from_slice(&[t[0], t[0], a[0], c[0], t[1], t[1], a[1], c[1]]);
                body[15] = (idx / proto::ROW_STRIDE) as u8;
                body[16] = (idx % proto::ROW_STRIDE) as u8;
                let mut r = report(&body);
                if cut {
                    r.truncate(10);
                }
                vec![r]
            }
            Req::ReadPaintActive => {
                let table = self.read_source("paint.active");
                let key = ("paint.active".to_string(), 0);
                let dropped = take(&mut self.drop_page, &key);
                let cut = take(&mut self.short_page, &key);
                if dropped {
                    return vec![];
                }
                let mut r = report(&[9, table[0], 0, 0, 0]);
                if cut {
                    r.truncate(3);
                }
                vec![r]
            }
            Req::ReadSwitchList => {
                let mut body = vec![37, 0, 0, 0, 2 + SWITCH_IDS.len() as u8, 0, SWITCH_IDS.len() as u8];
                body.extend_from_slice(&SWITCH_IDS);
                vec![report(&body)]
            }
            Req::Heartbeat => {
                let mut body = [0u8; 23];
                body[0] = 1;
                body[4] = 0x11;
                body[17] = 0x02 | 0x04 | 0x10; // custom light, more switches, dead band
                vec![report(&body)]
            }
            Req::DeviceInfo => ["AULA-WIN60HE-FAKE", "2026-01-01"]
                .iter()
                .enumerate()
                .map(|(index, text)| {
                    let mut body = vec![13, 0, 0, index as u8, text.len() as u8];
                    body.extend_from_slice(text.as_bytes());
                    report(&body)
                })
                .collect(),
            Req::FnKeys => {
                let mut body = [0u8; 27];
                body[0] = 14;
                body[4] = proto::ROW_STRIDE as u8;
                for &k in &self.fn_keys {
                    body[5 + k % proto::ROW_STRIDE] |= 1 << (k / proto::ROW_STRIDE);
                }
                vec![report(&body)]
            }
            Req::WritePaged { .. } | Req::WriteTrigger { .. } | Req::TravelStream | Req::Other => vec![],
        }
    }

    fn snapshot(&mut self, name: &str) {
        let now = self.tables[name].clone();
        self.before_write.insert(name.to_string(), now);
    }

    /// Log one write report, apply `effect` unless a fault stops it. Err = injected failure.
    fn record_write(
        &mut self,
        kind: String,
        page: Option<usize>,
        effect: impl FnOnce(&mut Self) -> bool,
    ) -> io::Result<()> {
        let seq = self.next_seq;
        self.next_seq += 1;
        let mut fail = match self.fail_after {
            Some(0) => {
                self.fail_after = None;
                true
            }
            Some(n) => {
                self.fail_after = Some(n - 1);
                false
            }
            None => false,
        };
        let hit = match self.fail_on.get_mut(&kind) {
            Some(n) if *n > 1 => {
                *n -= 1;
                false
            }
            Some(_) => true,
            None => false,
        };
        if hit {
            self.fail_on.remove(&kind);
            fail = true;
        }
        let applied = !fail && !self.ignored.contains(&kind) && effect(self);
        self.log.push(WriteEvent { seq, kind, page, applied });
        if fail {
            return Err(io::Error::other("injected"));
        }
        Ok(())
    }

    /// Copy one page into a table (page 0 starts a new write: snapshot first). False when it does not fit.
    fn apply_page(&mut self, name: &str, stride: usize, page: usize, data: &[u8]) -> bool {
        if page == 0 {
            self.snapshot(name);
            if name.starts_with("paint.slot") {
                self.snapshot("paint.active");
            }
        }
        let table = self.table_mut(name);
        let start = page * stride;
        if start >= table.len() {
            return false;
        }
        let n = data.len().min(stride).min(table.len() - start);
        table[start..start + n].copy_from_slice(&data[..n]);
        if let Some(slot) = name.strip_prefix("paint.slot") {
            // The last slot written becomes the active one.
            self.table_mut("paint.active")[0] = (slot == "1") as u8;
        }
        true
    }

    fn apply_trigger(&mut self, mode: u8, keys: &[usize], cfg: (u16, u16, u16)) -> bool {
        self.snapshot("trigger");
        for rec in self.table_mut("trigger").chunks_exact_mut(TRIGGER_RECORD) {
            if keys.contains(&(rec[0] as usize)) {
                rec[1] = mode;
                rec[2..4].copy_from_slice(&cfg.0.to_le_bytes());
                rec[4..6].copy_from_slice(&cfg.1.to_le_bytes());
                rec[6..8].copy_from_slice(&cfg.2.to_le_bytes());
            }
        }
        true
    }

    /// One write report from a link. Returns the replies (reads only).
    fn handle(&mut self, report: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        match decode(report) {
            Req::WritePaged { name, stride, page, data } => {
                let kind = name.clone();
                self.record_write(kind, Some(page), |s| s.apply_page(&name, stride, page, &data))?;
                Ok(vec![])
            }
            Req::WriteTrigger { mode, keys, travel, interval1, interval2 } => {
                self.record_write("trigger".to_string(), None, |s| {
                    s.apply_trigger(mode, &keys, (travel, interval1, interval2))
                })?;
                Ok(vec![])
            }
            Req::TravelStream => Ok(vec![]),
            Req::Other => {
                self.record_write("other".to_string(), None, |_| true)?;
                Ok(vec![])
            }
            read => Ok(self.answer(read)),
        }
    }
}

/// The shared in-memory board. Cloning shares the same board.
#[derive(Clone)]
pub struct FakeBoard {
    inner: Arc<Mutex<Inner>>,
}

impl FakeBoard {
    /// A board with factory-like tables. `key_indices` are the keys the `trigger` table holds
    /// (mode 0, travel 170, intervals 1/1).
    pub fn new(key_indices: &[usize]) -> Self {
        assert!(key_indices.iter().all(|&i| i < KEY_INDEX_LIMIT), "key index outside the 22x8 mask");
        Self {
            inner: Arc::new(Mutex::new(Inner {
                tables: factory_tables(key_indices),
                before_write: BTreeMap::new(),
                log: Vec::new(),
                next_seq: 0,
                reads: BTreeMap::new(),
                drop_page: BTreeMap::new(),
                short_page: BTreeMap::new(),
                stale: BTreeMap::new(),
                fail_after: None,
                fail_on: BTreeMap::new(),
                ignored: BTreeSet::new(),
                fn_keys: BTreeSet::new(),
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new link to this board (its own reply queue).
    pub fn link(&self) -> FakeLink {
        FakeLink { board: self.clone(), queue: VecDeque::new() }
    }

    /// A table's bytes (trigger: 8 bytes per key sorted by index; `paint.active`: 1 byte).
    pub fn table(&self, name: &str) -> Vec<u8> {
        self.lock().table_mut(name).clone()
    }

    /// Replace a table directly (no write log, no stale snapshot).
    pub fn set_table(&self, name: &str, bytes: Vec<u8>) {
        let mut inner = self.lock();
        let bytes = if name == "trigger" { encode_triggers(&decode_triggers(&bytes)) } else { bytes };
        *inner.table_mut(name) = bytes;
    }

    /// One key's stored trigger config `(mode, travel, interval1, interval2)`.
    pub fn trigger(&self, idx: usize) -> Option<(u8, u16, u16, u16)> {
        decode_triggers(&self.lock().tables["trigger"]).get(&idx).copied()
    }

    /// Set (or add) one key's trigger config directly.
    pub fn set_trigger(&self, idx: usize, cfg: (u8, u16, u16, u16)) {
        assert!(idx < KEY_INDEX_LIMIT, "key index outside the 22x8 mask");
        let mut inner = self.lock();
        let mut map = decode_triggers(&inner.tables["trigger"]);
        map.insert(idx, cfg);
        *inner.table_mut("trigger") = encode_triggers(&map);
    }

    /// The keys the board reports as owning an Fn function itself (cmd 14); empty by default.
    pub fn set_fn_keys(&self, keys: &[usize]) {
        self.lock().fn_keys = keys.iter().copied().collect();
    }

    pub fn write_log(&self) -> Vec<WriteEvent> {
        self.lock().log.clone()
    }

    /// The kinds of the write log in order, consecutive duplicates collapsed.
    pub fn write_kinds(&self) -> Vec<String> {
        let mut kinds: Vec<String> = self.lock().log.iter().map(|e| e.kind.clone()).collect();
        kinds.dedup();
        kinds
    }

    pub fn clear_log(&self) {
        let mut inner = self.lock();
        inner.log.clear();
        inner.next_seq = 0;
    }

    /// Read requests received for a table (`trigger`: one per key asked; `paint.active` for the active slot).
    pub fn read_count(&self, kind: &str) -> usize {
        self.lock().reads.get(kind).copied().unwrap_or(0)
    }

    /// Omit page `page` of the reply for the next `times` reads of `table` (`usize::MAX` = always).
    /// For `trigger` the page is the key index: the key stays silent.
    pub fn drop_read_page(&self, table: &str, page: usize, times: usize) {
        self.lock().drop_page.insert((table.to_string(), page), times);
    }

    /// Cut page `page` of the reply short for the next `times` reads of `table`, so `parse_*` rejects it.
    /// For `trigger` the page is the key index.
    pub fn short_reply(&self, table: &str, page: usize, times: usize) {
        self.lock().short_page.insert((table.to_string(), page), times);
    }

    /// The next `times` trigger reads of key `idx` get no reply (`usize::MAX` = always).
    pub fn silence_key(&self, idx: usize, times: usize) {
        self.drop_read_page("trigger", idx, times);
    }

    /// The next `times` read requests of `table` return it as it was before its most recent write
    /// (`trigger`: counted per key asked; `usize::MAX` = always).
    pub fn stale_reads(&self, table: &str, times: usize) {
        self.lock().stale.insert(table.to_string(), times);
    }

    /// The write report after `n_writes` more write reports fails with an io error and is not applied;
    /// later writes work again. `fail_write_after(0)` fails the very next write.
    pub fn fail_write_after(&self, n_writes: usize) {
        self.lock().fail_after = Some(n_writes);
    }

    /// The `nth` (1-based, counted from now) write report to `table` fails and is not applied.
    pub fn fail_write_on(&self, table: &str, nth: usize) {
        self.lock().fail_on.insert(table.to_string(), nth);
    }

    /// Writes to `table` are accepted but change nothing (the log shows `applied: false`).
    pub fn ignore_writes(&self, table: &str, ignore: bool) {
        let mut inner = self.lock();
        if ignore {
            inner.ignored.insert(table.to_string());
        } else {
            inner.ignored.remove(table);
        }
    }
}

/// One connection to a [`FakeBoard`]; implements [`Link`].
pub struct FakeLink {
    board: FakeBoard,
    queue: VecDeque<Vec<u8>>,
}

impl Link for FakeLink {
    fn write(&mut self, report: &[u8]) -> io::Result<()> {
        let replies = self.board.lock().handle(report)?;
        self.queue.extend(replies);
        Ok(())
    }

    /// Queued replies in order; `Ok(None)` when empty (sleeps 1 ms at most, never the whole timeout).
    fn read(&mut self, timeout_ms: i32) -> io::Result<Option<Vec<u8>>> {
        if let Some(r) = self.queue.pop_front() {
            return Ok(Some(r));
        }
        if timeout_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{DriverError, Paint};
    use crate::win60::{LightRange, Win60};
    use crate::{Driver, KeyMap};
    use std::time::Duration;

    const KEYS: [usize; 4] = [22, 23, 24, 57];

    fn driver(board: &FakeBoard) -> Win60 {
        let mut d = Win60::new(Box::new(board.link()), LightRange::default());
        d.table_read_timeout = Duration::from_millis(60);
        d.trigger_read_timeout = Duration::from_millis(3);
        d.trigger_read_grace = Duration::from_millis(5);
        d
    }

    fn setup() -> (FakeBoard, Win60) {
        let board = FakeBoard::new(&KEYS);
        let d = driver(&board);
        (board, d)
    }

    fn events() -> Vec<proto::MacroEvent> {
        vec![
            proto::MacroEvent { delay: 0, hid: 4, down: true },
            proto::MacroEvent { delay: 20, hid: 4, down: false },
        ]
    }

    fn other_events() -> Vec<proto::MacroEvent> {
        vec![proto::MacroEvent { delay: 0, hid: 5, down: true }, proto::MacroEvent { delay: 7, hid: 5, down: false }]
    }

    fn paint(active: u8) -> Paint {
        Paint {
            active,
            slot0: (0..396).map(|i| (i * 3 % 256) as u8).collect(),
            slot1: (0..396).map(|i| (255 - i * 5 % 256) as u8).collect(),
        }
    }

    #[test]
    fn factory_state_has_the_documented_shape() {
        let board = FakeBoard::new(&KEYS);
        assert_eq!(board.table("keymap.base").len(), 528);
        assert_eq!(board.table("keymap.fn").len(), 528);
        assert!(board.table("keymap.base").iter().any(|&b| b != 0));
        assert!(board.table("keymap.fn").iter().any(|&b| b != 0));
        assert_eq!(board.table("deadband").len(), 264);
        assert_eq!(board.table("switch").len(), 132);
        for slot in 0..10 {
            assert_eq!(board.table(&format!("macro.{slot}")), vec![0xFF; 256]);
        }
        assert_eq!(board.table("paint.slot0").len(), 396);
        assert_ne!(board.table("paint.slot0"), board.table("paint.slot1"));
        assert_eq!(board.table("paint.active"), vec![0]);
        assert_eq!(board.trigger(23), Some((0, 170, 1, 1)));
        assert_eq!(board.trigger(5), None);
        assert_eq!(board.table("trigger").len(), 8 * KEYS.len());
        assert!(board.write_log().is_empty());
    }

    #[test]
    fn trigger_table_is_sorted_records_and_round_trips() {
        let board = FakeBoard::new(&[30, 22]);
        let t = board.table("trigger");
        assert_eq!(t, [22, 0, 170, 0, 1, 0, 1, 0, 30, 0, 170, 0, 1, 0, 1, 0]);
        board.set_trigger(25, (12, 40, 15, 30));
        board.set_trigger(22, (0, 99, 2, 3));
        assert_eq!(board.trigger(25), Some((12, 40, 15, 30)));
        assert_eq!(board.trigger(22), Some((0, 99, 2, 3)));
        let t = board.table("trigger");
        assert_eq!(t.len(), 24);
        assert_eq!(t[8], 25);
        board.set_table("trigger", t.clone());
        assert_eq!(board.table("trigger"), t);
        assert!(board.write_log().is_empty(), "direct edits are not logged");
    }

    #[test]
    fn keymap_layers_read_back_what_the_board_holds() {
        let (board, d) = setup();
        assert_eq!(d.read_keymap_layer(false).unwrap().unwrap(), board.table("keymap.base"));
        assert_eq!(d.read_keymap_layer(true).unwrap().unwrap(), board.table("keymap.fn"));
        let mut edited = board.table("keymap.fn");
        edited[100] = 0x77;
        board.set_table("keymap.fn", edited.clone());
        assert_eq!(d.read_keymap_layer(true).unwrap().unwrap(), edited);
        assert_eq!(board.read_count("keymap.base"), 1);
        assert_eq!(board.read_count("keymap.fn"), 2);
    }

    #[test]
    fn keymap_write_is_applied_page_by_page() {
        let board = FakeBoard::new(&KEYS);
        let mut link = board.link();
        let mut table = board.table("keymap.base");
        table[0] = 0xAA;
        table[527] = 0xBB;
        for pkt in proto::build_base_keymap_raw(&table) {
            link.write(&pkt).unwrap();
        }
        assert_eq!(board.table("keymap.base"), table);
        let log = board.write_log();
        assert_eq!(log.len(), 10);
        assert_eq!(log[9], WriteEvent { seq: 9, kind: "keymap.base".into(), page: Some(9), applied: true });
        for pkt in proto::build_fn_keymap_table(&table) {
            link.write(&pkt).unwrap();
        }
        assert_eq!(board.table("keymap.fn"), table);
        assert_eq!(board.write_kinds(), ["keymap.base", "keymap.fn"]);
    }

    #[test]
    fn macros_round_trip_through_the_real_driver() {
        let (board, d) = setup();
        assert!(d.list_macros().unwrap().is_empty(), "a never-written board lists nothing");
        assert_eq!(d.read_macro(3).unwrap(), None);
        d.write_macro(3, &events(), 1, 4).unwrap();
        let want = proto::MacroSlot { slot: 3, play_mode: 1, repeat_count: 4, events: events() };
        assert_eq!(d.read_macro(3).unwrap(), Some(want.clone()));
        assert_eq!(d.list_macros().unwrap().into_iter().collect::<Vec<_>>(), vec![(3, want)]);
        assert_eq!(board.table("macro.3"), proto::build_macro_table(3, &events(), 4, 1).unwrap());
        assert_eq!(board.table("macro.2"), vec![0xFF; 256]);
        d.write_macro(3, &[], 0, 0).unwrap();
        assert_eq!(board.table("macro.3"), vec![0; 256]);
        assert_eq!(d.read_macro(3).unwrap(), None);
    }

    #[test]
    fn actuation_written_by_the_driver_reads_back() {
        let (board, d) = setup();
        board.set_trigger(23, (0, 170, 9, 8));
        d.set_actuation(&[22, 23], 0, 1.25, None, None).unwrap();
        let got = d.read_trigger_config(&KEYS, None);
        assert_eq!(got.len(), 4);
        assert_eq!((got[&22].mode, got[&22].travel, got[&22].interval1, got[&22].interval2), (0, 125, 1, 1));
        assert_eq!((got[&23].travel, got[&23].interval1, got[&23].interval2), (125, 9, 8), "RT pair preserved");
        assert_eq!(got[&57].travel, 170, "keys not written are untouched");
        assert_eq!(board.trigger(24), Some((0, 170, 1, 1)));

        d.set_actuation(&[24, 57], 12, 0.4, Some(0.15), Some(0.3)).unwrap();
        assert_eq!(board.trigger(24), Some((12, 40, 15, 30)));
        assert_eq!(board.trigger(57), Some((12, 40, 15, 30)));
        let got = d.read_trigger_config(&[24, 57], None);
        assert_eq!(got[&57].mode, 12);
        assert!(board.read_count("trigger") >= 6);
    }

    #[test]
    fn trigger_detail_reads_through_a_keymap() {
        let (board, d) = setup();
        let layout = r#"{"keys":[
            {"index":22,"name":"Q","code":"KeyQ","hidCode":"14","x":0,"y":0},
            {"index":23,"name":"W","code":"KeyW","hidCode":"1A","x":10,"y":0},
            {"index":57,"name":"Space","code":"Space","hidCode":"2C","x":20,"y":0}]}"#;
        let km = KeyMap::from_json(layout).unwrap();
        d.set_actuation(&[22, 23, 57], 12, 0.5, Some(0.2), Some(0.25)).unwrap();
        let detail = d.read_trigger_detail(&km).unwrap();
        assert_eq!(detail.keys().copied().collect::<Vec<_>>(), [22, 23, 57]);
        let q = detail[&22];
        assert_eq!((q.mode, q.travel_mm, q.rt_press_mm, q.rt_release_mm), (12, 0.5, 0.2, 0.25));
        assert_eq!(board.trigger(23), Some((12, 50, 20, 25)));
    }

    #[test]
    fn deadband_and_switch_read_modify_write_stick() {
        let (board, d) = setup();
        let (db, sw) = (board.table("deadband"), board.table("switch"));
        d.set_deadband(&[(5usize, (10i64, 20i64))].into_iter().collect(), 0.1, 0.2).unwrap();
        let mut want = db.clone();
        want[10] = 10;
        want[11] = 20;
        assert_eq!(board.table("deadband"), want);
        d.set_switch(&[(7usize, 5i64)].into_iter().collect()).unwrap();
        let mut want = sw.clone();
        want[7] = 5;
        assert_eq!(board.table("switch"), want);
        assert_eq!(board.table("deadband").len(), 264);
        assert_eq!(board.read_count("deadband"), 1);
        assert_eq!(board.read_count("switch"), 1);
        assert_eq!(board.write_kinds(), ["deadband", "switch"]);
        assert_eq!(d.read_switch_list().unwrap(), [1, 2, 3, 5]);
    }

    #[test]
    fn paint_round_trips_with_active_slot_semantics() {
        let (board, d) = setup();
        let p = paint(1);
        d.write_paint(&p).unwrap();
        assert_eq!(board.table("paint.slot0"), p.slot0);
        assert_eq!(board.table("paint.slot1"), p.slot1);
        assert_eq!(board.table("paint.active"), vec![1]);
        assert_eq!(d.read_paint().unwrap(), p);
        assert_eq!(board.write_kinds(), ["paint.slot0", "paint.slot1"]);

        board.clear_log();
        let q = Paint { active: 0, slot0: paint(0).slot1, slot1: p.slot1.clone() };
        d.write_paint(&q).unwrap();
        assert_eq!(board.write_kinds(), ["paint.slot0"], "slot 0 active: only slot 0 is written");
        assert_eq!(board.table("paint.active"), vec![0]);
        assert_eq!(d.read_paint().unwrap(), q);
        assert!(board.read_count("paint.active") >= 2);
    }

    #[test]
    fn handshakes_are_answered() {
        let (board, d) = setup();
        let info = d.read_init_info(Duration::from_millis(60)).unwrap().unwrap();
        assert!(info.is_dead_band && info.is_custom_light && info.is_more_switch);
        let (fw, build) = d.device_info().unwrap().unwrap();
        assert_eq!((fw.as_deref(), build.as_deref()), (Some("AULA-WIN60HE-FAKE"), Some("2026-01-01")));
        assert!(d.probe_link(Duration::from_millis(60)).unwrap());
        assert!(board.write_log().is_empty(), "reads are not writes");
    }

    #[test]
    fn fn_key_state_is_empty_or_the_set_given() {
        let board = FakeBoard::new(&KEYS);
        let mut link = board.link();
        let ask = |link: &mut FakeLink| {
            link.write(&proto::build_read_fn_key_state()).unwrap();
            proto::parse_fn_key_state(&link.read(5).unwrap().unwrap()[1..]).unwrap()
        };
        assert!(ask(&mut link).is_empty());
        board.set_fn_keys(&[3, 25, 61]);
        assert_eq!(ask(&mut link).into_iter().collect::<Vec<_>>(), [3, 25, 61]);
    }

    #[test]
    fn lighting_and_unknown_writes_are_recorded_as_other() {
        let (board, d) = setup();
        d.set_lighting(&proto::Light { mode: 2, brightness: 3, ..Default::default() }).unwrap();
        d.set_poll_rate(2).unwrap();
        assert_eq!(board.write_kinds(), ["other"]);
        assert_eq!(board.write_log().len(), 2);
        assert_eq!(board.table("keymap.base"), FakeBoard::new(&KEYS).table("keymap.base"));
    }

    #[test]
    fn only_the_exact_travel_stream_frames_are_not_writes() {
        let (board, d) = setup();
        d.open_trigger_test(&KEYS).unwrap();
        d.close_trigger_test().unwrap();
        assert!(board.write_log().is_empty(), "{:?}", board.write_log());

        let open = proto::build_open_trigger_test(&[22]).unwrap();
        let close = proto::build_close_trigger_test();
        let mut link = board.link();
        // The neighbouring sub-command (reset every key's actuation), and each frame with a stray byte.
        let mut stray_open = open;
        stray_open[40] = 1;
        let mut stray_close = close;
        stray_close[10] = 1;
        for report in [proto::build_reset_trigger(), stray_open, stray_close] {
            board.clear_log();
            link.write(&report).unwrap();
            assert_eq!(board.write_kinds(), ["other"], "{:02x?}", &report[..12]);
        }
    }

    #[test]
    fn write_kinds_follow_the_order_written_with_runs_collapsed() {
        let (board, d) = setup();
        d.write_macro(3, &events(), 0, 1).unwrap();
        d.set_switch(&[(1usize, 2i64)].into_iter().collect()).unwrap();
        d.set_actuation(&[22], 12, 0.4, Some(0.1), Some(0.1)).unwrap();
        d.set_lighting(&proto::Light::default()).unwrap();
        d.write_macro(4, &events(), 0, 1).unwrap();
        assert_eq!(board.write_kinds(), ["macro.3", "switch", "trigger", "other", "macro.4"]);
        let log = board.write_log();
        assert_eq!(log.len(), 5 + 3 + 1 + 1 + 5, "five macro pages, three switch pages");
        assert!(log.iter().enumerate().all(|(i, e)| e.seq == i && e.applied));
        assert_eq!(log[0].page, Some(0));
        assert_eq!(log[8].page, None);
        board.clear_log();
        assert!(board.write_log().is_empty() && board.write_kinds().is_empty());
        d.write_macro(5, &events(), 0, 1).unwrap();
        assert_eq!(board.write_log()[0].seq, 0, "clear_log restarts the sequence");
    }

    #[test]
    fn a_dropped_page_makes_the_read_fail_until_its_uses_run_out() {
        let (board, d) = setup();
        board.drop_read_page("keymap.base", 3, 2);
        assert_eq!(d.read_keymap_layer(false).unwrap(), None);
        assert_eq!(d.read_keymap_layer(false).unwrap(), None);
        assert_eq!(d.read_keymap_layer(false).unwrap().unwrap(), board.table("keymap.base"));
        assert_eq!(board.read_count("keymap.base"), 3);
        board.drop_read_page("macro.2", 0, 1);
        assert!(matches!(d.read_macro(2), Err(DriverError::Failed(_))));
        assert_eq!(d.read_macro(2).unwrap(), None);
        board.drop_read_page("paint.slot1", 7, usize::MAX);
        assert!(d.read_paint().is_err());
        assert!(d.read_paint().is_err());
    }

    #[test]
    fn a_short_reply_is_rejected_by_the_parser() {
        let (board, d) = setup();
        board.short_reply("keymap.fn", 9, 1);
        assert_eq!(d.read_keymap_layer(true).unwrap(), None);
        assert_eq!(d.read_keymap_layer(true).unwrap().unwrap(), board.table("keymap.fn"));
        board.short_reply("deadband", 0, 1);
        assert!(d.set_deadband(&Default::default(), 0.0, 0.0).is_err());
        assert!(board.write_log().is_empty(), "a failed read aborts the read-modify-write");
        board.short_reply("trigger", 23, 1);
        assert!(!d.read_trigger_config(&KEYS, None).contains_key(&23));
        assert!(d.read_trigger_config(&KEYS, None).contains_key(&23));
        board.short_reply("paint.active", 0, 1);
        assert!(d.read_paint().is_err());
        assert!(d.read_paint().is_ok());
    }

    #[test]
    fn a_silenced_key_is_absent_from_the_trigger_read() {
        let (board, d) = setup();
        board.silence_key(23, usize::MAX);
        for _ in 0..2 {
            let got = d.read_trigger_config(&KEYS, None);
            assert_eq!(got.keys().copied().collect::<Vec<_>>(), [22, 24, 57]);
        }
        board.silence_key(23, 1);
        assert!(!d.read_trigger_config(&KEYS, None).contains_key(&23));
        assert!(d.read_trigger_config(&KEYS, None).contains_key(&23));
    }

    #[test]
    fn stale_reads_return_the_table_before_the_latest_write() {
        let (board, d) = setup();
        d.write_macro(3, &events(), 0, 1).unwrap();
        d.write_macro(3, &other_events(), 0, 1).unwrap();
        board.stale_reads("macro.3", 1);
        let stale = d.read_macro(3).unwrap().unwrap();
        assert_eq!(stale.events, events(), "the table as it was before the second write");
        assert_eq!(d.read_macro(3).unwrap().unwrap().events, other_events());

        d.set_actuation(&[22], 12, 0.4, Some(0.1), Some(0.1)).unwrap();
        board.stale_reads("trigger", 1);
        assert_eq!(d.read_trigger_config(&[22], None)[&22].mode, 0);
        assert_eq!(d.read_trigger_config(&[22], None)[&22].mode, 12);

        let p = paint(1);
        d.write_paint(&p).unwrap();
        board.stale_reads("paint.active", 1);
        assert_eq!(d.read_paint().unwrap().active, 0, "active slot as before the write");
        assert_eq!(d.read_paint().unwrap().active, 1);
    }

    #[test]
    fn a_stale_read_before_any_write_is_just_the_table() {
        let (board, d) = setup();
        board.stale_reads("keymap.base", 1);
        assert_eq!(d.read_keymap_layer(false).unwrap().unwrap(), board.table("keymap.base"));
    }

    #[test]
    fn fail_write_after_stops_a_macro_write_half_way() {
        let (board, d) = setup();
        board.fail_write_after(2);
        match d.write_macro(3, &events(), 0, 1) {
            Err(DriverError::Io(e)) => assert_eq!(e.to_string(), "injected"),
            other => panic!("expected an io error, got {other:?}"),
        }
        let image = proto::build_macro_table(3, &events(), 1, 0).unwrap();
        let held = board.table("macro.3");
        assert_eq!(held[..116], image[..116], "pages 0 and 1 landed");
        assert_eq!(held[116..], vec![0xFF; 140][..], "pages 2.. did not");
        let log = board.write_log();
        assert_eq!(log.iter().map(|e| e.applied).collect::<Vec<_>>(), [true, true, false]);
        assert_eq!(log[2].page, Some(2));
        d.write_macro(3, &events(), 0, 1).unwrap();
        assert_eq!(board.table("macro.3"), image, "later writes work again");
    }

    #[test]
    fn fail_write_on_counts_writes_to_that_table_only() {
        let (board, d) = setup();
        board.fail_write_on("macro.4", 2);
        d.write_macro(3, &events(), 0, 1).unwrap();
        assert!(d.write_macro(4, &events(), 0, 1).is_err());
        let log = board.write_log();
        assert_eq!(log.iter().filter(|e| e.kind == "macro.4").map(|e| e.applied).collect::<Vec<_>>(), [true, false]);
        assert_eq!(board.table("macro.4")[116..], vec![0xFF; 140][..]);
        d.write_macro(4, &events(), 0, 1).unwrap();
        assert_eq!(board.table("macro.4"), proto::build_macro_table(4, &events(), 1, 0).unwrap());
    }

    #[test]
    fn ignored_writes_are_accepted_but_leave_the_table_unchanged() {
        let (board, d) = setup();
        let before = board.table("deadband");
        board.ignore_writes("deadband", true);
        d.set_deadband(&[(5usize, (10i64, 20i64))].into_iter().collect(), 0.1, 0.2).unwrap();
        assert_eq!(board.table("deadband"), before);
        let log = board.write_log();
        assert_eq!(log.len(), 5);
        assert!(log.iter().all(|e| e.kind == "deadband" && !e.applied));
        board.ignore_writes("deadband", false);
        d.set_deadband(&[(5usize, (10i64, 20i64))].into_iter().collect(), 0.1, 0.2).unwrap();
        assert_eq!(board.table("deadband")[10..12], [10, 20]);
    }

    #[test]
    fn links_share_the_board_but_not_their_reply_queues() {
        let board = FakeBoard::new(&KEYS);
        let (mut a, mut b) = (board.link(), board.link());
        a.write(&proto::build_read_keymap_init(false)).unwrap();
        assert_eq!(b.read(0).unwrap(), None, "b never sees a's replies");
        let first = a.read(0).unwrap().unwrap();
        assert_eq!(first[..6], [1, 24, 128, 0, 0, 56]);
        let mut edited = board.table("keymap.base");
        edited[0] = 0x42;
        board.set_table("keymap.base", edited.clone());
        b.write(&proto::build_read_keymap_init(false)).unwrap();
        assert_eq!(b.read(0).unwrap().unwrap()[6], 0x42, "b sees the shared table");
        let mut left = 1;
        while a.read(0).unwrap().is_some() {
            left += 1;
        }
        assert_eq!(left, 10, "a still had all ten pages queued");
    }

    #[test]
    fn read_returns_promptly_when_empty() {
        let mut link = FakeBoard::new(&KEYS).link();
        let t = std::time::Instant::now();
        assert_eq!(link.read(500).unwrap(), None);
        assert!(t.elapsed() < Duration::from_millis(200));
    }
}
