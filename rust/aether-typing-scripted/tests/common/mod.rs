//! What the tests share: a made-up computer, a text field that behaves like upstream's `keyboard/desk.c`, and a
//! `Desk`, the person typing into it with the Rust port (`Typist`, or `win_host::Core`) between them.
//!
//! Nothing here installs a hook, injects a key or calls a Win32 input function. Every key is a `KeyEvent` handed to
//! the port; what the port sends is applied to the field, in order, as a computer would receive it.
#![allow(dead_code)]
#![cfg(windows)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use aether_typing::win_host::{flush, hook_key, Core};
use aether_typing::{Computer, Engine, Focus, KeyEvent, KeyId, Mods, Origin, Reaction, Typist, Verdict};

// ---- the keys (set-1 scan codes of a US keyboard; written out here, not read back from the port) -------------------

pub const ESCAPE: KeyId = KeyId::new(0x01, false);
pub const BACKSPACE: KeyId = KeyId::new(0x0E, false);
pub const TAB: KeyId = KeyId::new(0x0F, false);
pub const ENTER: KeyId = KeyId::new(0x1C, false);
pub const NUMPAD_ENTER: KeyId = KeyId::new(0x1C, true);
pub const LEFT_CTRL: KeyId = KeyId::new(0x1D, false);
pub const LEFT_SHIFT: KeyId = KeyId::new(0x2A, false);
pub const RIGHT_SHIFT: KeyId = KeyId::new(0x36, false);
pub const LEFT_ALT: KeyId = KeyId::new(0x38, false);
pub const SPACE: KeyId = KeyId::new(0x39, false);
pub const CAPS_LOCK: KeyId = KeyId::new(0x3A, false);
pub const LEFT_GUI: KeyId = KeyId::new(0x5B, true);
pub const LEFT: KeyId = KeyId::new(0x4B, true);
pub const RIGHT: KeyId = KeyId::new(0x4D, true);
pub const KEY_A: KeyId = KeyId::new(0x1E, false);
pub const KEY_C: KeyId = KeyId::new(0x2E, false);
pub const KEY_L: KeyId = KeyId::new(0x26, false);
pub const KEY_P: KeyId = KeyId::new(0x19, false);

/// (scan code, character without Shift, with Shift).
const PRINTABLE: [(u16, char, char); 48] = [
    (0x29, '`', '~'),
    (0x02, '1', '!'),
    (0x03, '2', '@'),
    (0x04, '3', '#'),
    (0x05, '4', '$'),
    (0x06, '5', '%'),
    (0x07, '6', '^'),
    (0x08, '7', '&'),
    (0x09, '8', '*'),
    (0x0A, '9', '('),
    (0x0B, '0', ')'),
    (0x0C, '-', '_'),
    (0x0D, '=', '+'),
    (0x10, 'q', 'Q'),
    (0x11, 'w', 'W'),
    (0x12, 'e', 'E'),
    (0x13, 'r', 'R'),
    (0x14, 't', 'T'),
    (0x15, 'y', 'Y'),
    (0x16, 'u', 'U'),
    (0x17, 'i', 'I'),
    (0x18, 'o', 'O'),
    (0x19, 'p', 'P'),
    (0x1A, '[', '{'),
    (0x1B, ']', '}'),
    (0x2B, '\\', '|'),
    (0x1E, 'a', 'A'),
    (0x1F, 's', 'S'),
    (0x20, 'd', 'D'),
    (0x21, 'f', 'F'),
    (0x22, 'g', 'G'),
    (0x23, 'h', 'H'),
    (0x24, 'j', 'J'),
    (0x25, 'k', 'K'),
    (0x26, 'l', 'L'),
    (0x27, ';', ':'),
    (0x28, '\'', '"'),
    (0x2C, 'z', 'Z'),
    (0x2D, 'x', 'X'),
    (0x2E, 'c', 'C'),
    (0x2F, 'v', 'V'),
    (0x30, 'b', 'B'),
    (0x31, 'n', 'N'),
    (0x32, 'm', 'M'),
    (0x33, ',', '<'),
    (0x34, '.', '>'),
    (0x35, '/', '?'),
    (0x39, ' ', ' '),
];

/// Every key that types a character on a US keyboard: (key, character, character with Shift).
pub fn printable_keys() -> Vec<(KeyId, char, char)> {
    PRINTABLE
        .iter()
        .map(|&(scan, plain, shifted)| (KeyId::new(scan, false), plain, shifted))
        .collect()
}

