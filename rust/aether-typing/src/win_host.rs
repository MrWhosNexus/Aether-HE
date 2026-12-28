//! The typing thread: hook, message loop, work between keys. Task 3. The public signatures are the contract the app
//! (Task 8) uses.
//!
//! One thread owns the `Typist` and the hook, so the hook runs between two of the loop's steps, or inside `SendInput`,
//! which calls the hooks before it returns. The decisions are [`Core`], which makes no Windows call.

use std::{
    cell::{Cell, RefCell},
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    ptr,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    System::Threading::{GetCurrentThreadId, INFINITE},
    UI::{
        Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, VK_F13},
        WindowsAndMessaging::{
            MsgWaitForMultipleObjectsEx, PeekMessageW, PostThreadMessageW, MSG, MWMO_INPUTAVAILABLE,
            PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, WM_APP, WM_HOTKEY, WM_USER,
        },
    },
};

use crate::{
    output::MODIFIERS,
    win_focus::FocusWatch,
    win_hook::{self, Hook, WinComputer},
    win_send, Batch, Computer, Engine, FieldKind, Focus, KeyEvent, KeyId, LightPlan, Mode, Mods, Origin, Typist,
    TypingOptions, TOGGLE_KEY,
};

/// How long after a key or a command the core may still have work: it waits `KB_PAUSE_MS` (350) for a pause, then
/// works out a suggestion; the mode's flash ends after 600. After this the thread sleeps until something happens.
const SETTLE_MS: u32 = 2000;
/// How long the thread waits between bursts of work while settling. Windows may stretch it to its timer's 16 ms.
const TICK_MS: u32 = 5;
/// One burst: this many calls of `work` (one model step at most in each), or this long, whichever is first.
const BURST_CALLS: u32 = 256;
const BURST_TIME: Duration = Duration::from_millis(4);
/// The posted message that says a command is waiting.
const WM_WAKE: u32 = WM_APP;
/// The longest gap between two downs of a held toggle key that is still its auto-repeat.
const TOGGLE_REPEAT_GAP_MS: u32 = 1500;
/// The id of the one hotkey the thread registers (F13, while the hook is out).
const HOTKEY_ID: i32 = 0x4157;
/// How long the thread waits before looking again whether the toggle key has been let go (hotkey not yet registered).
const HOTKEY_RETRY_MS: u32 = 20;
/// Windows' longest key repeat delay is one second; after this a key still held has repeated.
const FIRST_REPEAT_MS: u32 = 1100;

