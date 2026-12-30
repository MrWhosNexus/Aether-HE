//! The typing thread's decisions, the same on every computer: what to do with each key the hook saw, what to send and
//! when, and which of the hook and the hotkey has the toggle key. No system call here: `win_host` and `mac_host` own
//! the threads that act on it.

use std::{cell::RefCell, ptr, sync::mpsc, time::Duration};

use crate::{
    output::MODIFIERS, Batch, Computer, Engine, FieldKind, Focus, KeyEvent, KeyId, LightPlan, Mode, Mods, Origin,
    Typist, TypingOptions, TOGGLE_KEY,
};

/// How long after a key or a command the core may still have work: it waits `KB_PAUSE_MS` (350) for a pause, then
/// works out a suggestion; the mode's flash ends after 600. After this the thread sleeps until something happens.
const SETTLE_MS: u32 = 2000;
/// How long the thread waits between bursts of work while settling. Windows may stretch it to its timer's 16 ms.
pub(crate) const TICK_MS: u32 = 5;
/// One burst: this many calls of `work` (one model step at most in each), or this long, whichever is first.
pub(crate) const BURST_CALLS: u32 = 256;
pub(crate) const BURST_TIME: Duration = Duration::from_millis(4);
/// The longest gap between two downs of a held toggle key that is still its auto-repeat.
const TOGGLE_REPEAT_GAP_MS: u32 = 1500;
/// How long the thread waits before looking again whether the toggle key has been let go (hotkey not yet registered).
pub(crate) const HOTKEY_RETRY_MS: u32 = 20;
/// Windows' longest key repeat delay is one second; after this a key still held has repeated.
const FIRST_REPEAT_MS: u32 = 1100;

/// What the app hears from the thread. Sent only when it changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    Mode(Mode),
    Lights(LightPlan),
    /// The toggle key was pressed (once per press), while the shortcut was armed.
    Toggle,
    /// The hook came out without being asked (macOS: the permission it needs was withdrawn).
    HookLost,
}

/// The thread's decisions. What it wants typed it queues; [`flush`] sends it.
pub struct Core {
    typist: Typist,
    active: bool,
    outbox: Batch,
    /// A [`flush`] is sending, further up the stack.
    sending: bool,
    /// The user's modifiers as of the batch being sent: what Windows reports meanwhile is the batch's own, half done.
    mods: Mods,
    /// When the last key or command came.
    last_activity: Option<u32>,
    told_mode: Option<Mode>,
    told_lights: LightPlan,
    /// The app has armed the shortcut: a press of the toggle key is [`Update::Toggle`].
    shortcut: bool,
    /// The toggle key is down (its press was taken, so its repeats and its release are too).
    toggle_down: bool,
    /// When its last down came, repeats included.
    toggle_seen: u32,
    /// The hook came out with the toggle key down: when its last down came.
    left_held: Option<u32>,
    /// Presses (and hotkey messages) not yet reported by `updates`.
    toggles: u32,
    /// Where the keys went when last asked (from the hook going in); `None` while the hook is out.
    here: Option<Focus>,
}

/// The computer, but with the modifiers from before the send while there is one.
struct View<'a> {
    mods: Option<Mods>,
    pc: &'a dyn Computer,
}

impl Computer for View<'_> {
    fn mods(&self) -> Mods {
        self.mods.unwrap_or_else(|| self.pc.mods())
    }
    fn caps_lock(&self) -> bool {
        self.pc.caps_lock()
    }
    fn toggle_down(&self) -> bool {
        self.pc.toggle_down()
    }
}

/// `mods` after `event` has reached the computer.
pub(crate) fn after(mut mods: Mods, event: KeyEvent) -> Mods {
    for (id, flag) in MODIFIERS {
        // Windows reports the right Shift as extended on some keyboards and not on others.
        if id == event.id || (id.scan == 0x36 && event.id.scan == 0x36) {
            *flag(&mut mods) = event.down;
        }
    }
    mods
}

impl Core {
    /// Inactive, as the thread starts.
    pub fn new(typist: Typist) -> Self {
        Self {
            typist,
            active: false,
            outbox: Batch::new(),
            sending: false,
            mods: Mods::default(),
            last_activity: None,
            told_mode: None,
            told_lights: LightPlan::default(),
            shortcut: false,
            toggle_down: false,
            toggle_seen: 0,
            left_held: None,
            toggles: 0,
            here: None,
        }
    }

    pub fn typist(&mut self) -> &mut Typist {
        &mut self.typist
    }