/// The key that types `c` on a US keyboard, and whether Shift is held for it.
pub fn key_for(c: char) -> (KeyId, bool) {
    PRINTABLE
        .iter()
        .find_map(|&(scan, plain, shifted)| {
            (c == plain)
                .then_some((KeyId::new(scan, false), false))
                .or_else(|| (c == shifted).then_some((KeyId::new(scan, false), true)))
        })
        .unwrap_or_else(|| panic!("no key types {c:?}"))
}

fn character(id: KeyId, shift: bool) -> Option<char> {
    if id.extended {
        return None;
    }
    PRINTABLE
        .iter()
        .find(|&&(scan, ..)| scan == id.scan)
        .map(|&(_, plain, shifted)| if shift { shifted } else { plain })
}

/// A key event as the hook would hand it over for a key the user presses: a virtual-key code that is not 0 (0 marks
/// what the typist makes itself).
pub fn physical(id: KeyId, down: bool) -> KeyEvent {
    KeyEvent {
        id,
        vk: 0x100 + id.scan + if id.extended { 0x200 } else { 0 },
        down,
    }
}

// ---- the computer ------------------------------------------------------------------------------------------------

/// The things only the PC can say: which modifiers are held, and whether Caps Lock is on.
#[derive(Default)]
pub struct Pc {
    pub mods: Cell<Mods>,
    pub caps: Cell<bool>,
    /// Where the keys go: one plain text field unless a test moves it.
    pub focus: Cell<Focus>,
}

impl Computer for Pc {
    fn mods(&self) -> Mods {
        self.mods.get()
    }
    fn caps_lock(&self) -> bool {
        self.caps.get()
    }
    fn focus(&self) -> Focus {
        self.focus.get()
    }
}

impl Pc {
    /// The user holds (or lets go of) a modifier key.
    pub fn hold(&self, id: KeyId, down: bool) {
        let mut m = self.mods.get();
        let flag = match (id.scan, id.extended) {
            (0x2A, false) => &mut m.left_shift,
            (0x36, _) => &mut m.right_shift,
            (0x1D, false) => &mut m.left_ctrl,
            (0x1D, true) => &mut m.right_ctrl,
            (0x38, false) => &mut m.left_alt,
            (0x38, true) => &mut m.right_alt,
            (0x5B, true) => &mut m.left_gui,
            (0x5C, true) => &mut m.right_gui,
            _ => return,
        };
        *flag = down;
        self.mods.set(m);
    }
}

// ---- the text field ----------------------------------------------------------------------------------------------

#[derive(Default)]
struct Inner {
    text: String,
    /// The last `selection` characters are selected (the cursor is always at the end, as in desk.c).
    selection: usize,
    held: Vec<KeyId>,
    log: Vec<KeyEvent>,
    shortcuts: Vec<KeyId>,
    shift_tabs: usize,
}

/// A text field like upstream's `keyboard/desk.c`: typing replaces the selection, Backspace deletes it (or one
/// character), Right collapses it, Shift+Left selects one more character back; Enter collapses a selection and adds
/// a new line. A key is on screen once it was applied here, nowhere else.
///
/// Unlike desk.c it takes key events, as a computer does, so a modifier the keyboard left held, a Shift it forgot or a
/// scan code it got wrong shows. A key chord with Ctrl, Alt or the Windows key is a shortcut: it types nothing.
/// An event the typist made itself (`vk == 0`) that the field has no meaning for panics; one the user pressed is
/// ignored (the field has no cursor to move).
#[derive(Default)]
pub struct Field(RefCell<Inner>);

fn norm(id: KeyId) -> KeyId {
    // Windows reports the right Shift to a hook with or without the extended flag.
    if id.scan == 0x36 {
        RIGHT_SHIFT
    } else {
        id
    }
}

fn is_modifier(id: KeyId) -> bool {
    matches!(
        (id.scan, id.extended),
        (0x2A | 0x36, _) | (0x1D | 0x38, _) | (0x5B | 0x5C, true)
    )
}

