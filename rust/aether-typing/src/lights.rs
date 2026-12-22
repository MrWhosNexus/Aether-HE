//! `ms_qmk_light`. On the keyboard it paints LEDs every frame; here it names the keys and their colours, and the
//! app paints them over the user's lighting. Ask again after every key, after `work` and when the flash ends.

use crate::typist::TOGGLE_FLASH_MS;
use crate::{Engine, Led, LightPlan, Mode, Typist};

impl Led {
    /// The design code of this key in the app's key map (`aether-device`'s `DESIGN_CODES`).
    pub fn design_code(self) -> &'static str {
        match self {
            Led::Letter(letter) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
                .get(usize::from(letter)..=usize::from(letter))
                .unwrap_or(""),
            Led::Space => "Space",
            Led::Tab => "Tab",
            Led::Enter => "Enter",
        }
    }
}

impl Typist {
    /// `toggled = true, toggled_at = now`: the letters and Space show the mode for `TOGGLE_FLASH_MS`.
    pub fn start_flash(&mut self, now: u32) {
        self.toggled_at = Some(now);
    }

    /// The keys `ms_qmk_light` colours at `now`; every other key keeps the user's lighting.
    pub fn lights(&mut self, now: u32) -> LightPlan {
        let mut plan = LightPlan::default();
        let options = self.options;
        // With the flash off an open flash window is dropped here and the normal lights show at once.
        if options.light_flash
            && self
                .toggled_at
                .is_some_and(|at| now.wrapping_sub(at) < TOGGLE_FLASH_MS)
        {
            // Ghost text green, Tab-only blue, off red.
            let mode = self.engine().map_or(Mode::Off, Engine::mode);
            let colour = match mode {
                Mode::Off => [255, 0, 0],
                Mode::GhostText => [0, 255, 0],
                Mode::TabOnly => [0, 0, 255],
            };
            plan.0.extend((0..26).map(|i| (Led::Letter(i), colour)));
            plan.0.insert(Led::Space, colour);
            return plan;
        }
        self.toggled_at = None;
        let Some(engine) = self.engine().filter(|engine| engine.enabled()) else {
            return plan;
        };
        // The likeliest letters, brightest first, with every other letter dark so they stand out.
        let top = if options.light_suggestions {
            engine.light_top()
        } else {
            Vec::new()
        };
        if !top.is_empty() {
            plan.0.extend((0..26).map(|i| (Led::Letter(i), [0; 3])));
            for (letter, chance) in top {
                // A floor keeps an unlikely third choice visible. Single precision and truncated, as the C is.
                let v = (48.0_f32 + 207.0 * chance.sqrt()) as u8;
                plan.0.insert(Led::Letter(letter), [v; 3]);
            }
        }
        if options.light_suggestions && engine.offering() {
            plan.0.insert(Led::Tab, [0, 200, 255]);
        }
        if options.light_guard && engine.holding() {
            plan.0.insert(Led::Enter, [255, 0, 0]);
        }
        plan
    }
}
