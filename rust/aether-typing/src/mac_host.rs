//! The typing thread on macOS: the event tap, a run loop, work between keys. The same API as `win_host::TypingThread`.
//!
//! One thread owns the `Typist` and the tap, so the tap runs between two of the loop's steps, from inside the run
//! loop. The decisions are [`Core`](crate::host::Core) and [`mac_send`](crate::mac_send), which make no system call.
//!
//! The tap needs the user's permission (System Settings > Privacy & Security > Accessibility). This thread never asks
//! for it: without it `set_active` leaves the tap out, and [`ask_permission`] is for the app to call when the user
//! turned writing mode on. If it is withdrawn while the tap is in, the tap comes out within [`TRUST_CHECK`] and the
//! app hears [`Update::HookLost`].

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    io,
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{JoinHandle, ThreadId},
    time::{Duration, Instant},
};

use crate::{
    host::{Command, Core, HotkeyPlan, HotkeyStep, Update, BURST_CALLS, BURST_TIME, HOTKEY_RETRY_MS, TICK_MS},
    mac_focus::{self, FocusWatch, Source},
    mac_hook::{Ahead, Got, Tap},
    mac_main,
    mac_send::{bell_came, tapped, Bell, BellStep, Held, Out},
    mac_sys::*,
    Computer, Engine, Focus, Mode, Mods, Typist, TypingOptions,
};

/// How often the thread looks whether it still has the permission, while the tap is in. A tap whose program lost it can
/// hold up the whole keyboard, so this is short.
const TRUST_CHECK: Duration = Duration::from_millis(250);
/// "Until something happens": the longest the run loop is asked to wait.
const FOREVER: Duration = Duration::from_secs(1 << 24);

/// Whether the user has given the permission the tap needs. Never asks them.
pub fn has_permission() -> bool {
    trusted()
}

/// Have macOS ask the user for the permission (its own message, with a button that opens System Settings). Returns
/// without waiting for them. Call it only for something the user has just done.
pub fn ask_permission() {
    // SAFETY: a dictionary of one constant key and value, both live as long as the program.
    unsafe {
        let options = Owned::new(CFDictionaryCreate(
            std::ptr::null(),
            &kAXTrustedCheckOptionPrompt,
            &kCFBooleanTrue,
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        ));
        if let Some(options) = options {
            AXIsProcessTrustedWithOptions(options.get());
        }
    }
}

/// How anything reaches the thread. The source is gone (`None`) once the thread has ended.
#[derive(Clone)]
struct Line {
    commands: mpsc::Sender<Order>,
    wake: Arc<Mutex<Option<Source>>>,
}

enum Order {
    App(Command),
    /// The hotkey was pressed: a press of the toggle key the tap did not see.
    Hotkey,
}

impl Line {
    /// False if the thread has ended.
    fn send(&self, order: Order) -> bool {
        let sent = self.commands.send(order).is_ok();
        if let Some(wake) = &*self.wake.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) {
            wake.signal();
        }
        sent
    }
}

/// The typing thread. Dropping it removes the tap and ends the thread.
pub struct TypingThread {
    line: Line,
    thread: ThreadId,
    hooked: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl TypingThread {
    /// Start the thread, inactive (no tap). `open` makes the engine on that thread; `on_update` must not block.
    pub fn start(
        open: fn() -> Option<Engine>,
        on_update: Box<dyn Fn(Update) + Send>,
    ) -> io::Result<TypingThread> {
        let (commands, inbox) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let line = Line { commands, wake: Arc::default() };
        let hooked = Arc::new(AtomicBool::new(false));
        let (flag, theirs) = (Arc::clone(&hooked), line.clone());
        let join = std::thread::Builder::new().name("aether-typing".into()).spawn(move || {
            // Dropped last, whichever way the thread ends: no signal may reach a source whose thread is gone.
            struct End<'a>(&'a Line, &'a AtomicBool);
            impl Drop for End<'_> {
                fn drop(&mut self) {
                    self.1.store(false, Ordering::SeqCst);
                    mac_main::on_press(None);
                    *self.0.wake.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                }
            }
            let _end = End(&theirs, &flag);
            run(open, &*on_update, inbox, ready, &flag, &theirs);
        })?;
        started.recv().map_err(|_| io::Error::other("the typing thread ended as it started"))?;
        Ok(TypingThread { line, thread: join.thread().id(), hooked, join: Some(join) })
    }