impl Inner {
    fn shift(&self) -> bool {
        self.held.iter().any(|k| matches!(k.scan, 0x2A | 0x36))
    }
    fn command(&self) -> bool {
        self.held
            .iter()
            .any(|k| matches!((k.scan, k.extended), (0x1D | 0x38, _) | (0x5B | 0x5C, true)))
    }
    fn insert(&mut self, s: &str) {
        let keep = self.text.len() - self.selection;
        self.text.truncate(keep);
        self.selection = 0;
        self.text.push_str(s);
    }
    fn delete_back(&mut self) {
        let gone = if self.selection > 0 {
            self.selection
        } else {
            1
        };
        let keep = self.text.len().saturating_sub(gone);
        self.text.truncate(keep);
        self.selection = 0;
    }
}

impl Field {
    pub fn apply(&self, ev: KeyEvent) {
        let mut f = self.0.borrow_mut();
        f.log.push(ev);
        let id = norm(ev.id);
        if is_modifier(id) {
            f.held.retain(|k| *k != id);
            if ev.down {
                f.held.push(id);
            }
            return;
        }
        if !ev.down {
            return;
        }
        let by_typist = ev.vk == 0;
        let (shift, command) = (f.shift(), f.command());
        if let Some(c) = character(id, shift) {
            if command {
                f.shortcuts.push(id);
            } else {
                f.insert(&c.to_string());
            }
        } else if id == BACKSPACE {
            if command {
                f.shortcuts.push(id);
            } else {
                f.delete_back();
            }
        } else if id == ENTER {
            if command {
                f.shortcuts.push(id);
            } else {
                // desk.c: Enter collapses a selection, then adds the new line.
                f.selection = 0;
                f.insert("\n");
            }
        } else if id == TAB {
            if command {
                f.shortcuts.push(id);
            } else if shift {
                f.shift_tabs += 1; // moves back through fields: no text
            } else {
                f.insert("\t");
            }
        } else if id == LEFT && shift {
            f.selection = (f.selection + 1).min(f.text.len());
        } else if id == RIGHT {
            f.selection = 0;
        } else if by_typist {
            panic!("the typist sent {ev:?}, which the field has no meaning for");
        }
    }

    pub fn text(&self) -> String {
        self.0.borrow().text.clone()
    }
    pub fn selection(&self) -> usize {
        self.0.borrow().selection
    }
    pub fn selected(&self) -> String {
        let f = self.0.borrow();
        f.text[f.text.len() - f.selection..].to_string()
    }
    /// Every event applied so far, in order.
    pub fn log(&self) -> Vec<KeyEvent> {
        self.0.borrow().log.clone()
    }
    pub fn log_len(&self) -> usize {
        self.0.borrow().log.len()
    }
    /// The modifier keys the field believes are down.
    pub fn held(&self) -> Vec<KeyId> {
        self.0.borrow().held.clone()
    }
    /// Keys pressed with Ctrl, Alt or the Windows key down: shortcuts, not text.
    pub fn shortcuts(&self) -> Vec<KeyId> {
        self.0.borrow().shortcuts.clone()
    }
    pub fn shift_tabs(&self) -> usize {
        self.0.borrow().shift_tabs
    }
    /// Start from this text, unselected.
    pub fn set_text(&self, s: &str) {
        let mut f = self.0.borrow_mut();
        f.text = s.to_string();
        f.selection = 0;
    }
}

// ---- the packed data ---------------------------------------------------------------------------------------------

/// upstream tests/test_keyboard.py `WORDS`, packed by `fixtures/make_words.py` with our copy of the packer.
pub static WORDS: &[u8] = include_bytes!("../fixtures/words.bin");

/// `hashed_guard.pack`: "MKG1", buckets (4096), gram (4), a pad byte, bias, scale and `hold_at` as f32, then one
/// signed byte of weight per bucket (all 0 here).
fn pack_guard(bias: f32, scale: f32, hold_at: f32) -> Vec<u8> {
    let mut bytes = b"MKG1".to_vec();
    bytes.extend(4096u16.to_le_bytes());
    bytes.extend([4, 0]);
    for v in [bias, scale, hold_at] {
        bytes.extend(v.to_le_bytes());
    }
    bytes.resize(20 + 4096, 0);
    bytes
}

/// upstream `QUIET_GUARD` (bias -5, scale 0.01, no weights) at 0.5: scores about 0.0067, never reaches it.
pub fn quiet_guard() -> &'static [u8] {
    static GUARD: OnceLock<Vec<u8>> = OnceLock::new();
    GUARD.get_or_init(|| pack_guard(-5.0, 0.01, 0.5))
}

