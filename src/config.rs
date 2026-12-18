//! User-facing display configuration shared by the plugin and tests.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Compact,
    Balanced,
    Full,
}

impl Preset {
    fn parse(value: Option<&String>) -> Self {
        match value.map(|s| s.trim().to_ascii_lowercase()) {
            Some(s) if s == "compact" => Preset::Compact,
            Some(s) if s == "full" => Preset::Full,
            _ => Preset::Balanced,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayConfig {
    pub preset: Preset,
    pub show_cpu: bool,
    pub show_mem: bool,
    pub show_swap: bool,
    /// Show the memory-pressure percentage next to MEM (it always drives the
    /// MEM color, whether or not the number itself is shown).
    pub show_pressure: bool,
    pub show_claude: bool,
    pub show_codex: bool,
    pub show_cost: bool,
    pub show_tokens: bool,
    pub show_window: bool,
    pub show_percent: bool,
    /// Ask the provider for the real rate-limit numbers instead of estimating
    /// them from local logs. Turning this off keeps the helper fully offline.
    pub live: bool,
    pub show_provider_labels: bool,
    /// Show a marker on tabs where a shell command is running (zellij tracks
    /// the commands, see `activity.rs`).
    pub show_activity: bool,
    /// Show the focused pane's title in the free space of the bar.
    pub show_pane_title: bool,
    pub glyphs: Glyphs,
    pub thresholds: Thresholds,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self::from_map(&BTreeMap::new())
    }
}

impl DisplayConfig {
    pub fn from_map(config: &BTreeMap<String, String>) -> Self {
        let preset = Preset::parse(config.get("preset"));
        let mut display = match preset {
            Preset::Compact => Self {
                preset,
                show_cpu: true,
                show_mem: true,
                show_swap: true,
                show_pressure: false,
                show_claude: true,
                show_codex: true,
                show_cost: false,
                show_tokens: false,
                show_window: true,
                show_percent: true,
                live: true,
                show_provider_labels: true,
                show_activity: true,
                show_pane_title: true,
                glyphs: Glyphs::default(),
                thresholds: Thresholds::default(),
            },
            Preset::Balanced => Self {
                preset,
                show_cpu: true,
                show_mem: true,
                show_swap: true,
                show_pressure: false,
                show_claude: true,
                show_codex: true,
                show_cost: true,
                show_tokens: true,
                show_window: true,
                show_percent: true,
                live: true,
                show_provider_labels: true,
                show_activity: true,
                show_pane_title: true,
                glyphs: Glyphs::default(),
                thresholds: Thresholds::default(),
            },
            Preset::Full => Self {
                preset,
                show_cpu: true,
                show_mem: true,
                show_swap: true,
                show_pressure: true,
                show_claude: true,
                show_codex: true,
                show_cost: true,
                show_tokens: true,
                show_window: true,
                show_percent: true,
                live: true,
                show_provider_labels: true,
                show_activity: true,
                show_pane_title: true,
                glyphs: Glyphs::default(),
                thresholds: Thresholds::default(),
            },
        };

        display.show_cpu = bool_key(config, "cpu", display.show_cpu);
        display.show_mem = bool_key(config, "mem", display.show_mem);
        display.show_swap = bool_key(config, "swap", display.show_swap);
        display.show_pressure = bool_key(config, "pressure", display.show_pressure);
        display.show_claude = bool_key(config, "claude", display.show_claude);
        display.show_codex = bool_key(config, "codex", display.show_codex);
        display.show_cost = bool_key(config, "cost", display.show_cost);
        display.show_tokens = bool_key(config, "tokens", display.show_tokens);
        display.show_window = bool_key(config, "window", display.show_window);
        display.show_percent = bool_key(config, "percent", display.show_percent);
        display.live = bool_key(config, "live", display.live);
        display.show_provider_labels =
            bool_key(config, "provider_labels", display.show_provider_labels);
        display.show_activity = bool_key(config, "activity", display.show_activity);
        display.show_pane_title = bool_key(config, "pane_title", display.show_pane_title);

        let ascii = bool_key(config, "ascii", false);
        display.glyphs = Glyphs::from_map(config, ascii);
        display.thresholds = Thresholds::from_map(config);
        display
    }
}

/// The usage alert levels when `usage_alerts` is not set, in percent.
pub const DEFAULT_ALERT_LEVELS: &[u32] = &[80, 95];

/// The usage alert levels: percentages, separated by commas or spaces.
/// Values outside 1..=100 and words are dropped. Empty turns the alerts off.
pub fn parse_alert_levels(text: &str) -> Vec<u32> {
    let mut levels: Vec<u32> = text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|v| v.trim_end_matches('%').parse().ok())
        .filter(|v| (1..=100).contains(v))
        .collect();
    levels.sort_unstable();
    levels.dedup();
    levels
}

/// The `--alerts=` flag for `cockpit-helper`, from the `usage_alerts` key,
/// or `DEFAULT_ALERT_LEVELS` when it is not set. Always given: a helper
/// without it sends no alert, so a helper run by hand never sends one.
/// Built from the parsed numbers, never from the raw text, since it goes
/// into a shell command.
pub fn helper_alerts_flag(config: &BTreeMap<String, String>) -> String {
    let levels = match config.get("usage_alerts") {
        Some(text) => parse_alert_levels(text),
        None => DEFAULT_ALERT_LEVELS.to_vec(),
    };
    let levels: Vec<String> = levels.iter().map(u32::to_string).collect();
    format!(" --alerts={}", levels.join(","))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glyphs {
    pub working: String,
    pub waiting: String,
    pub done: String,
    pub failed: String,
    /// Marks a tab where a shell command is running.
    pub running: String,
}

impl Default for Glyphs {
    fn default() -> Self {
        Self {
            working: "◐".to_string(),
            waiting: "●".to_string(),
            done: "✓".to_string(),
            failed: "✗".to_string(),
            running: "▶".to_string(),
        }
    }
}

impl Glyphs {
    fn from_map(config: &BTreeMap<String, String>, ascii: bool) -> Self {
        let defaults = if ascii {
            Self {
                working: "~".to_string(),
                waiting: "!".to_string(),
                done: "+".to_string(),
                failed: "x".to_string(),
                running: ">".to_string(),
            }
        } else {
            Self::default()
        };
        Self {
            working: config
                .get("glyph_working")
                .cloned()
                .unwrap_or(defaults.working),
            waiting: config
                .get("glyph_waiting")
                .cloned()
                .unwrap_or(defaults.waiting),
            done: config.get("glyph_done").cloned().unwrap_or(defaults.done),
            failed: config
                .get("glyph_failed")
                .cloned()
                .unwrap_or(defaults.failed),
            running: config
                .get("glyph_running")
                .cloned()
                .unwrap_or(defaults.running),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Thresholds {
    pub cpu_warn: f64,
    pub cpu_crit: f64,
    pub mem_warn: f64,
    pub mem_crit: f64,
    /// Memory-pressure percentages (macOS). Apple turns Activity Monitor's graph
    /// yellow well before the machine is in trouble, so these sit lower than the
    /// used/total thresholds they replace.
    pub pressure_warn: f64,
    pub pressure_crit: f64,
    /// Swap is graded in absolute gigabytes: on macOS the swap file grows on
    /// demand, so "percent of total swap" says nothing useful.
    pub swap_warn_gb: f64,
    pub swap_crit_gb: f64,
    pub window_warn: f64,
    pub window_crit: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            cpu_warn: 50.0,
            cpu_crit: 80.0,
            mem_warn: 60.0,
            mem_crit: 80.0,
            pressure_warn: 50.0,
            pressure_crit: 75.0,
            swap_warn_gb: 1.0,
            swap_crit_gb: 4.0,
            window_warn: 60.0,
            window_crit: 80.0,
        }
    }
}

impl Thresholds {
    fn from_map(config: &BTreeMap<String, String>) -> Self {
        let defaults = Self::default();
        Self {
            cpu_warn: f64_key(config, "cpu_warn", defaults.cpu_warn),
            cpu_crit: f64_key(config, "cpu_crit", defaults.cpu_crit),
            mem_warn: f64_key(config, "mem_warn", defaults.mem_warn),
            mem_crit: f64_key(config, "mem_crit", defaults.mem_crit),
            pressure_warn: f64_key(config, "pressure_warn", defaults.pressure_warn),
            pressure_crit: f64_key(config, "pressure_crit", defaults.pressure_crit),
            swap_warn_gb: f64_key(config, "swap_warn_gb", defaults.swap_warn_gb),
            swap_crit_gb: f64_key(config, "swap_crit_gb", defaults.swap_crit_gb),
            window_warn: f64_key(config, "window_warn", defaults.window_warn),
            window_crit: f64_key(config, "window_crit", defaults.window_crit),
        }
    }
}

fn bool_key(config: &BTreeMap<String, String>, key: &str, default: bool) -> bool {
    config
        .get(key)
        .and_then(|s| parse_bool(s))
        .unwrap_or(default)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" | "" => Some(false),
        _ => None,
    }
}

fn f64_key(config: &BTreeMap<String, String>, key: &str, default: f64) -> f64 {
    config
        .get(key)
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn defaults_to_balanced() {
        let cfg = DisplayConfig::default();
        assert_eq!(cfg.preset, Preset::Balanced);
        assert!(cfg.show_cpu);
        assert!(cfg.show_mem);
        assert!(cfg.show_cost);
        assert!(cfg.show_tokens);
        assert!(cfg.show_window);
        assert!(cfg.show_percent);
    }

    #[test]
    fn compact_hides_cost_and_tokens() {
        let cfg = DisplayConfig::from_map(&map(&[("preset", "compact")]));
        assert_eq!(cfg.preset, Preset::Compact);
        assert!(!cfg.show_cost);
        assert!(!cfg.show_tokens);
        assert!(cfg.show_window);
        assert!(cfg.show_provider_labels);
    }

    #[test]
    fn explicit_values_override_presets() {
        let cfg = DisplayConfig::from_map(&map(&[
            ("preset", "compact"),
            ("cost", "yes"),
            ("tokens", "1"),
            ("cpu", "off"),
        ]));
        assert!(cfg.show_cost);
        assert!(cfg.show_tokens);
        assert!(!cfg.show_cpu);
    }

    #[test]
    fn ascii_changes_default_glyphs_but_not_explicit_glyphs() {
        let cfg = DisplayConfig::from_map(&map(&[("ascii", "true"), ("glyph_waiting", "WAIT")]));
        assert_eq!(cfg.glyphs.working, "~");
        assert_eq!(cfg.glyphs.waiting, "WAIT");
        assert_eq!(cfg.glyphs.done, "+");
        assert_eq!(cfg.glyphs.failed, "x");
    }

    #[test]
    fn only_full_shows_the_pressure_number_but_swap_is_always_on() {
        for (preset, wants_pressure) in [("compact", false), ("balanced", false), ("full", true)] {
            let cfg = DisplayConfig::from_map(&map(&[("preset", preset)]));
            assert!(cfg.show_swap, "{preset} should show swap");
            assert_eq!(cfg.show_pressure, wants_pressure, "preset {preset}");
        }
    }

    #[test]
    fn swap_and_pressure_toggles_override_presets() {
        let cfg = DisplayConfig::from_map(&map(&[
            ("preset", "full"),
            ("swap", "off"),
            ("pressure", "no"),
        ]));
        assert!(!cfg.show_swap);
        assert!(!cfg.show_pressure);
    }

    #[test]
    fn usage_alert_levels_reach_the_helper_as_numbers() {
        assert_eq!(helper_alerts_flag(&map(&[])), " --alerts=80,95");
        assert_eq!(
            helper_alerts_flag(&map(&[("usage_alerts", "95, 80")])),
            " --alerts=80,95"
        );
        // Off, and text that could break the shell command, give no level.
        assert_eq!(
            helper_alerts_flag(&map(&[("usage_alerts", "")])),
            " --alerts="
        );
        assert_eq!(
            helper_alerts_flag(&map(&[("usage_alerts", "90, $(reboot); x")])),
            " --alerts=90"
        );
    }

    #[test]
    fn the_alert_levels_setting() {
        assert_eq!(parse_alert_levels("80,95"), [80, 95]);
        assert_eq!(parse_alert_levels(" 95, 50 80% 80 "), [50, 80, 95]);
        assert!(parse_alert_levels("0, 101, abc").is_empty());
        assert!(parse_alert_levels("").is_empty());
    }

    #[test]
    fn live_quota_is_on_by_default_and_can_be_turned_off() {
        assert!(DisplayConfig::default().live);
        assert!(!DisplayConfig::from_map(&map(&[("live", "false")])).live);
    }

    #[test]
    fn parses_pressure_and_swap_thresholds() {
        let cfg = DisplayConfig::from_map(&map(&[("pressure_warn", "40"), ("swap_crit_gb", "8")]));
        assert_eq!(cfg.thresholds.pressure_warn, 40.0);
        assert_eq!(cfg.thresholds.pressure_crit, 75.0);
        assert_eq!(cfg.thresholds.swap_crit_gb, 8.0);
        assert_eq!(cfg.thresholds.swap_warn_gb, 1.0);
    }

    #[test]
    fn activity_marker_is_on_by_default_and_can_be_turned_off() {
        assert!(DisplayConfig::default().show_activity);
        assert_eq!(DisplayConfig::default().glyphs.running, "▶");
        assert!(!DisplayConfig::from_map(&map(&[("activity", "off")])).show_activity);
        let cfg = DisplayConfig::from_map(&map(&[("ascii", "true"), ("glyph_running", "RUN")]));
        assert_eq!(cfg.glyphs.running, "RUN");
        assert_eq!(
            DisplayConfig::from_map(&map(&[("ascii", "true")]))
                .glyphs
                .running,
            ">"
        );
    }

    #[test]
    fn parses_thresholds() {
        let cfg = DisplayConfig::from_map(&map(&[("cpu_warn", "40"), ("window_crit", "90.5")]));
        assert_eq!(cfg.thresholds.cpu_warn, 40.0);
        assert_eq!(cfg.thresholds.window_crit, 90.5);
        assert_eq!(cfg.thresholds.mem_warn, 60.0);
    }
}