    fn command(&self, command: Command) -> bool {
        self.line.send(Order::App(command))
    }

    fn on_it(&self) -> bool {
        std::thread::current().id() == self.thread
    }

    /// Put the tap in or take it out. Returns once done, so a game never starts with it in.
    pub fn set_active(&self, active: bool) {
        let (done, wait) = mpsc::channel();
        // From `on_update` there is no waiting for ourselves: it is done when `on_update` returns.
        if self.command(Command::Active(active, done)) && !self.on_it() {
            // An error means the thread ended, and the tap with it.
            let _ = wait.recv();
        }
        mac_main::settle_now();
    }

    /// Whether the tap is in: false after `set_active(true)` means macOS refused it (see [`has_permission`]), or the
    /// thread ended.
    pub fn is_active(&self) -> bool {
        self.hooked.load(Ordering::SeqCst) && !self.join.as_ref().is_some_and(JoinHandle::is_finished)
    }

    /// Choose a mode, as Fn + Space does (with its flash).
    pub fn set_mode(&self, mode: Mode) {
        self.command(Command::SetMode(mode));
    }

    pub fn cycle_mode(&self) {
        self.command(Command::Cycle);
    }

    /// Arm or disarm the shortcut: a press of the toggle key (F13, which the Fn patch makes the board send) is
    /// [`Update::Toggle`]. Armed with the tap out, a hotkey takes it, so no key is seen while writing mode is off; armed
    /// with the tap in, the tap does. Once this returns a disarmed shortcut does nothing; the hotkey itself is the main
    /// thread's, and is let go when that gets to it (at once, if this is called there).
    pub fn set_shortcut(&self, armed: bool) {
        let (done, wait) = mpsc::channel();
        if self.command(Command::Shortcut(armed, done)) && !self.on_it() {
            let _ = wait.recv();
        }
        mac_main::settle_now();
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
                // A panic on the thread has already taken the tap out.
                let _ = join.join();
            }
        }
        mac_main::settle_now();
    }
}

/// The computer as the tap's events and the focus watcher show it.
///
/// Whether the toggle key is held is not asked (`toggle_down` stays "no"): a Mac marks the repeats of a held key, and
/// `mac_send::tapped` never counts one as a press.
struct MacComputer(Rc<Held>);

impl Computer for MacComputer {
    fn mods(&self) -> Mods {
        self.0.mods()
    }
    fn caps_lock(&self) -> bool {
        self.0.caps_lock()
    }
    fn focus(&self) -> Focus {
        mac_focus::current()
    }
}

/// What the tap's handler and the loop share. Both are on the typing thread, and the handler runs only from inside the
/// run loop, when the loop has nothing borrowed.
struct Shared {
    core: RefCell<Core>,
    held: Rc<Held>,
    pc: MacComputer,
    bell: Bell,
    clock: Instant,
    /// The handler panicked: it passes every key from then on, and the thread ends.
    failed: Cell<bool>,
}

impl Shared {
    fn now(&self) -> u32 {
        self.clock.elapsed().as_millis() as u32
    }

    /// True lets the event through.
    fn on_event(&self, got: &Got, ahead: &Ahead) -> bool {
        let now = self.now();
        let out = Out { wait: &|| ahead.wait(), post: &|stroke| ahead.post(stroke), moves: &mac_focus::key_moves };
        match got {
            Got::Key(key) => tapped(&self.core, &self.held, key, now, &self.pc, &out),
            Got::Bell => {
                bell_came(&self.core, now, &self.pc, &out);
                false
            }
            Got::Disabled => {
                self.core.borrow_mut().lost_track(now, &self.pc);
                self.held.forget_kept();
                // A Tab may have been among them.
                mac_focus::key_moves();
                true
            }
            Got::Click => true,
        }
    }

