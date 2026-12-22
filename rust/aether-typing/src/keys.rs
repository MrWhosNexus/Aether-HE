//! The contract between the hook (what was pressed), the typist (what `ms_qmk.c` decides) and the injector
//! (what the computer receives). Plain data: no Windows calls.

/// A key by its position, which is what a QMK keycode is: the set-1 scan code and the extended (E0) flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyId {
    pub scan: u16,
    pub extended: bool,
}

impl KeyId {
    pub const fn new(scan: u16, extended: bool) -> Self {
        Self { scan, extended }
    }
}

/// One key going down or up, as the computer would receive it from a keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub id: KeyId,
    /// The virtual-key code Windows gave the event; 0 for events the typist makes itself (sent by scan code).
    pub vk: u16,
    pub down: bool,
}

/// Where an event the hook saw came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Physical,
    /// Injected by other software: the keyboard never sees it.
    Injected,
    /// Our own.
    Ours,
}

/// Modifier keys held down.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Mods {
    pub left_shift: bool,
    pub right_shift: bool,
    pub left_ctrl: bool,
    pub right_ctrl: bool,
    pub left_alt: bool,
    pub right_alt: bool,
    pub left_gui: bool,
    pub right_gui: bool,
}

impl Mods {
    pub fn shift(&self) -> bool {
        self.left_shift || self.right_shift
    }

    /// Ctrl, Alt or the Windows key: QMK's `mods & ~MOD_MASK_SHIFT`.
    pub fn beyond_shift(&self) -> bool {
        self.left_ctrl
            || self.right_ctrl
            || self.left_alt
            || self.right_alt
            || self.left_gui
            || self.right_gui
    }
}

/// What the keyboard knows for itself and the app has to ask the computer.
pub trait Computer {
    /// Modifiers held, not counting the key being handled: QMK's `get_mods()` in `process_record_user`.
    fn mods(&self) -> Mods;
    fn caps_lock(&self) -> bool;
    /// Whether the toggle key (F13) is physically down right now. Asked once, when the hook goes in, so that a press
    /// the hotkey already took cannot toggle a second time through the hook as it repeats. No keyboard sends it
    /// without the app's Fn patch, so the default is "not down".
    fn toggle_down(&self) -> bool {
        false
    }
    /// Where the keys go now. Asked before every key the typist could hear and before the work between keys, so it
    /// must be quick and never block: the hook calls it. The default is one plain text field that never moves.
    fn focus(&self) -> Focus {
        Focus::default()
    }
}

/// Which field has the keyboard focus. Only equality matters: any change means the keys now go somewhere else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FieldId {
    /// Counts the focus events seen (fields inside one window, as a browser's, differ only in this).
    pub moved: u64,
    /// The foreground window.
    pub window: usize,
    /// The window with the keyboard focus.
    pub control: usize,
}

/// What kind of field it is, as far as the typist may act in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FieldKind {
    /// A field the typist may follow and type into.
    #[default]
    Text,
    /// A password field: keys pass untouched and the typist hears none of them.
    Password,
    /// Not known yet, or the lookup failed: treated as a password field.
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Focus {
    pub field: FieldId,
    pub kind: FieldKind,
}

/// Events to send, in order, in one uninterruptible call.
pub type Batch = Vec<KeyEvent>;

/// What to do about one event.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Reaction {
    /// Keep the event from the computer.
    pub swallow: bool,
    /// Send these (the event itself among them, last, when it must land after what the keyboard types).
    pub send: Batch,
}

/// A key `ms_qmk_light` colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Led {
    /// 0 is A.
    Letter(u8),
    Space,
    Tab,
    Enter,
}

/// The keys the typist colours; every key not named keeps the user's lighting.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct LightPlan(pub std::collections::BTreeMap<Led, [u8; 3]>);
