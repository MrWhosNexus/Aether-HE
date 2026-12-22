//! Settings, key statistics + analytics, platform info and the updater
//! preference (app_web.py "key statistics", "settings", updater methods).

use super::*;
use aether_stats::{analytics, telemetry};
use std::collections::HashMap;

/// settings.json key of the key-statistics switch (`STATS_SETTING`).
pub(crate) const STATS_SETTING: &str = "collectKeyStats";

impl Bridge {
    pub(crate) fn load_settings(&self) -> Value {
        match self.settings.load() {
            Ok(s) => json!({"ok": true, "settings": s}),
            Err(e) => fail(e),
        }
    }

    pub(crate) fn save_settings(&self, v: &Value) -> Value {
        let patch = match v {
            Value::Object(m) => m.clone(),
            Value::Null => Map::new(),
            _ => return fail("settings must be an object"),
        };
        match self.settings.merge(&patch) {
            Ok(p) => json!({"ok": true, "path": p.display().to_string()}),
            Err(e) => fail(e),
        }
    }

    pub(crate) fn reveal_settings(&self) -> Value {
        let dir = self.settings.path().parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.udd.clone());
        match crate::single::reveal_folder(&dir) {
            Ok(()) => ok(),
            Err(e) => fail(e),
        }
    }

    /// `{"ok", "autoUpdate": true | false | null}` — null until the user answered
    /// (the UI then shows its first-run prompt), exactly like app_web.py.
    pub(crate) fn get_auto_update(&self) -> Value {
        self.updater.get_auto_update(|| self.load_settings_value())
    }

    pub(crate) fn set_auto_update(&self, on: bool) -> Value {
        self.updater.set_auto_update(on, |patch| self.save_patch(patch))
    }

    /// Reads the backend table only: never plugs a pad in and never probes
    /// the driver (Python's `platform_info` must not call `vigembus_present`).
    pub(crate) fn platform_info(&self) -> Value {
        self.pad.svc.platform_info()
    }

    // ---- key statistics ----

    fn code_of_fn(&self) -> impl Fn(u32) -> Option<String> {
        let km = self.km();
        move |i| km.as_ref().and_then(|k| k.code_of(i as usize)).map(str::to_string)
    }

    pub(crate) fn get_stats(&self, days: Value) -> Value {
        let Some(t) = &self.tel else { return telemetry::stats_unavailable() };
        t.get_stats(&days, self.stats_supported_now(), &self.code_of_fn())
    }

    pub(crate) fn clear_stats(&self) -> Value {
        match &self.tel {
            Some(t) => t.clear_stats(),
            None => telemetry::stats_unavailable(),
        }
    }

    pub(crate) fn set_stats_enabled(&self, on: bool) -> Value {
        let Some(t) = &self.tel else { return telemetry::stats_unavailable() };
        let mut m = Map::new();
        m.insert(STATS_SETTING.into(), json!(on));
        if let Err(e) = self.save_patch(m) {
            return fail(e);
        }
        // Python order: enable flag, then the reader, and only then the flush
        // (so nothing the stopping reader still feeds is left unwritten).
        t.set_enabled(on);
        if on {
            self.start_stats_reader_now();
        } else {
            self.release_stats_reader_now();
            t.flush();
        }
        json!({"ok": true, "enabled": on})
    }

    pub(crate) fn get_analytics(&self, days: Value, game: &Value) -> Value {
        let Some(t) = &self.tel else { return telemetry::stats_unavailable() };
        analytics::get_analytics(t, &days, game.as_str(), self.stats_supported_now(), &self.code_of_fn())
    }

    pub(crate) fn get_tune_suggestions(&self) -> Value {
        let Some(t) = &self.tel else { return telemetry::stats_unavailable() };
        let (supported, trig, idx) = {
            let s = self.sess();
            let trig: HashMap<u32, analytics::Trig> = s.trig_mode.iter()
                .map(|(&i, &(mode, p, r))| (i as u32, analytics::Trig { mode, rt_press_mm: p, rt_release_mm: r }))
                .collect();
            let idx: Option<HashMap<String, u32>> = s.km.as_ref().map(|k| {
                k.index_of_code.iter().map(|(c, &i)| (c.clone(), i as u32)).collect()
            });
            drop(s);
            (self.stats_supported_now(), trig, idx)
        };
        analytics::get_tune_suggestions(t, supported, &trig, idx.as_ref())
    }
}