/// What the app hears from the thread. Sent only when it changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    Mode(Mode),
    Lights(LightPlan),
    /// The toggle key was pressed (once per press), while the shortcut was armed.
    Toggle,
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
fn after(mut mods: Mods, event: KeyEvent) -> Mods {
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

enum Command {
    /// The sender hears when it is done, or is dropped with the thread.
    Active(bool, mpsc::Sender<()>),
    SetMode(Mode),
    SetOptions(TypingOptions),
    /// The shortcut is armed or not (the sender hears when it is in place, as for `Active`).
    Shortcut(bool, mpsc::Sender<()>),
    Cycle,
    Quit,
}

/// The typing thread. Dropping it removes the hook and ends the thread.
pub struct TypingThread {
    commands: mpsc::Sender<Command>,
    thread_id: u32,
    hooked: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl TypingThread {
    /// Start the thread, inactive (no hook). `open` makes the engine on that thread; `on_update` must not block.
    pub fn start(
        open: fn() -> Option<Engine>,
        on_update: Box<dyn Fn(Update) + Send>,
    ) -> io::Result<TypingThread> {
        let (commands, inbox) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let hooked = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&hooked);
        let join = std::thread::Builder::new()
            .name("aether-typing".into())
            .spawn(move || {
                run(open, &*on_update, inbox, ready, &flag);
                flag.store(false, Ordering::SeqCst);
            })?;
        let thread_id = started
            .recv()
            .map_err(|_| io::Error::other("the typing thread ended as it started"))?;
        Ok(TypingThread {
            commands,
            thread_id,
            hooked,
            join: Some(join),
        })
    }

    /// False if the thread has ended.
    fn command(&self, command: Command) -> bool {
        let sent = self.commands.send(command).is_ok();
        if sent {
            // SAFETY: a plain message; the thread had its queue before `start` returned.
            unsafe { PostThreadMessageW(self.thread_id, WM_WAKE, 0, 0) };
        }
        sent
    }

    fn on_it(&self) -> bool {
        // SAFETY: no arguments, cannot fail.
        unsafe { GetCurrentThreadId() == self.thread_id }
    }

    /// Put the hook in or take it out. Returns once done, so a game never starts with it in.
    pub fn set_active(&self, active: bool) {
        let (done, wait) = mpsc::channel();
        // From `on_update` there is no waiting for ourselves: it is done when `on_update` returns.
        if self.command(Command::Active(active, done)) && !self.on_it() {
            // An error means the thread ended, and the hook with it.
            let _ = wait.recv();
        }
    }

    /// Whether the hook is in: false after `set_active(true)` means Windows refused it, or the thread ended.
    pub fn is_active(&self) -> bool {
        self.hooked.load(Ordering::SeqCst)
            && !self.join.as_ref().is_some_and(JoinHandle::is_finished)
    }

    /// Choose a mode, as Fn + Space does (with its flash).
    pub fn set_mode(&self, mode: Mode) {
        self.command(Command::SetMode(mode));
    }

    pub fn cycle_mode(&self) {
        self.command(Command::Cycle);
    }

    /// Arm or disarm the shortcut: a press of the toggle key (F13, which the Fn patch makes the board send) is
    /// [`Update::Toggle`]. Armed with the hook out, the thread registers a hotkey for it; armed with the hook in, the
    /// hook takes the key. Returns once done, so a game never starts with the key registered.
    pub fn set_shortcut(&self, armed: bool) {
        let (done, wait) = mpsc::channel();
        if self.command(Command::Shortcut(armed, done)) && !self.on_it() {
            let _ = wait.recv();
        }
    }

    /// Change the options, between two key events. The lights they change reach `on_update` at once.
    pub fn set_options(&self, options: TypingOptions) {
        self.command(Command::SetOptions(options));
    }
}

impl Drop for TypingThread {
    fn drop(&mut self) {
        self.command(Command::Quit);
        if !self.on_it() {
            if let Some(join) = self.join.take() {
                // A panic on the thread has already taken the hook out.
                let _ = join.join();
            }
        }
    }
}

/// What `pump` found.
#[derive(Default)]
struct Pumped {
    /// A command was announced.
    woken: bool,
    /// Messages of the hotkey: each is a press of the toggle key the hook did not see.
    hotkeys: u32,
}

/// Handle every waiting message; Windows calls the hook from inside this.
fn pump() -> Pumped {
    let mut pumped = Pumped::default();
    // SAFETY: MSG is plain data, filled by PeekMessageW. The thread has no window, so there is nothing to dispatch.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            pumped.woken |= message.message == WM_WAKE;
            if message.message == WM_HOTKEY && message.wParam == HOTKEY_ID as usize {
                pumped.hotkeys += 1;
            }
        }
    }
    pumped
}

/// The Windows side of [`HotkeyPlan`]: the only place the hotkey is registered or let go.
fn apply_hotkey(plan: &mut HotkeyPlan, armed: bool, hook_in: bool, held: &dyn Fn() -> bool) {
    // Whether the key is held matters only while the registration is due.
    let key_down = armed && !hook_in && !plan.is_registered() && held();
    match plan.step(armed, hook_in, key_down) {
        HotkeyStep::Nothing => {}
        HotkeyStep::Register => {
            // SAFETY: no window (the message goes to this thread's queue); the id is ours alone.
            let ok = unsafe { RegisterHotKey(ptr::null_mut(), HOTKEY_ID, MOD_NOREPEAT, u32::from(VK_F13)) };
            if ok == 0 {
                plan.refused();
            }
        }
        HotkeyStep::Unregister => {
            // SAFETY: registered on this thread by `apply_hotkey`.
            unsafe { UnregisterHotKey(ptr::null_mut(), HOTKEY_ID) };
        }
    }
}

