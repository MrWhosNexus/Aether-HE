//! What the focus watcher knows about the field with the keyboard focus, read by the hook without waiting (security
//! review F1). No Windows call here: `win_focus` fills it, and the tests fill it by hand.
//!
//! The watcher counts focus events ([`FocusBoard::moved`]) and looks each new field up on a thread of its own, since UI
//! Automation can take as long as the app behind the field likes and a slow keyboard hook is removed by Windows. Until
//! the answer for the field the keys go to is in, the field is [`FieldKind::Unknown`]: the typist does nothing there.
//! A plain-text answer is looked at again every [`RECHECK_MS`] while it is used (a focus event Windows never sent must
//! not leave it standing for good), and holds meanwhile so typing is not cut up.

use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex, TryLockError,
};

use crate::{FieldId, FieldKind, Focus};

/// The windows the keyboard focus is in, as `GetGUIThreadInfo` reports them (handles as numbers).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub window: usize,
    pub control: usize,
}

/// A plain-text answer this old (in milliseconds) is looked up again the next time it is read.
pub const RECHECK_MS: u32 = 500;

#[derive(Clone, Copy, Debug)]
struct Answer {
    moved: u64,
    place: Place,
    kind: FieldKind,
    /// When it was published (the caller's clock, in milliseconds; wraps).
    at: u32,
}

#[derive(Debug, Default)]
pub struct FocusBoard {
    watching: AtomicBool,
    moved: AtomicU64,
    answer: Mutex<Option<Answer>>,
}

impl FocusBoard {
    pub const fn new() -> Self {
        Self {
            watching: AtomicBool::new(false),
            moved: AtomicU64::new(0),
            answer: Mutex::new(None),
        }
    }

    /// The watcher is running: fields can be looked up.
    pub fn start(&self) {
        self.moved();
        self.watching.store(true, Ordering::SeqCst);
    }

    /// The watcher stopped: every answer is forgotten, and a lookup still running can no longer land.
    pub fn stop(&self) {
        self.watching.store(false, Ordering::SeqCst);
        self.moved();
        *self.answer.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    /// A focus event: the keys may now go to another field, even inside the same window.
    pub fn moved(&self) {
        self.moved.fetch_add(1, Ordering::SeqCst);
    }

    /// Taken as a lookup starts; [`publish`](Self::publish) refuses the answer if the focus moved meanwhile.
    pub fn ticket(&self) -> u64 {
        self.moved.load(Ordering::SeqCst)
    }

    /// The lookup that started with `ticket` found `kind` at `place`, at `now`. False (and nothing kept) if the focus
    /// moved since, or the watcher stopped. `Unknown` is an answer too: the lookup failed, and is not asked for again
    /// until the focus moves.
    pub fn publish(&self, ticket: u64, place: Place, kind: FieldKind, now: u32) -> bool {
        let mut answer = self.answer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !self.watching.load(Ordering::SeqCst) || self.moved.load(Ordering::SeqCst) != ticket {
            return false;
        }
        *answer = Some(Answer {
            moved: ticket,
            place,
            kind,
            at: now,
        });
        true
    }

    /// The field at `place` at `now`, and whether a lookup should be asked for. Never waits: called from the hook.
    /// `password_edit` is what the focused window's own style says (a Win32 edit with `ES_PASSWORD`), which needs no
    /// lookup and wins over any answer.
    pub fn read(&self, place: Place, password_edit: bool, now: u32) -> (Focus, bool) {
        let moved = self.moved.load(Ordering::SeqCst);
        let field = FieldId {
            moved,
            window: place.window,
            control: place.control,
        };
        let focus = |kind| Focus { field, kind };
        if password_edit {
            return (focus(FieldKind::Password), false);
        }
        if !self.watching.load(Ordering::SeqCst) {
            return (focus(FieldKind::Unknown), false);
        }
        let answer = match self.answer.try_lock() {
            Ok(answer) => *answer,
            Err(TryLockError::Poisoned(poisoned)) => *poisoned.into_inner(),
            // An answer is landing right now: unknown for this key, the next one will see it.
            Err(TryLockError::WouldBlock) => return (focus(FieldKind::Unknown), false),
        };
        match answer {
            Some(answer) if answer.moved == moved && answer.place == place => {
                let stale = answer.kind == FieldKind::Text && now.wrapping_sub(answer.at) >= RECHECK_MS;
                (focus(answer.kind), stale)
            }
            _ => (focus(FieldKind::Unknown), true),
        }
    }
}

/// UI Automation's control type ids for the two kinds of element the typist may type into.
pub const EDIT: i32 = 50004;
pub const DOCUMENT: i32 = 50030;

/// Window classes whose own element stands for a page whose fields are not exposed yet: Chromium (Chrome, Edge,
/// Electron apps) and Firefox build their accessibility tree when a client first asks.
pub const HOSTS_NOT_READY: [&str; 2] = ["Chrome_RenderWidgetHostHWND", "MozillaWindowClass"];

/// What UI Automation said about the focused element; `None` for a property it could not read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub class: Option<String>,
    pub control: Option<i32>,
    pub keyboard_focus: Option<bool>,
    pub password: Option<bool>,
    /// The Value pattern's read-only flag; `None` when the element has no Value pattern.
    pub read_only: Option<bool>,
    /// The element has a Text pattern.
    pub text_pattern: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judged {
    Password,
    /// Positively an editable field with the keyboard focus, and not a password field.
    Text,
    /// A browser's page whose fields are not exposed yet: worth asking again soon.
    NotReady,
    Unknown,
}

/// Fails closed: a password flag wins whatever else is missing; plain text only for an element that is positively an
/// edit box or a document, has the keyboard focus, and can be typed into (a Value pattern that is not read-only, or
/// a Text pattern). Anything unread or anything else is unknown, where the typist does nothing.
pub fn judge(seen: &Seen) -> Judged {
    if seen.password == Some(true) {
        return Judged::Password;
    }
    let Some(class) = seen.class.as_deref() else {
        return Judged::Unknown;
    };
    if HOSTS_NOT_READY.contains(&class) {
        return Judged::NotReady;
    }
    let editable = match seen.read_only {
        Some(read_only) => !read_only,
        None => seen.text_pattern,
    };
    let field = matches!(seen.control, Some(EDIT | DOCUMENT));
    if seen.password == Some(false) && field && seen.keyboard_focus == Some(true) && editable {
        Judged::Text
    } else {
        Judged::Unknown
    }
}