/// upstream `dict(QUIET_GUARD, bias=5.0)` at 0.9: scores about 0.993 for any text.
pub fn hostile_guard() -> &'static [u8] {
    static GUARD: OnceLock<Vec<u8>> = OnceLock::new();
    GUARD.get_or_init(|| pack_guard(5.0, 0.01, 0.9))
}

pub fn open_engine(guard: &'static [u8]) -> Engine {
    aether_typing_scripted::open(WORDS, guard)
        .expect("the scripted model, word list and guard open")
}

// ---- the person at the desk --------------------------------------------------------------------------------------

/// `host.py`: time between two typed keys.
pub const KEY_MS: u32 = 120;
/// `host.py`: calls of `work` that finish any job.
pub const SETTLE_CALLS: u32 = 2000;

/// What reaches the computer from the port: the typist alone (`Typist::key` and `work`, applying what they send), or
/// the typing thread's decisions (`win_host::Core`, `hook_key` and `flush`, with the sending calling the hook back as
/// `SendInput` does).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    Typist,
    Core,
}

/// The keys of `host.py` `DESK_KEYS`.
#[derive(Clone, Copy, Debug)]
pub enum Named {
    Backspace,
    Tab,
    Enter,
    /// Enter with Ctrl held.
    EnterModified,
    /// A cursor key: it changes nothing in the field (the cursor is always at the end).
    Other,
}

/// `win_host::Core` and what it needs to send: the sending calls the hook back for each event, with the origin
/// `SendInput` gives them (ours), and then the computer has it.
struct Wired {
    core: RefCell<Core>,
    pc: Rc<Pc>,
    field: Rc<Field>,
    now: Cell<u32>,
}

impl Wired {
    fn send(&self, batch: &[KeyEvent]) {
        for &ev in batch {
            let swallowed = hook_key(
                &self.core,
                ev,
                Origin::Ours,
                self.now.get(),
                &*self.pc,
                &|b| self.send(b),
            );
            assert!(
                !swallowed,
                "our own event was swallowed by our hook: {ev:?}"
            );
            self.field.apply(ev);
        }
    }
}

enum Port {
    Typist(Typist),
    Core(Rc<Wired>),
}

pub struct Desk {
    port: Port,
    pub field: Rc<Field>,
    pub pc: Rc<Pc>,
    pub now: u32,
    /// What `Typist::key` answered to the last event (through the typist only; the default through the core).
    pub last: Reaction,
}

impl Desk {
    pub fn new(via: Via) -> Desk {
        Desk::with_guard(via, quiet_guard())
    }

    pub fn hostile(via: Via) -> Desk {
        Desk::with_guard(via, hostile_guard())
    }

    pub fn with_guard(via: Via, guard: &'static [u8]) -> Desk {
        let typist = Typist::new(Some(open_engine(guard)));
        let (pc, field) = (Rc::new(Pc::default()), Rc::new(Field::default()));
        let port = match via {
            Via::Typist => Port::Typist(typist),
            Via::Core => {
                let mut core = Core::new(typist);
                core.set_active(true, 0, &*pc);
                Port::Core(Rc::new(Wired {
                    core: RefCell::new(core),
                    pc: Rc::clone(&pc),
                    field: Rc::clone(&field),
                    now: Cell::new(0),
                }))
            }
        };
        Desk {
            port,
            field,
            pc,
            now: 0,
            last: Reaction::default(),
        }
    }

    /// Run `f` on the engine, as upstream's tests call `lib.kb_*` directly.
    pub fn engine<R>(&mut self, f: impl FnOnce(&mut Engine) -> R) -> R {
        match &mut self.port {
            Port::Typist(typist) => f(typist.engine_mut().expect("an engine")),
            Port::Core(wired) => f(wired
                .core
                .borrow_mut()
                .typist()
                .engine_mut()
                .expect("an engine")),
        }
    }

    /// Run `f` on the typist.
    pub fn with_typist<R>(&mut self, f: impl FnOnce(&mut Typist) -> R) -> R {
        match &mut self.port {
            Port::Typist(typist) => f(typist),
            Port::Core(wired) => f(wired.core.borrow_mut().typist()),
        }
    }

    /// The typing thread's decisions, when this desk goes through them.
    pub fn core(&self) -> &RefCell<Core> {
        match &self.port {
            Port::Core(wired) => &wired.core,
            Port::Typist(_) => panic!("this desk goes through the typist only"),
        }
    }