    fn view<'a>(&self, pc: &'a dyn Computer) -> View<'a> {
        View {
            mods: self.sending.then_some(self.mods),
            pc,
        }
    }

    /// The hook went in, or came out. Coming out forgets the line and types nothing.
    pub fn set_active(&mut self, active: bool, now: u32, pc: &dyn Computer) {
        // The field the hook goes in over is where the typist starts; with the hook out it is nowhere.
        self.here = active.then(|| pc.focus());
        if self.active && !active {
            self.typist.reset_keys(now);
            // Whatever forgetting the line queued stays off the screen.
            let _ = self.typist.drain(pc);
            self.outbox.clear();
            self.last_activity = None;
        }
        if !self.active && active {
            // The hook went in with the toggle key possibly still held, the press that switched this on (taken by the
            // hotkey, which the hook never saw): its repeats are not a new press, and nothing may toggle twice.
            self.toggle_down = pc.toggle_down();
            self.toggle_seen = now;
            self.left_held = None;
        }
        if self.active && !active && self.toggle_down {
            self.left_held = Some(self.toggle_seen);
        }
        if !active {
            self.toggle_down = false;
        }
        self.active = active;
    }

    /// Whether the toggle key may still be held, asked before the hotkey is registered. The hook kept its press from
    /// the computer, so the computer says it is up until a repeat gets past the taken-out hook: a key that was down
    /// then counts as held until the longest repeat delay has passed.
    pub fn toggle_held(&self, now: u32, pc: &dyn Computer) -> bool {
        pc.toggle_down() || self.left_held.is_some_and(|at| now.wrapping_sub(at) < FIRST_REPEAT_MS)
    }

    /// Something is queued and not sent yet. Only where sending cannot be done at once (macOS).
    #[cfg(target_os = "macos")]
    pub fn has_output(&self) -> bool {
        !self.outbox.is_empty()
    }

    /// The computer says the down about to come is the auto-repeat of a held key. A Mac can wait longer before the
    /// first repeat (over 1.8 s) than the gap that tells a repeat from a press, and a held Enter must not count as the
    /// second Enter that sends a message anyway.
    ///
    /// False if the typist does not know the key as held: its press went by unheard, or was forgotten since.
    #[cfg(target_os = "macos")]
    pub fn repeating(&mut self, key: KeyId, now: u32) -> bool {
        let heard = self.typist.down.contains(&key);
        if key == TOGGLE_KEY {
            self.toggle_seen = now;
        } else if self.typist.last_key == Some(key) && heard {
            self.typist.last_seen = now;
        }
        heard
    }

    /// Keys may have gone by unseen, or what was queued never went out: the line on screen is no longer the one the
    /// typist knows. Forget it, and type nothing.
    #[cfg(target_os = "macos")]
    pub fn lost_track(&mut self, now: u32, pc: &dyn Computer) {
        self.typist.reset_keys(now);
        let _ = self.typist.drain(pc);
        self.outbox.clear();
        self.toggle_down = false;
    }

    /// The app arms or disarms the shortcut (the toggle key). Disarmed, presses already counted are dropped.
    pub fn set_shortcut(&mut self, armed: bool) {
        self.shortcut = armed;
        if !armed {
            self.toggles = 0;
        }
    }

    /// The toggle key was pressed where the hook did not see it (the hotkey, while the hook is out): one toggle, if the
    /// shortcut is armed.
    pub fn hotkey(&mut self) {
        if self.shortcut {
            self.toggles += 1;
        }
    }

    /// F13 through the hook: one toggle per press, none for its repeats; the press, its repeats and its release never
    /// reach the computer or the typist (the typist keeps its upstream cycle of the modes, which nothing here reaches).
    /// While the shortcut is not armed the key is still kept from the computer, as upstream keeps its toggle key, and
    /// does nothing.
    fn toggle_key(&mut self, event: KeyEvent, now: u32) {
        if event.down {
            // Windows repeats a held key at least every half second after its first second: a down much later than
            // the last is a press, whose release the hook never saw (a locked screen, an elevated window).
            let repeat = self.toggle_down && now.wrapping_sub(self.toggle_seen) <= TOGGLE_REPEAT_GAP_MS;
            self.toggle_seen = now;
            if !repeat {
                self.toggle_down = true;
                self.hotkey();
            }
        } else {
            self.toggle_down = false;
        }
    }

    /// Whether the typist may act where the keys go now. When that changed since the last call (another window,
    /// another control, another field inside one window, or the kind of field became known), everything typed so far
    /// is forgotten first, the line and the message, and nothing is typed. Only a plain text field is acted in: in a
    /// password field, or one not known yet, the typist hears nothing.
    fn may_act(&mut self, now: u32, pc: &dyn Computer) -> bool {
        let focus = pc.focus();
        if self.here != Some(focus) {
            self.here = Some(focus);
            self.typist.reset_keys(now);
            // Whatever forgetting queued stays off the screen.
            let _ = self.typist.drain(pc);
            // Queued behind a batch being sent: what the typist made for the old field never reaches the new one
            // (`vk == 0`: whole batches, each of which lets go of and presses again the modifiers it needed, so none
            // is left changed). The user's own keys still go, in order.
            self.outbox.retain(|event| event.vk != 0);
        }
        focus.kind == FieldKind::Text
    }

    /// One key the hook saw. True keeps it from the computer.
    ///
    /// A key of the user's that comes while a batch is being sent is always kept, and queued behind that batch with
    /// whatever the typist wants typed for it: passed on now, it could land in the middle of the batch. What other
    /// software injects meanwhile is left as it is: sent again, it would not arrive as it was made.
    ///
    /// Where the typist may not act (see `may_act`) a key goes as it came, and the typist never hears of it.
    pub fn on_key(&mut self, event: KeyEvent, origin: Origin, now: u32, pc: &dyn Computer) -> bool {
        if origin == Origin::Physical && event.id == TOGGLE_KEY {
            self.toggle_key(event, now);
            return true;
        }
        if origin == Origin::Physical && !self.may_act(now, pc) {
            if self.sending {
                self.mods = after(self.mods, event);
                self.outbox.push(event);
                return true;
            }
            return false;
        }
        let view = self.view(pc);
        let reaction = self.typist.key(event, origin, now, &view);
        self.last_activity = Some(now);
        if self.sending && origin == Origin::Physical {
            self.mods = after(self.mods, event);
            self.outbox.extend(reaction.send);
            if !reaction.swallow {
                self.outbox.push(event);
            }
            return true;
        }
        if !reaction.send.is_empty() {
            self.mods = after(view.mods(), event);
            self.outbox.extend(reaction.send);
        }
        reaction.swallow
    }

    /// One `ms_qmk_work`.
    pub fn work(&mut self, now: u32, pc: &dyn Computer) {
        if self.active && self.may_act(now, pc) {
            let view = self.view(pc);
            let batch = self.typist.work(now, &view);
            self.queue(batch, pc);
        }
    }

    /// Fn + Space, from the app.
    pub fn cycle_mode(&mut self, now: u32, pc: &dyn Computer) {
        let acting = self.acting(now, pc);
        let view = self.view(pc);
        let batch = self.typist.toggle(now, &view);
        self.commanded(acting, batch, now, pc);
    }

    pub fn set_mode(&mut self, mode: Mode, now: u32, pc: &dyn Computer) {
        let acting = self.acting(now, pc);
        let view = self.view(pc);
        let batch = self.typist.choose_mode(mode, now, &view);
        self.commanded(acting, batch, now, pc);
    }

    /// The hook is in and the typist may act where the keys go (asked before a command makes its batch, so that a
    /// move of the focus is noticed, and the old field forgotten, before anything is made for it).
    fn acting(&mut self, now: u32, pc: &dyn Computer) -> bool {
        self.active && self.may_act(now, pc)
    }

    /// Switch the lights and the Enter guard on or off. Applies from the next key; the next `updates` announces the
    /// lights it changes.
    pub fn set_options(&mut self, options: TypingOptions, now: u32) {
        self.typist.set_options(options);
        self.last_activity = Some(now);
    }

    fn commanded(&mut self, acting: bool, batch: Batch, now: u32, pc: &dyn Computer) {
        self.last_activity = Some(now);
        // With the hook out, or in a field the typist may not act in, nothing is typed.
        if acting {
            self.queue(batch, pc);
        }
    }

    fn queue(&mut self, batch: Batch, pc: &dyn Computer) {
        if batch.is_empty() {
            return;
        }
        if !self.sending {
            self.mods = pc.mods();
        }
        self.outbox.extend(batch);
    }

    /// Whether there may still be work for the core: tick while this holds, sleep otherwise.
    pub fn settling(&self, now: u32) -> bool {
        self.active
            && self
                .last_activity
                .is_some_and(|at| now.wrapping_sub(at) < SETTLE_MS)
    }

    /// What changed since the last call.
    pub fn updates(&mut self, now: u32) -> Vec<Update> {
        let mut updates = Vec::new();
        let mode = self.typist.engine().map_or(Mode::Off, Engine::mode);
        if self.told_mode != Some(mode) {
            self.told_mode = Some(mode);
            updates.push(Update::Mode(mode));
        }
        let lights = if self.active {
            self.typist.lights(now)
        } else {
            LightPlan::default()
        };
        if self.told_lights != lights {
            self.told_lights = lights.clone();
            updates.push(Update::Lights(lights));
        }
        updates.extend((0..std::mem::take(&mut self.toggles)).map(|_| Update::Toggle));
        updates
    }
}

