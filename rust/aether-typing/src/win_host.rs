//! The typing thread: hook, message loop, work between keys. Task 3. The public signatures are the contract the app
//! (Task 8) uses.
//!
//! One thread owns the `Typist` and the hook, so the hook runs between two of the loop's steps, or inside `SendInput`,
//! which calls the hooks before it returns. The decisions are [`Core`] (`host`), which makes no Windows call.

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
    time::Instant,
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

pub use crate::host::{flush, hook_key, Core, HotkeyPlan, HotkeyStep, Update};
use crate::{
    host::{Command, BURST_CALLS, BURST_TIME, HOTKEY_RETRY_MS, TICK_MS},
    win_focus::FocusWatch,
    win_hook::{self, Hook, WinComputer},
    win_send, Engine, Mode, Typist, TypingOptions,
};

/// The posted message that says a command is waiting.
const WM_WAKE: u32 = WM_APP;
/// The id of the one hotkey the thread registers (F13, while the hook is out).
const HOTKEY_ID: i32 = 0x4157;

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
