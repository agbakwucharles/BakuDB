use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// `system`, `dark` or `light`
    pub theme: String,
    /// `auto`, `dark`, `light` or `contrast`
    pub editor_theme: String,
    pub editor_font_size: u32,
    pub editor_tab_size: u32,
    pub editor_word_wrap: bool,
    pub editor_minimap: bool,
    pub autocomplete: bool,
    /// `upper`, `lower` or `preserve`
    pub keyword_case: String,
    /// Rows kept for one query result
    pub row_limit: u32,
    pub page_size: u32,
    pub autocommit: bool,
    pub stop_on_error: bool,
    /// `iso` or `local`
    pub date_format: String,
    pub long_transaction_secs: u32,
    /// Editor tabs and their text are kept for the next start.
    pub restore_tabs: bool,
    pub history_enabled: bool,
    pub history_days: u32,
    pub history_max: u32,
    pub monitor_interval_secs: u32,
    pub monitor_history: bool,
    pub monitor_history_days: u32,
    pub postgres_tools: String,
    pub mysql_tools: String,
    /// Command to keys, for those that differ from the defaults
    pub shortcuts: BTreeMap<String, String>,
    pub log_level: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            editor_theme: "auto".into(),
            editor_font_size: 13,
            editor_tab_size: 2,
            editor_word_wrap: false,
            editor_minimap: false,
            autocomplete: true,
            keyword_case: "upper".into(),
            row_limit: 1000,
            page_size: 100,
            autocommit: true,
            stop_on_error: true,
            date_format: "iso".into(),
            long_transaction_secs: 60,
            restore_tabs: true,
            history_enabled: true,
            history_days: 90,
            history_max: 5000,
            monitor_interval_secs: 5,
            monitor_history: false,
            monitor_history_days: 7,
            postgres_tools: String::new(),
            mysql_tools: String::new(),
            shortcuts: BTreeMap::new(),
            log_level: "info".into(),
        }
    }
}

impl Settings {
    /// Brings every value into its allowed range.
    pub fn check(mut self) -> Self {
        let d = Self::default();
        let one_of = |v: &mut String, allowed: &[&str], fallback: String| {
            if !allowed.contains(&v.as_str()) {
                *v = fallback;
            }
        };
        one_of(&mut self.theme, &["system", "dark", "light"], d.theme);
        one_of(&mut self.editor_theme, &["auto", "dark", "light", "contrast"], d.editor_theme);
        one_of(&mut self.keyword_case, &["upper", "lower", "preserve"], d.keyword_case);
        one_of(&mut self.date_format, &["iso", "local"], d.date_format);
        one_of(&mut self.log_level, &["error", "warn", "info", "debug"], d.log_level);
        self.editor_font_size = self.editor_font_size.clamp(9, 32);
        self.editor_tab_size = self.editor_tab_size.clamp(1, 8);
        self.row_limit = self.row_limit.clamp(1, 100_000);
        self.page_size = self.page_size.clamp(10, 5000);
        self.long_transaction_secs = self.long_transaction_secs.clamp(5, 86_400);
        self.history_days = self.history_days.clamp(1, 3650);
        self.history_max = self.history_max.clamp(1, 100_000);
        self.monitor_interval_secs = self.monitor_interval_secs.clamp(1, 3600);
        self.monitor_history_days = self.monitor_history_days.clamp(1, 90);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_values() {
        let s: Settings = serde_json::from_str(r#"{"theme":"pink","rowLimit":0,"historyEnabled":false}"#).unwrap();
        let s = s.check();
        assert_eq!((s.theme.as_str(), s.row_limit, s.history_enabled, s.page_size), ("system", 1, false, 100));
    }
}