/// Send what the core has queued, leaving the core free meanwhile: `send` calls the hook back before it returns. What
/// those keys queue goes out next, in order, by this same call; a call made from inside `send` does nothing. Before
/// each batch it asks again where the focus is: a move noticed then drops what the typist made for the old field.
pub fn flush(core: &RefCell<Core>, now: u32, pc: &dyn Computer, send: &dyn Fn(&[KeyEvent])) {
    {
        let mut core = core.borrow_mut();
        if core.sending || core.outbox.is_empty() {
            return;
        }
        core.sending = true;
    }
    loop {
        let mut batch = {
            let mut core = core.borrow_mut();
            if core.active {
                core.may_act(now, pc);
            }
            std::mem::take(&mut core.outbox)
        };
        if batch.is_empty() {
            break;
        }
        send(&batch);
        // The batch spells out what was suggested, fixed or typed meanwhile.
        for event in &mut batch {
            // SAFETY: a live, exclusive reference; `KeyEvent` has no destructor.
            unsafe {
                ptr::write_volatile(
                    event,
                    KeyEvent {
                        id: KeyId::new(0, false),
                        vk: 0,
                        down: false,
                    },
                )
            };
        }
    }
    core.borrow_mut().sending = false;
}

/// The hook's whole handler: decide, then send. True keeps the key from the computer.
pub fn hook_key(
    core: &RefCell<Core>,
    event: KeyEvent,
    origin: Origin,
    now: u32,
    pc: &dyn Computer,
    send: &dyn Fn(&[KeyEvent]),
) -> bool {
    let swallow = core.borrow_mut().on_key(event, origin, now, pc);
    flush(core, now, pc, send);
    swallow
}

