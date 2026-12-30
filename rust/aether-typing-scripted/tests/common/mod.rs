//! What the tests share: a made-up computer, a text field that behaves like upstream's `keyboard/desk.c`, and a
//! `Desk`, the person typing into it with the Rust port (`Typist`, or `win_host::Core`) between them.
//!
//! Nothing here installs a hook, injects a key or calls a Win32 input function. Every key is a `KeyEvent` handed to
//! the port; what the port sends is applied to the field, in order, as a computer would receive it.
#![allow(dead_code)]
#![cfg(any(windows, target_os = "macos"))]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use aether_typing::host::{flush, hook_key, Core};
#[cfg(target_os = "macos")]
use aether_typing::{mac_keys, mac_send};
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

    /// An event that carries whether Shift is held itself, as a Mac's do, whatever the keys say.
    pub fn apply_flagged(&self, ev: KeyEvent, shift: bool) {
        let real = std::mem::take(&mut self.0.borrow_mut().held);
        if shift {
            self.0.borrow_mut().held.push(LEFT_SHIFT);
        }
        self.apply(ev);
        self.0.borrow_mut().held = real;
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
    /// The core as a Mac's event tap has it (`mac_send`): keys as key codes and flags, batches posted from the tap.
    #[cfg(target_os = "macos")]
    Tap,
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

/// `mac_send` and a made-up window server: events come to the tap one at a time, what the tap posts is on the computer
/// before the event it was handling, and a bell comes by when the test says so (`Desk::bells_wait`) or at once.
#[cfg(target_os = "macos")]
pub struct TapSide {
    core: RefCell<Core>,
    held: Rc<mac_send::Held>,
    pc: TapPc,
    bell: mac_send::Bell,
    /// Bells on their way.
    bells: Cell<u32>,
    wait: Cell<bool>,
    down: RefCell<Vec<KeyId>>,
    field: Rc<Field>,
}

/// The modifiers as the tap's events tell them; the focus from the test.
#[cfg(target_os = "macos")]
struct TapPc(Rc<mac_send::Held>, Rc<Pc>);

#[cfg(target_os = "macos")]
impl Computer for TapPc {
    fn mods(&self) -> Mods {
        self.0.mods()
    }
    fn caps_lock(&self) -> bool {
        self.0.caps_lock()
    }
    fn focus(&self) -> Focus {
        self.1.focus()
    }
}

#[cfg(target_os = "macos")]
impl TapSide {
    fn post(&self, stroke: mac_send::Stroke) {
        let mut mods = mac_keys::mods_of(stroke.flags);
        assert!(!mods.beyond_shift(), "the typist never makes a shortcut: {stroke:?}");
        let ev = KeyEvent { id: mac_keys::key_of(stroke.code), vk: 0, down: stroke.down };
        mods.right_shift = false;
        self.field.apply_flagged(ev, mods.left_shift);
    }

    /// One event of the keyboard's (or of other software). True if it is let through.
    fn event(&self, ev: KeyEvent, origin: Origin, now: u32) -> bool {
        use mac_send::Kind;
        let code = mac_keys::code_of(ev.id).expect("a Mac has the key");
        // What is held after this event.
        let after = Pc::default();
        after.mods.set(self.pc.1.mods.get());
        after.hold(ev.id, ev.down);
        let mods = after.mods.get();
        let changes = mods != self.pc.1.mods.get();
        let mut flags = mac_keys::flags_of(mods, ev.id);
        if self.pc.1.caps.get() {
            flags |= mac_keys::CAPS;
        }
        let kind = match (changes || ev.id == CAPS_LOCK, ev.down) {
            // A Mac does not tell of Caps Lock coming up.
            _ if ev.id == CAPS_LOCK && !ev.down => return true,
            (true, _) => Kind::Flags,
            (_, true) => Kind::Down,
            (_, false) => Kind::Up,
        };
        let mut down = self.down.borrow_mut();
        let repeat = ev.down && down.contains(&ev.id);
        down.retain(|key| *key != ev.id);
        if ev.down {
            down.push(ev.id);
        }
        let got = mac_send::Tapped { kind, code, flags, repeat, origin };
        self.with_out(|out| mac_send::tapped(&self.core, &self.held, &got, now, &self.pc, out))
    }

    /// In time, always; where the focus goes is the test's business.
    fn with_out<R>(&self, f: impl FnOnce(&mac_send::Out) -> R) -> R {
        f(&mac_send::Out { wait: &|| mac_send::Wait::Waiting, post: &|stroke| self.post(stroke), moves: &|| {} })
    }

    /// After every step that can queue something, as the thread does.
    fn ring(&self, now: u32) {
        let pending = self.core.borrow().has_output();
        match self.bell.step(pending, now) {
            mac_send::BellStep::Nothing => {}
            mac_send::BellStep::Ring => self.bells.set(self.bells.get() + 1),
            mac_send::BellStep::Lost => self.core.borrow_mut().lost_track(now, &self.pc),
        }
        if !self.wait.get() {
            self.bells_come(now);
        }
    }

    fn bells_come(&self, now: u32) {
        for _ in 0..self.bells.take() {
            self.with_out(|out| mac_send::bell_came(&self.core, now, &self.pc, out));
        }
    }
}

enum Port {
    Typist(Typist),
    Core(Rc<Wired>),
    #[cfg(target_os = "macos")]
    Tap(TapSide),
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
            #[cfg(target_os = "macos")]
            Via::Tap => {
                let held = Rc::new(mac_send::Held::default());
                let mut core = Core::new(typist);
                core.set_active(true, 0, &*pc);
                Port::Tap(TapSide {
                    core: RefCell::new(core),
                    pc: TapPc(Rc::clone(&held), Rc::clone(&pc)),
                    held,
                    bell: mac_send::Bell::default(),
                    bells: Cell::new(0),
                    wait: Cell::new(false),
                    down: RefCell::default(),
                    field: Rc::clone(&field),
                })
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
            #[cfg(target_os = "macos")]
            Port::Tap(tap) => f(tap.core.borrow_mut().typist().engine_mut().expect("an engine")),
        }
    }

    /// Run `f` on the typist.
    pub fn with_typist<R>(&mut self, f: impl FnOnce(&mut Typist) -> R) -> R {
        match &mut self.port {
            Port::Typist(typist) => f(typist),
            Port::Core(wired) => f(wired.core.borrow_mut().typist()),
            #[cfg(target_os = "macos")]
            Port::Tap(tap) => f(tap.core.borrow_mut().typist()),
        }
    }

    /// The typing thread's decisions, when this desk goes through them.
    pub fn core(&self) -> &RefCell<Core> {
        match &self.port {
            Port::Core(wired) => &wired.core,
            #[cfg(target_os = "macos")]
            Port::Tap(tap) => &tap.core,
            Port::Typist(_) => panic!("this desk goes through the typist only"),
        }
    }

    /// Bells stay on their way until `bells_come` (or a key of the user's comes first).
    #[cfg(target_os = "macos")]
    pub fn bells_wait(&self, wait: bool) {
        if let Port::Tap(tap) = &self.port {
            tap.wait.set(wait);
        }
    }
    #[cfg(target_os = "macos")]
    pub fn bells_come(&self) {
        if let Port::Tap(tap) = &self.port {
            tap.bells_come(self.now);
        }
    }
    /// A bell is on its way.
    #[cfg(target_os = "macos")]
    pub fn bells(&self) -> u32 {
        match &self.port {
            Port::Tap(tap) => tap.bells.get(),
            _ => 0,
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
            #[cfg(target_os = "macos")]
            Port::Tap(tap) => {
                if tap.event(ev, origin, self.now) {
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
                #[cfg(target_os = "macos")]
                Port::Tap(tap) => {
                    // As the thread: the last batch goes out before the next is made.
                    tap.ring(self.now);
                    if !tap.core.borrow().has_output() {
                        tap.core.borrow_mut().work(self.now, &tap.pc);
                        tap.ring(self.now);
                    }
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