    pub fn showing(&mut self) -> bool {
        self.engine(|e| e.showing())
    }
    pub fn offering(&mut self) -> bool {
        self.engine(|e| e.offering())
    }
    pub fn holding(&mut self) -> bool {
        self.engine(|e| e.holding())
    }

    /// One key event from the user, as the hook sees it. True if the computer got it (it is in the field).
    pub fn event(&mut self, id: KeyId, down: bool) -> bool {
        self.deliver(physical(id, down), Origin::Physical)
    }

    /// One event of any origin; applied to the field only if the hook lets it through. True if it is in the field.
    pub fn deliver(&mut self, ev: KeyEvent, origin: Origin) -> bool {
        let id = ev.id;
        let before = self.field.log_len();
        match &mut self.port {
            Port::Typist(typist) => {
                let reaction = typist.key(ev, origin, self.now, &*self.pc);
                self.last = reaction.clone();
                for sent in reaction.send {
                    self.field.apply(sent);
                }
                if !reaction.swallow {
                    self.field.apply(ev);
                }
            }
            Port::Core(wired) => {
                wired.now.set(self.now);
                let swallowed = hook_key(&wired.core, ev, origin, self.now, &*self.pc, &|b| {
                    wired.send(b)
                });
                if !swallowed {
                    self.field.apply(ev);
                }
            }
        }
        // The computer's Windows state follows the key once the hook has let it through.
        if matches!(id.scan, 0x2A | 0x36 | 0x1D | 0x38 | 0x5B | 0x5C) {
            self.pc.hold(id, ev.down);
        }
        self.field
            .log()
            .get(before..)
            .is_some_and(|new| new.last() == Some(&ev))
    }

    pub fn press(&mut self, id: KeyId) -> bool {
        self.event(id, true)
    }
    pub fn release(&mut self, id: KeyId) {
        self.event(id, false);
    }

    /// Press and release at this moment (zero time held).
    pub fn tap(&mut self, id: KeyId) -> Verdict {
        let passed = self.press(id);
        self.release(id);
        if passed {
            Verdict::Pass
        } else {
            Verdict::Swallow
        }
    }

    /// `Desk.type`: a key at a time, `KEY_MS` apart. With `settle` the keyboard works between keys, else it only
    /// sees them.
    pub fn write(&mut self, text: &str, settle: bool) {
        for c in text.chars() {
            self.now += KEY_MS;
            let (id, shift) = key_for(c);
            if shift {
                self.press(LEFT_SHIFT);
            }
            self.tap(id);
            if shift {
                self.release(LEFT_SHIFT);
            }
            if settle {
                self.settle(0);
            }
        }
    }

    /// `Desk.settle`: finish what the keyboard is doing, wait `ms`, and let it finish again.
    pub fn settle(&mut self, ms: u32) {
        for wait in [0, ms] {
            self.now += wait;
            self.work(SETTLE_CALLS);
        }
    }

    /// `calls` calls of `ms_qmk_work` at the current time, each followed by what it typed landing.
    pub fn work(&mut self, calls: u32) {
        for _ in 0..calls {
            match &mut self.port {
                Port::Typist(typist) => {
                    for sent in typist.work(self.now, &*self.pc) {
                        self.field.apply(sent);
                    }
                }
                Port::Core(wired) => {
                    wired.now.set(self.now);
                    wired.core.borrow_mut().work(self.now, &*wired.pc);
                    flush(&wired.core, self.now, &*wired.pc, &|b| wired.send(b));
                }
            }
        }
    }

    /// `Desk.key`.
    pub fn key(&mut self, key: Named) -> Verdict {
        self.now += KEY_MS;
        match key {
            Named::Backspace => self.tap(BACKSPACE),
            Named::Tab => self.tap(TAB),
            Named::Enter => self.tap(ENTER),
            Named::Other => self.tap(LEFT),
            Named::EnterModified => {
                self.press(LEFT_CTRL);
                let verdict = self.tap(ENTER);
                self.release(LEFT_CTRL);
                verdict
            }
        }
    }

    pub fn text(&self) -> String {
        self.field.text()
    }
    pub fn selection(&self) -> usize {
        self.field.selection()
    }
    pub fn selected(&self) -> String {
        self.field.selected()
    }
}