/// What the thread should do about its one hotkey (F13), given what it knows now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyStep {
    Nothing,
    Register,
    Unregister,
}

/// When the hotkey is registered: the shortcut is armed, the hook is out and the toggle key is not held. No Windows
/// call here; the thread does what `step` says.
///
/// Both ways in to the toggle never overlap: the hook is out whenever the hotkey is in, and the hotkey is taken out
/// before the hook goes in, so one press is seen by one of them. A key that is held when the hook comes out is not
/// registered until it is let go (Windows would take its next repeat as a press), and one held when the hook goes in
/// is [`Core::set_active`]'s business.
#[derive(Debug, Default)]
pub struct HotkeyPlan {
    registered: bool,
    /// Windows refused the registration (another program has F13): not tried again until the situation changes.
    refused: bool,
}

impl HotkeyPlan {
    pub fn step(&mut self, armed: bool, hook_in: bool, key_down: bool) -> HotkeyStep {
        if self.registered {
            if !armed || hook_in {
                self.registered = false;
                return HotkeyStep::Unregister;
            }
            return HotkeyStep::Nothing;
        }
        if !armed || hook_in {
            self.refused = false;
            return HotkeyStep::Nothing;
        }
        if self.refused || key_down {
            return HotkeyStep::Nothing;
        }
        self.registered = true;
        HotkeyStep::Register
    }

    /// `step` said `Register` and Windows refused.
    pub fn refused(&mut self) {
        self.registered = false;
        self.refused = true;
    }

    /// Registration is waiting for the toggle key to be let go: the thread looks again soon.
    pub fn waiting(&self, armed: bool, hook_in: bool) -> bool {
        armed && !hook_in && !self.registered && !self.refused
    }

    pub fn is_registered(&self) -> bool {
        self.registered
    }
}

/// What the app asks of the typing thread.
pub(crate) enum Command {
    /// The sender hears when it is done, or is dropped with the thread.
    Active(bool, mpsc::Sender<()>),
    SetMode(Mode),
    SetOptions(TypingOptions),
    /// The shortcut is armed or not (the sender hears when it is in place, as for `Active`).
    Shortcut(bool, mpsc::Sender<()>),
    Cycle,
    Quit,
}
