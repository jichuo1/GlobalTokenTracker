//! Persisted UI preferences: theme overrides + per-page widget order/visibility.
//! Stored next to ledger.db as `ui.json` — plain JSON so users can hand-edit
//! skins/layouts even without the in-app editor.

use crate::theme::ThemeConfig;
use globaltokentracker_core::store::default_db_path;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Default periodic refresh cadence (seconds).
pub const DEFAULT_REFRESH_SECS: u64 = 30;

/// Periodic refresh options: `(seconds, label)`. `0` = no timer — the
/// file watcher still live-refreshes on source changes.
pub const REFRESH_OPTIONS: [(u64, &str); 5] = [
    (0, "仅文件变更"),
    (10, "10 秒"),
    (30, "30 秒"),
    (60, "1 分钟"),
    (300, "5 分钟"),
];

/// Seconds → menu label; unknown values show the default cadence.
pub fn refresh_label(secs: u64) -> &'static str {
    REFRESH_OPTIONS
        .iter()
        .find(|(s, _)| *s == secs)
        .map(|(_, l)| *l)
        .unwrap_or("30 秒")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub theme: ThemeConfig,
    /// Overview statistics range key: today|week|month|all|custom ("" = week).
    pub range: String,
    /// `custom` range bounds — local start-of-day epoch ms; `end` is the
    /// exclusive day AFTER the last picked day. Ignored unless range=custom.
    pub range_start_ms: Option<i64>,
    pub range_end_ms: Option<i64>,
    /// Checked tool names for the app filter; `None`/absent = all tools.
    /// `Some(empty)` = user unchecked everything (an honest empty view).
    pub apps: Option<Vec<String>>,
    /// Checked display-model names for the model filter — same semantics as
    /// `apps` (`None` = all, `Some(empty)` = deliberately empty view).
    pub models: Option<Vec<String>>,
    /// Periodic refresh cadence in seconds; `0` = file-watch only.
    #[serde(default = "default_refresh_secs")]
    pub refresh_secs: u64,
    /// UI language: "zh" (default) | "en".
    pub lang: String,
    /// Window theme: "" | "system" | "light" | "dark" — drives
    /// `WindowVisuals::theme` in the shell view.
    pub window_theme: String,
    /// Cached mirror of the Run-key state so the toggle renders instantly;
    /// `autostart::enabled()` is authoritative at startup.
    pub autostart: bool,
    /// Title-bar close behavior: "" = ask every time, "quit" = exit,
    /// "tray" = hide to the notification area.
    #[serde(default)]
    pub close_action: String,
    /// Update channel: "" / "stable" = 正式版, "alpha" = 预览版.
    #[serde(default)]
    pub update_channel: String,
    /// Check for updates at startup and every 24h.
    #[serde(default = "default_true")]
    pub update_auto: bool,
    /// Overview activity heatmap metric: tokens|cost|calls|duration.
    pub heat_metric: String,
    /// Trend card: overlay the trailing 7-bucket moving average line.
    pub trend_line: bool,
    /// History page: fold the different channel spellings of one model into a
    /// single row (`4.1Flash` / `4.1flash`). Off by default — the raw
    /// per-spelling rows stay one click away.
    pub smart_merge: bool,
    /// page name → layout
    pub pages: BTreeMap<String, PageLayout>,
    /// LAN devices included in the statistics (device ids); `None` = all
    /// devices, `Some(empty)` = deliberately empty view.
    pub devices: Option<Vec<String>>,
    /// Share this PC on the LAN (TLS + mDNS) while the app runs. Off by
    /// default; re-started at launch when on.
    pub share_lan: bool,
}

fn default_true() -> bool {
    true
}

