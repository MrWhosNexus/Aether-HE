//! The real typing host (Windows and macOS): `aether-typing`'s thread, the keyboard hook and the makes-sense model behind the
//! bridge's [`TypingHost`] trait. Built only in `main`; no test ever starts it (tests use a fake host, so no test
//! installs a hook or injects a key).
//!
//! `on_update` runs on the typing thread inside the hook's message loop: it only converts and queues an event for
//! the bridge's pump thread, which is where the bridge's locks are taken.

use crate::bridge::{TypingEvent, TypingHost, TypingMode, TypingOptions};
use aether_typing::{host::Update, Mode, TypingThread};
use std::sync::mpsc::Sender;

/// Why the hook is out on a Mac that has not allowed it.
#[cfg(target_os = "macos")]
const NEEDS_PERMISSION: &str = "Allow Aether HE in System Settings > Privacy & Security > Accessibility, then turn \
                                writing mode on again. Already on there? It is for an older version: remove Aether HE \
                                with the minus button, then add it again.";

pub struct RealTypingHost {
    thread: TypingThread,
}

/// The thread's own mode for a suggestion choice. (Writing mode being off is the hook being out, not a mode.)
pub fn mode_to(mode: TypingMode) -> Mode {
    match mode {
        TypingMode::Ghost => Mode::GhostText,
        TypingMode::TabOnly => Mode::TabOnly,
    }
}

pub fn options_to(o: TypingOptions) -> aether_typing::TypingOptions {
    aether_typing::TypingOptions {
        light_suggestions: o.light_suggestions,
        light_guard: o.light_guard,
        light_flash: o.light_flash,
        guard: o.guard,
    }
}

/// What the typing thread said, as the bridge hears it (no typed text is in any of it). The mode it reports is the
/// bridge's own choice coming back, so it is not passed on.
pub fn event_from(update: Update) -> Option<TypingEvent> {
    match update {
        Update::Mode(_) => None,
        Update::Lights(plan) => {
            Some(TypingEvent::Lights(plan.0.iter().map(|(led, rgb)| (led.design_code(), *rgb)).collect()))
        }
        Update::Toggle => Some(TypingEvent::Toggle),
        Update::HookLost => Some(TypingEvent::HookLost),
    }
}

impl RealTypingHost {
    /// Start the thread (inactive: no hook until the bridge asks), with the real model.
    pub fn start(events: Sender<TypingEvent>) -> std::io::Result<Self> {
        let thread = TypingThread::start(
            aether_typing_c::open,
            Box::new(move |update| {
                // A closed channel means the app is quitting; nothing to do.
                if let Some(event) = event_from(update) {
                    let _ = events.send(event);
                }
            }),
        )?;
        Ok(Self { thread })
    }
}

impl TypingHost for RealTypingHost {
    fn set_active(&self, on: bool) {
        self.thread.set_active(on);
    }
    fn is_active(&self) -> bool {
        self.thread.is_active()
    }
    fn set_mode(&self, mode: TypingMode) {
        self.thread.set_mode(mode_to(mode));
    }
    fn set_options(&self, options: TypingOptions) {
        self.thread.set_options(options_to(options));
    }
    fn set_shortcut(&self, armed: bool) {
        self.thread.set_shortcut(armed);
    }
    #[cfg(target_os = "macos")]
    fn refusal(&self) -> Option<String> {
        (!aether_typing::mac_host::has_permission()).then(|| NEEDS_PERMISSION.to_string())
    }
    #[cfg(target_os = "macos")]
    fn ask_permission(&self) {
        if !aether_typing::mac_host::has_permission() {
            aether_typing::mac_host::ask_permission();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_typing::{Led, LightPlan};

    #[test]
    fn the_two_suggestion_choices_are_the_threads_two_working_modes() {
        assert_eq!(mode_to(TypingMode::Ghost), Mode::GhostText);
        assert_eq!(mode_to(TypingMode::TabOnly), Mode::TabOnly);
    }

    #[test]
    fn options_convert_field_for_field() {
        let o = TypingOptions { light_suggestions: false, light_guard: true, light_flash: false, guard: false };
        let w = options_to(o);
        assert_eq!((w.light_suggestions, w.light_guard, w.light_flash, w.guard), (false, true, false, false));
        // The app's defaults (hints and flash off) are not the crate's, which are upstream's: the app always says.
        let d = options_to(TypingOptions::default());
        assert_eq!(
            (d.light_suggestions, d.light_guard, d.light_flash, d.guard),
            (false, true, false, true)
        );
        assert_ne!(d, aether_typing::TypingOptions::default());
    }

    #[test]
    fn updates_become_events_without_any_text() {
        // The mode the thread reports is the bridge's own choice coming back: not an event.
        assert!(event_from(Update::Mode(Mode::TabOnly)).is_none());
        assert!(matches!(event_from(Update::Toggle), Some(TypingEvent::Toggle)));
        assert!(matches!(event_from(Update::HookLost), Some(TypingEvent::HookLost)));
        let mut plan = LightPlan::default();
        plan.0.insert(Led::Space, [1, 2, 3]);
        match event_from(Update::Lights(plan)) {
            Some(TypingEvent::Lights(l)) => assert_eq!(l, vec![("Space", [1, 2, 3])]),
            other => panic!("{other:?}"),
        }
        assert!(matches!(event_from(Update::Lights(LightPlan::default())), Some(TypingEvent::Lights(l)) if l.is_empty()));
    }
}