    /// Ring for what is queued, or give it up. After every step that can queue something.
    fn ring(&self, hook: Option<&Hook>) {
        let now = self.now();
        let pending = self.core.borrow().has_output();
        match self.bell.step(pending, now) {
            BellStep::Nothing => {}
            BellStep::Ring => {
                if let Some(hook) = hook {
                    hook.tap.maker().ring(self.held.flags());
                }
            }
            BellStep::Lost => self.core.borrow_mut().lost_track(now, &self.pc),
        }
    }
}

/// Run what the run loop has waiting, for up to `wait`, or until one thing was handled. macOS calls the tap's handler
/// from inside this. True if something was handled.
fn turn(wait: Duration) -> bool {
    // SAFETY: this thread's run loop.
    unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, wait.as_secs_f64(), 1) == kCFRunLoopRunHandledSource }
}

/// Handle everything waiting. True if an order was announced.
fn pump(woken: &Cell<bool>) -> bool {
    while turn(Duration::ZERO) {}
    woken.replace(false)
}

extern "C" fn on_wake(woken: *mut c_void) {
    // SAFETY: `run`'s `woken`, which outlives the source; both are this thread's.
    unsafe { &*woken.cast::<Cell<bool>>() }.set(true);
}

/// Says what the hotkey should be; `mac_main` makes it so.
fn apply_hotkey(plan: &mut HotkeyPlan, armed: bool, tap_in: bool, held: &dyn Fn() -> bool) {
    let key_down = armed && !tap_in && !plan.is_registered() && held();
    match plan.step(armed, tap_in, key_down) {
        HotkeyStep::Nothing => {}
        HotkeyStep::Register => mac_main::set_hotkey(true),
        HotkeyStep::Unregister => mac_main::set_hotkey(false),
    }
}

/// Lets go of the hotkey however the thread ends.
struct Hotkey(HotkeyPlan);

impl Drop for Hotkey {
    fn drop(&mut self) {
        apply_hotkey(&mut self.0, false, false, &|| false);
    }
}

/// The tap and what runs beside it. The tap goes first.
struct Hook {
    tap: Tap,
    /// `None` if it could not start: every field is then unknown and the typist acts nowhere.
    _watch: Option<FocusWatch>,
}