fn default_refresh_secs() -> u64 {
    DEFAULT_REFRESH_SECS
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: ThemeConfig::default(),
            range: String::new(),
            range_start_ms: None,
            range_end_ms: None,
            apps: None,
            models: None,
            refresh_secs: DEFAULT_REFRESH_SECS,
            lang: String::new(),
            window_theme: String::new(),
            autostart: false,
            close_action: String::new(),
            update_channel: String::new(),
            update_auto: true,
            heat_metric: "tokens".into(),
            trend_line: false,
            smart_merge: false,
            pages: BTreeMap::new(),
            devices: None,
            share_lan: false,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PageLayout {
    /// Widget ids in display order; ids missing here append at the end.
    pub order: Vec<String>,
    /// Widget ids the user hid.
    pub hidden: Vec<String>,
}

pub fn config_path() -> PathBuf {
    default_db_path()
        .parent()
        .map(|p| p.join("ui.json"))
        .unwrap_or_else(|| PathBuf::from("ui.json"))
}

impl UiConfig {
    pub fn load() -> Self {
        std::fs::read_to_string(config_path())
            .ok()
            // Editors that write a UTF-8 BOM (Notepad on some versions,
            // PowerShell Set-Content) must not silently drop the config.
            .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(config_path(), s);
        }
    }

    pub fn layout(&self, page: &str) -> PageLayout {
        self.pages.get(page).cloned().unwrap_or_default()
    }

    /// Widget ids in display order: configured order first (known ids only),
    /// then any registry ids not yet in the layout.
    pub fn order_for(&self, page: &str, registry: &[&'static str]) -> Vec<String> {
        let l = self.layout(page);
        let mut out: Vec<String> = Vec::new();
        for id in &l.order {
            if registry.contains(&id.as_str()) && !out.contains(id) {
                out.push(id.clone());
            }
        }
        for id in registry {
            if !out.iter().any(|x| x == id) {
                out.push(id.to_string());
            }
        }
        out
    }

    pub fn hidden(&self, page: &str) -> Vec<String> {
        self.layout(page).hidden
    }

    pub fn move_widget(&mut self, page: &str, id: &str, registry: &[&'static str], delta: i32) {
        let order = self.order_for(page, registry);
        let mut l = self.layout(page);
        let pos = order.iter().position(|x| x == id);
        if let Some(i) = pos {
            let j = (i as i32 + delta).clamp(0, order.len() as i32 - 1) as usize;
            if j != i {
                let mut order = order;
                order.swap(i, j);
                l.order = order;
            }
        }
        // ensure new order persisted even if unchanged
        if l.order.is_empty() {
            l.order = self.order_for(page, registry);
        }
        self.pages.insert(page.to_string(), l);
        self.save();
    }

    pub fn set_hidden(&mut self, page: &str, id: &str, hidden: bool) {
        let mut l = self.layout(page);
        l.hidden.retain(|x| x != id);
        if hidden {
            l.hidden.push(id.to_string());
        }
        self.pages.insert(page.to_string(), l);
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heat_metric_defaults_to_tokens_and_round_trips() {
        assert_eq!(UiConfig::default().heat_metric, "tokens");
        // A ui.json from before the heatmap has no key at all.
        let old: UiConfig = serde_json::from_str("{\"range\":\"week\"}").unwrap();
        assert_eq!(old.heat_metric, "tokens");
        let c = UiConfig {
            heat_metric: "duration".into(),
            ..Default::default()
        };
        let back: UiConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.heat_metric, "duration");
        assert!(!UiConfig::default().trend_line);
        assert!(!old.trend_line);
        let on: UiConfig = serde_json::from_str("{\"trend_line\":true}").unwrap();
        assert!(on.trend_line);
        let c = UiConfig {
            trend_line: true,
            ..Default::default()
        };
        let back: UiConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(back.trend_line);
    }

    #[test]
    fn lan_settings_default_off_and_round_trip() {
        let old: UiConfig = serde_json::from_str("{\"range\":\"week\"}").unwrap();
        assert!(!old.share_lan && old.devices.is_none());
        let c = UiConfig {
            share_lan: true,
            devices: Some(vec!["abc".into()]),
            ..Default::default()
        };
        let back: UiConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(back.share_lan);
        assert_eq!(back.devices, Some(vec!["abc".to_string()]));
    }

    #[test]
    fn smart_merge_defaults_off_and_survives_an_old_ui_json() {
        // A ui.json written before the History page has no key at all.
        assert!(!UiConfig::default().smart_merge);
        let old: UiConfig = serde_json::from_str("{\"range\":\"week\"}").unwrap();
        assert!(!old.smart_merge);
        let c = UiConfig {
            smart_merge: true,
            ..Default::default()
        };
        let back: UiConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(back.smart_merge);
        let on: UiConfig = serde_json::from_str("{\"smart_merge\":true}").unwrap();
        assert!(on.smart_merge);
    }
}
