//! Link plumbing shared by the board drivers: the byte pipe plus "the board
//! answered" bookkeeping, and a lock that live readers give way to.
//! (Same discipline as `win60.rs`: every operation holds the link for its
//! whole request/reply exchange, so a read-back can never lose its replies.)

use crate::link::Link;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(crate) struct Tracked {
    inner: Box<dyn Link>,
    pub last_rx: Option<Instant>,
}

impl Tracked {
    pub fn write(&mut self, r: &[u8]) -> io::Result<()> {
        self.inner.write(r)
    }
    pub fn read(&mut self, timeout_ms: i32) -> io::Result<Option<Vec<u8>>> {
        let r = self.inner.read(timeout_ms)?;
        if r.is_some() {
            self.last_rx = Some(Instant::now());
        }
        Ok(r)
    }
}

pub(crate) struct LinkCell {
    link: Mutex<Tracked>,
    /// Operations waiting for the link (readers give way while > 0).
    waiting: AtomicUsize,
}

impl LinkCell {
    pub fn new(link: Box<dyn Link>) -> Self {
        Self { link: Mutex::new(Tracked { inner: link, last_rx: None }), waiting: AtomicUsize::new(0) }
    }

    /// Take the link for one operation (readers step aside meanwhile).
    pub fn lock(&self) -> MutexGuard<'_, Tracked> {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let g = self.link.lock().unwrap_or_else(|e| e.into_inner());
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        g
    }

    /// The link for a reader pass, unless an operation wants it.
    pub fn reader(&self) -> Option<MutexGuard<'_, Tracked>> {
        if self.waiting.load(Ordering::SeqCst) > 0 {
            return None;
        }
        match self.link.try_lock() {
            Ok(g) => Some(g),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    pub fn rx_age(&self) -> Option<Duration> {
        let g = self.link.lock().unwrap_or_else(|e| e.into_inner());
        Some(g.last_rx.map_or(Duration::MAX, |t| t.elapsed()))
    }
}