/// The thread. A panic anywhere in it unwinds through here and drops the tap, before `inbox` (an argument, so dropped
/// last) lets a waiting `set_active` go.
fn run(
    open: fn() -> Option<Engine>,
    on_update: &dyn Fn(Update),
    inbox: mpsc::Receiver<Order>,
    ready: mpsc::Sender<()>,
    hooked: &AtomicBool,
    line: &Line,
) {
    // Leaked on purpose (one byte): the source points at it, and is let go only after this function has returned.
    let woken: &'static Cell<bool> = Box::leak(Box::default());
    let Some(wake) = Source::new(on_wake, std::ptr::from_ref(woken).cast_mut().cast()) else {
        return;
    };
    *line.wake.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(wake);
    if ready.send(()).is_err() {
        return;
    }
    let press = line.clone();
    mac_main::on_press(Some(Box::new(move || {
        press.send(Order::Hotkey);
    })));

    let held = Rc::new(Held::default());
    let shared = Rc::new(Shared {
        core: RefCell::new(Core::new(Typist::new(open()))),
        pc: MacComputer(Rc::clone(&held)),
        held,
        bell: Bell::default(),
        clock: Instant::now(),
        failed: Cell::new(false),
    });
    let core = &shared.core;
    let mut armed = false;
    let mut hotkey = Hotkey(HotkeyPlan::default());
    let toggle_held = {
        let shared = Rc::clone(&shared);
        move || shared.core.borrow().toggle_held(shared.now(), &shared.pc)
    };
    // Declared last, so that it is the first thing to go.
    let mut hook: Option<Hook> = None;
    let mut checked = Instant::now();

    'thread: loop {
        pump(woken);
        while let Ok(order) = inbox.try_recv() {
            let now = shared.now();
            match order {
                Order::Hotkey => {
                    shared.held.hotkey_took_the_press();
                    core.borrow_mut().hotkey();
                }
                Order::App(Command::Active(true, done)) => {
                    if hook.is_none() && has_permission() {
                        let watch = FocusWatch::start();
                        let shared = Rc::clone(&shared);
                        let tap = Tap::keys(Box::new(move |got, ahead| {
                            if shared.failed.get() {
                                return !matches!(got, Got::Bell);
                            }
                            catch_unwind(AssertUnwindSafe(|| shared.on_event(&got, ahead)))
                                .unwrap_or_else(|_| {
                                    shared.failed.set(true);
                                    true
                                })
                        }));
                        hook = tap.ok().map(|tap| Hook { tap, _watch: watch });
                        checked = Instant::now();
                    }
                    // While both are in the tap gets the key first, so one press is never seen by both.
                    apply_hotkey(&mut hotkey.0, armed, hook.is_some(), &toggle_held);
                    core.borrow_mut().set_active(hook.is_some(), now, &shared.pc);
                    hooked.store(hook.is_some(), Ordering::SeqCst);
                    let _ = done.send(());
                }
                Order::App(Command::Active(false, done)) => {
                    hook = None;
                    shared.held.forget_kept();
                    hooked.store(false, Ordering::SeqCst);
                    core.borrow_mut().set_active(false, now, &shared.pc);
                    apply_hotkey(&mut hotkey.0, armed, false, &toggle_held);
                    let _ = done.send(());
                }
                Order::App(Command::Shortcut(on, done)) => {
                    armed = on;
                    core.borrow_mut().set_shortcut(on);
                    if !on && hook.is_none() {
                        // From here a press of F13 goes to the computer, unseen.
                        shared.held.forget_kept();
                    }
                    apply_hotkey(&mut hotkey.0, armed, hook.is_some(), &toggle_held);
                    let _ = done.send(());
                }
                Order::App(Command::SetMode(mode)) => core.borrow_mut().set_mode(mode, now, &shared.pc),
                Order::App(Command::SetOptions(options)) => core.borrow_mut().set_options(options, now),
                Order::App(Command::Cycle) => core.borrow_mut().cycle_mode(now, &shared.pc),
                Order::App(Command::Quit) => break 'thread,
            }
            shared.ring(hook.as_ref());
        }

        // Also a tap that macOS switched off and that could not be switched on again.
        if hook.is_some() && checked.elapsed() >= TRUST_CHECK {
            checked = Instant::now();
            // Nothing tells of keys that go by hidden: a kept key may come up and be pressed again meanwhile.
            if mac_focus::keys_hidden() {
                shared.held.forget_kept();
            }
            if !has_permission() || !hook.as_ref().is_some_and(|hook| hook.tap.is_enabled()) {
                hook = None;
                shared.held.forget_kept();
                hooked.store(false, Ordering::SeqCst);
                core.borrow_mut().set_active(false, shared.now(), &shared.pc);
                on_update(Update::HookLost);
            }
        }

        // A wake-up taken here is one the wait below would never see.
        let mut order_came = false;
        if core.borrow().settling(shared.now()) {
            let burst = Instant::now();
            for _ in 0..BURST_CALLS {
                // A key that is waiting goes first.
                order_came = pump(woken);
                if order_came || shared.failed.get() || burst.elapsed() >= BURST_TIME {
                    break;
                }
                shared.ring(hook.as_ref());
                if core.borrow().has_output() {
                    break; // the last batch goes out before the next is made
                }
                core.borrow_mut().work(shared.now(), &shared.pc);
                shared.ring(hook.as_ref());
            }
        }

        // The borrow ends before `on_update` runs.
        let updates = core.borrow_mut().updates(shared.now());
        updates.into_iter().for_each(on_update);

        if shared.failed.get() {
            break;
        }
        // A toggle key still held when the tap came out: the hotkey waits for it to be let go.
        apply_hotkey(&mut hotkey.0, armed, hook.is_some(), &toggle_held);
        if !order_came {
            let mut wait = if core.borrow().settling(shared.now()) {
                Duration::from_millis(TICK_MS.into())
            } else if hotkey.0.waiting(armed, hook.is_some()) {
                Duration::from_millis(HOTKEY_RETRY_MS.into())
            } else {
                FOREVER
            };
            if hook.is_some() {
                wait = wait.min(TRUST_CHECK);
            }
            turn(wait);
        }
    }
}