/// The thread. A panic anywhere in it unwinds through here and drops the hook, before `inbox` (an argument, so dropped
/// last) lets a waiting `set_active` go.
fn run(
    open: fn() -> Option<Engine>,
    on_update: &dyn Fn(Update),
    inbox: mpsc::Receiver<Command>,
    ready: mpsc::Sender<u32>,
    hooked: &AtomicBool,
) {
    // SAFETY: looking for a message is what gives the thread its queue, so that commands can be posted to it.
    let thread_id = unsafe {
        let mut message: MSG = std::mem::zeroed();
        PeekMessageW(&mut message, ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
        GetCurrentThreadId()
    };
    if ready.send(thread_id).is_err() {
        return;
    }

    let clock = Instant::now();
    let now = move || clock.elapsed().as_millis() as u32;
    let core = Rc::new(RefCell::new(Core::new(Typist::new(open()))));
    // The hook's handler panicked: it passes every key from then on, and the thread ends.
    let failed = Rc::new(Cell::new(false));
    let mut hook: Option<Hook> = None;
    // Running while the hook is in: without it every field is unknown and the typist acts nowhere.
    let mut watch: Option<FocusWatch> = None;
    let mut armed = false;
    let mut hotkey = HotkeyPlan::default();
    let held = {
        let core = Rc::clone(&core);
        move || core.borrow().toggle_held(now(), &WinComputer)
    };
    // Every press the hotkey took, as the core counts it (when the shortcut is armed).
    let take = |pumped: Pumped, core: &RefCell<Core>| {
        (0..pumped.hotkeys).for_each(|_| core.borrow_mut().hotkey());
        pumped.woken || pumped.hotkeys > 0
    };

    'thread: loop {
        take(pump(), &core);
        while let Ok(command) = inbox.try_recv() {
            match command {
                Command::Active(true, done) => {
                    if watch.is_none() {
                        watch = FocusWatch::start();
                    }
                    if hook.is_none() {
                        let (core, failed) = (Rc::clone(&core), Rc::clone(&failed));
                        hook = win_hook::install(Box::new(move |event, origin| {
                            if failed.get() {
                                return false;
                            }
                            catch_unwind(AssertUnwindSafe(|| {
                                hook_key(&core, event, origin, now(), &WinComputer, &win_send::send)
                            }))
                            .unwrap_or_else(|_| {
                                failed.set(true);
                                false
                            })
                        }))
                        .ok();
                    }
                    // The hotkey goes first: one press is never seen by both.
                    apply_hotkey(&mut hotkey, armed, true, &held);
                    core.borrow_mut()
                        .set_active(hook.is_some(), now(), &WinComputer);
                    hooked.store(hook.is_some(), Ordering::SeqCst);
                    if hook.is_none() {
                        watch = None;
                        apply_hotkey(&mut hotkey, armed, false, &held);
                    }
                    let _ = done.send(());
                }
                Command::Active(false, done) => {
                    hook = None;
                    watch = None;
                    hooked.store(false, Ordering::SeqCst);
                    core.borrow_mut().set_active(false, now(), &WinComputer);
                    apply_hotkey(&mut hotkey, armed, false, &held);
                    let _ = done.send(());
                }
                Command::Shortcut(on, done) => {
                    armed = on;
                    core.borrow_mut().set_shortcut(on);
                    apply_hotkey(&mut hotkey, armed, hook.is_some(), &held);
                    let _ = done.send(());
                }
                Command::SetMode(mode) => {
                    core.borrow_mut().set_mode(mode, now(), &WinComputer);
                }
                Command::SetOptions(options) => core.borrow_mut().set_options(options, now()),
                Command::Cycle => core.borrow_mut().cycle_mode(now(), &WinComputer),
                Command::Quit => break 'thread,
            }
            flush(&core, now(), &WinComputer, &win_send::send);
        }

        // A wake-up taken here is one the wait below would never see.
        let mut woken = false;
        if core.borrow().settling(now()) {
            let burst = Instant::now();
            for _ in 0..BURST_CALLS {
                // A key that is waiting goes first.
                woken = take(pump(), &core);
                if woken || failed.get() || burst.elapsed() >= BURST_TIME {
                    break;
                }
                core.borrow_mut().work(now(), &WinComputer);
                flush(&core, now(), &WinComputer, &win_send::send);
            }
        }

        // The borrow ends before `on_update` runs.
        let updates = core.borrow_mut().updates(now());
        updates.into_iter().for_each(on_update);

        if failed.get() {
            break;
        }
        // A toggle key still held when the hook came out: the hotkey waits for it to be let go.
        apply_hotkey(&mut hotkey, armed, hook.is_some(), &held);
        if !woken {
            let timeout = if core.borrow().settling(now()) {
                TICK_MS
            } else if hotkey.waiting(armed, hook.is_some()) {
                HOTKEY_RETRY_MS
            } else {
                INFINITE
            };
            // SAFETY: no handles, only the queue. It wakes for a posted command and for a hook call (a sent message).
            unsafe {
                MsgWaitForMultipleObjectsEx(
                    0,
                    ptr::null(),
                    timeout,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }
        }
    }
    // Windows would let go of it with the thread; this is for a thread that ends on its own terms.
    apply_hotkey(&mut hotkey, false, false, &held);
}
