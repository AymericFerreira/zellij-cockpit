//! zellij-cockpit WASM plugin: renders the full top bar.
//!
//! Layout (one row): `<tabs + attention icons>  …pad…  <CPU  MEM  Claude  5h>`
//!
//! Data flows:
//!   * metrics (pull): a Timer fires `cockpit-helper` via run_command; its JSON
//!     stdout arrives as RunCommandResult and is rendered. One run at a time:
//!     a tick while the last run still goes starts nothing (see `runs`).
//!   * attention (push): zellij 0.46 tracks what each pane's program is doing.
//!     Coding agents like Claude Code report it themselves (OSC 7501). Every
//!     PaneUpdate carries it, and each tab shows its most urgent pane.
//!   * activity (push): zellij also tracks the command running in each pane.
//!     CommandStarted/CommandFinished and PaneUpdate feed it, so a tab can say
//!     "a command is running here".

use std::collections::BTreeMap;

use colored::Colorize;
use zellij_tile::prelude::*;

use zellij_cockpit::activity::{PaneRun, Tracker};
use zellij_cockpit::bar::{
    Attn, TabView, board_segment, fit_title, human_duration, muted, tab_at, tab_attention,
    tab_chips, visible_len, window_label,
};
use zellij_cockpit::config::DisplayConfig;
use zellij_cockpit::runs::{RUN_KEY, Runs};
use zellij_cockpit::types::{Metrics, ProviderUsage};

#[derive(Default)]
struct State {
    metrics: Metrics,
    tabs: Vec<TabInfo>,
    /// tab position -> its most urgent attention, from zellij.
    attention: BTreeMap<usize, Attn>,
    /// terminal pane id -> tab position (from PaneManifest).
    pane_to_tab: BTreeMap<u32, usize>,
    /// tab position -> title of its focused pane. zellij shows no title row
    /// above a tab's only pane, so the bar shows it.
    focused_title: BTreeMap<usize, String>,
    /// Which panes are running a foreground shell command.
    activity: Tracker,
    interval: f64,
    /// sh -c argument that runs the helper; default resolves $HOME at runtime.
    helper_cmd: String,
    got_perms: bool,
    display: DisplayConfig,
    /// The tabs as last drawn, with their positions, to find the one under a click.
    drawn_tabs: Vec<(usize, String)>,
    /// The helper run that has not ended yet, and the time since metrics came.
    runs: Runs,
}

register_plugin!(State);

impl ZellijPlugin for State {
    fn load(&mut self, configuration: BTreeMap<String, String>) {
        colored::control::set_override(true);

        self.interval = configuration
            .get("interval")
            .and_then(|s| s.parse().ok())
            .unwrap_or(3.0);
        self.runs = Runs::new(self.interval);

        self.display = DisplayConfig::from_map(&configuration);

        let helper_path = configuration
            .get("helper")
            .cloned()
            .unwrap_or_else(|| "$HOME/.config/zellij/plugins/cockpit-helper".to_string());
        // `live "false"` has to reach the helper: it is the helper, not the
        // plugin, that reads credentials and talks to the network.
        let offline = if self.display.live { "" } else { " --no-live" };
        // The usage alert levels too: the helper sends the alerts.
        let alerts = zellij_cockpit::config::helper_alerts_flag(&configuration);
        self.helper_cmd = format!("exec \"{helper_path}\"{offline}{alerts}");

        // RunCommands: spawn the helper. ReadApplicationState: receive
        // TabUpdate/PaneUpdate and the command events (without it we never
        // learn the tabs, their panes, or what runs in them).
        request_permission(&[
            PermissionType::RunCommands,
            PermissionType::ReadApplicationState,
            // To switch tabs on a click, like zellij's own tab bar.
            PermissionType::ChangeApplicationState,
        ]);
        subscribe(&[
            EventType::PermissionRequestResult,
            EventType::Timer,
            EventType::RunCommandResult,
            EventType::TabUpdate,
            EventType::PaneUpdate,
            EventType::CommandStarted,
            EventType::CommandFinished,
            EventType::Mouse,
        ]);
        // NOTE: do not call set_selectable(false) here. The permission prompt is
        // answered by focusing this pane and pressing `y`; a non-selectable pane
        // can't be focused. We mark it non-selectable only after the grant.
    }

    fn update(&mut self, event: Event) -> bool {
        match event {
            Event::PermissionRequestResult(PermissionStatus::Granted) => {
                self.got_perms = true;
                // Now that the grant is handled, drop out of the focus rotation
                // so the 1-row bar doesn't steal focus during normal use.
                set_selectable(false);
                self.fetch();
                set_timeout(self.interval);
                false
            }
            Event::PermissionRequestResult(PermissionStatus::Denied) => {
                self.got_perms = false;
                set_selectable(false);
                false
            }
            Event::Timer(_) => {
                let stuck_changed = self.runs.tick(self.interval);
                self.fetch();
                set_timeout(self.interval);
                // A command still running a few ticks later is worth showing.
                let activity_changed = self.activity.tick();
                stuck_changed || activity_changed
            }
            Event::RunCommandResult(_code, stdout, _stderr, ctx) => {
                let Some(run) = ctx.get(RUN_KEY).and_then(|r| r.parse().ok()) else {
                    return false;
                };
                let metrics = String::from_utf8(stdout)
                    .ok()
                    .and_then(|text| serde_json::from_str::<Metrics>(text.trim()).ok());
                // An empty or failed run ends too: the next tick starts
                // another. Only metrics clear `metrics stuck`.
                if !self.runs.finish(run, metrics.is_some()) {
                    return false;
                }
                match metrics {
                    Some(metrics) => {
                        self.metrics = metrics;
                        true
                    }
                    None => false,
                }
            }
            Event::TabUpdate(tabs) => {
                self.tabs = tabs;
                true
            }
            Event::PaneUpdate(manifest) => self.pane_update(manifest),
            Event::Mouse(Mouse::LeftClick(_, col)) => {
                // A click on a tab goes to it. zellij numbers tabs from 1.
                if let Some(position) = tab_at(&self.drawn_tabs, col)
                    && self
                        .tabs
                        .iter()
                        .any(|t| t.position == position && !t.active)
                {
                    switch_tab_to(position as u32 + 1);
                }
                false
            }
            Event::CommandStarted(PaneId::Terminal(pane), _) => self.activity.started(pane),
            Event::CommandFinished(PaneId::Terminal(pane), _) => self.activity.finished(pane),
            _ => false,
        }
    }

    fn render(&mut self, _rows: usize, cols: usize) {
        if cols == 0 {
            return;
        }

        self.drawn_tabs = self.tab_chips();
        let left: String = self
            .drawn_tabs
            .iter()
            .map(|(_, chip)| chip.as_str())
            .collect();
        let left_w = visible_len(&left);
        let sep = format!(" {} ", "|".bright_black());

        // Fit the right-hand metrics, dropping segments right-to-left when
        // tight. The focused pane's title takes what room is left between.
        let mut segments = self.metric_segments();
        loop {
            let right = segments.join(&sep);
            let right_w = visible_len(&right);
            if segments.is_empty() || left_w + 1 + right_w <= cols {
                let gap = cols.saturating_sub(left_w + right_w);
                // Two spaces after the tabs, and at least two before the metrics.
                let middle = self
                    .pane_title()
                    .and_then(|t| fit_title(t, gap.saturating_sub(4)))
                    .map(|t| format!("  {t}"))
                    .unwrap_or_default();
                let pad = gap.saturating_sub(visible_len(&middle));
                print!("{left}{middle}{}{right}", " ".repeat(pad));
                return;
            }
            segments.pop();
        }
    }
}

impl State {
    /// Read every terminal pane: its tab, its attention, and what runs in it.
    fn pane_update(&mut self, manifest: PaneManifest) -> bool {
        let mut pane_to_tab = BTreeMap::new();
        let mut focused_title = BTreeMap::new();
        let mut attention = Vec::new();
        let mut runs = Vec::new();
        for (tab, panes) in manifest.panes {
            for pane in panes.iter().filter(|p| !p.is_plugin) {
                pane_to_tab.insert(pane.id, tab);
                if pane.is_focused && !pane.is_suppressed {
                    // A focused floating pane is on top: its title wins.
                    if pane.is_floating || !focused_title.contains_key(&tab) {
                        focused_title.insert(tab, pane.title.clone());
                    }
                }
                let attn = &pane.attention;
                attention.push((
                    tab,
                    Attn::from_zellij(
                        attn.effective_status().as_str(),
                        attn.source.map(|s| s.as_str()),
                    ),
                ));
                let command = &pane.command_state;
                runs.push((
                    pane.id,
                    PaneRun::new(
                        command.phase.as_str() == "running",
                        command.running.as_ref().map(|r| r.started_ms),
                        attn.remembered.is_some(),
                        pane.program_status.iter().map(|r| r.updated_ms),
                    ),
                ));
            }
        }
        let attention = tab_attention(attention);
        let changed = pane_to_tab != self.pane_to_tab
            || attention != self.attention
            || focused_title != self.focused_title;
        self.pane_to_tab = pane_to_tab;
        self.focused_title = focused_title;
        self.attention = attention;
        // A pane that closed mid-command drops out here too.
        self.activity.sync(runs) || changed
    }

    fn fetch(&mut self) {
        if !self.got_perms {
            return;
        }
        // The last helper still runs: wait for it, never start a second one.
        let Some(run) = self.runs.start() else {
            return;
        };
        // Use an absolute interpreter path: zellij spawns the command with
        // tokio::process::Command::new(argv[0]), and a bare "sh" can ENOENT
        // depending on how zellij itself was launched. $HOME is inherited from
        // the zellij server's env, so it still expands inside the shell.
        run_command(
            &["/bin/sh", "-c", &self.helper_cmd],
            BTreeMap::from([(RUN_KEY.to_string(), run.to_string())]),
        );
    }

    /// The title of the focused pane in the active tab.
    fn pane_title(&self) -> Option<&str> {
        if !self.display.show_pane_title {
            return None;
        }
        let active = self.tabs.iter().find(|t| t.active)?;
        self.focused_title.get(&active.position).map(String::as_str)
    }

    fn tab_chips(&self) -> Vec<(usize, String)> {
        let tabs: Vec<TabView> = self
            .tabs
            .iter()
            .map(|tab| TabView {
                position: tab.position,
                name: tab.name.clone(),
                active: tab.active,
            })
            .collect();
        tab_chips(
            &tabs,
            &self.attention,
            &self.activity,
            &self.pane_to_tab,
            &self.display,
        )
    }

    fn metric_segments(&self) -> Vec<String> {
        // No metrics for a minute: old numbers would look current.
        if self.runs.stuck() {
            return vec![muted("metrics stuck")];
        }
        let m = &self.metrics;
        let mut segs = Vec::new();

        // First, so it is the last one dropped when room is short.
        segs.extend(board_segment(m.board.as_ref()));

        let thresholds = &self.display.thresholds;

        if self.display.show_cpu {
            let cpu = m.cpu as f64;
            segs.push(format!(
                "{} {}",
                muted("CPU"),
                usage_color(
                    format!("{cpu:.0}%"),
                    cpu,
                    thresholds.cpu_warn,
                    thresholds.cpu_crit
                )
            ));
        }

        if self.display.show_mem {
            let used_g = m.mem_used as f64 / 1e9;
            let total_g = m.mem_total as f64 / 1e9;
            let used_pct = if m.mem_total > 0 {
                m.mem_used as f64 / m.mem_total as f64 * 100.0
            } else {
                0.0
            };

            // Where pressure is available (macOS) it decides the color: used
            // memory sits near total on a healthy Mac because the kernel keeps
            // reclaimable pages resident, so coloring by used/total would show
            // red all day. Elsewhere, used/total is the best signal we have.
            let (level, warn, crit) = match m.mem_pressure {
                Some(p) => (p as f64, thresholds.pressure_warn, thresholds.pressure_crit),
                None => (used_pct, thresholds.mem_warn, thresholds.mem_crit),
            };

            let mut mem_parts = vec![
                muted("MEM"),
                format!(
                    "{}",
                    usage_color(format!("{used_g:.1}/{total_g:.0}G"), level, warn, crit)
                ),
            ];
            // Pressure gets the bar+percent idiom the rate-limit window uses, so
            // it reads as its own quantity: a bare "66%" next to "15.5/19G" would
            // look like the used-memory percentage, which is the exact confusion
            // pressure exists to clear up.
            if self.display.show_pressure
                && let Some(p) = m.mem_pressure
            {
                let frac = f64::from(p) / 100.0;
                mem_parts.push(format!("{}", usage_color(bar5(frac), level, warn, crit)));
                mem_parts.push(format!(
                    "{}",
                    usage_color(format!("{p:.0}%"), level, warn, crit)
                ));
            }
            segs.push(mem_parts.join(" "));
        }

        // Swap is the signal that memory is actually hurting: a Mac happily runs
        // with memory "full", but sustained swap means paging to disk.
        if self.display.show_swap && m.swap_total > 0 {
            let used_g = m.swap_used as f64 / 1e9;
            segs.push(format!(
                "{} {}",
                muted("SWAP"),
                usage_color(
                    human_bytes(m.swap_used),
                    used_g,
                    thresholds.swap_warn_gb,
                    thresholds.swap_crit_gb
                )
            ));
        }

        // Per-provider usage (each only if enabled and it actually has data).
        if self.display.show_claude {
            segs.extend(provider_segments("Claude", &m.claude, &self.display));
        }
        if self.display.show_codex {
            segs.extend(provider_segments("Codex", &m.codex, &self.display));
        }

        segs
    }
}

/// Build the segments for one provider from the configured display toggles.
fn provider_segments(label: &str, u: &ProviderUsage, display: &DisplayConfig) -> Vec<String> {
    let mut segs = Vec::new();
    if !u.present {
        return segs;
    }

    let mut usage_parts = Vec::new();
    if display.show_provider_labels {
        usage_parts.push(muted(label));
    }
    if display.show_cost {
        usage_parts.push(format!(
            "{}",
            format!("${:.2}", u.today_cost).bright_green()
        ));
    }
    if display.show_tokens {
        usage_parts.push(human_tokens(u.today_tokens));
    }
    let has_usage_segment = usage_parts.len() > usize::from(display.show_provider_labels);
    if has_usage_segment {
        segs.push(usage_parts.join(" · "));
    }

    // The rate-limit window. When the provider tells us the real quota used, the
    // bar and percent mean exactly that, color-coded so it's obvious when you're
    // close to the limit.
    //
    // When it doesn't, all we know locally is how much of the window has
    // *elapsed* - which says nothing about how much quota is left. So we show no
    // percentage at all and dim the bar: an estimate rendered like a quota reads
    // as "72% used" when the truth might be 12%. The reset time stays, because
    // that part of the estimate is sound.
    if display.show_window && u.block_active {
        let thresholds = &display.thresholds;
        let pct = u.block_elapsed_frac * 100.0;
        let mut window_parts = Vec::new();
        if display.show_provider_labels && !has_usage_segment {
            window_parts.push(muted(label));
        }
        window_parts.push(muted(&window_label(u.block_window_min)));

        if u.block_is_quota {
            window_parts.push(format!(
                "{}",
                usage_color(
                    bar5(u.block_elapsed_frac),
                    pct,
                    thresholds.window_warn,
                    thresholds.window_crit
                )
            ));
            if display.show_percent {
                window_parts.push(format!(
                    "{}",
                    usage_color(
                        format!("{pct:.0}%"),
                        pct,
                        thresholds.window_warn,
                        thresholds.window_crit
                    )
                ));
            }
        } else {
            window_parts.push(format!("{}", bar5(u.block_elapsed_frac).bright_black()));
        }

        window_parts.push(muted(&format!(
            "{} left",
            human_duration(u.block_remaining_min)
        )));
        segs.push(window_parts.join(" "));
    }

    segs
}

/// Byte counts for the swap segment: "0", "512M", "4.2G".
fn human_bytes(n: u64) -> String {
    let g = n as f64 / 1e9;
    if g >= 1.0 {
        format!("{g:.1}G")
    } else if n >= 1_000_000 {
        format!("{:.0}M", n as f64 / 1e6)
    } else if n == 0 {
        "0".to_string()
    } else {
        format!("{:.0}K", n as f64 / 1e3)
    }
}

fn human_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.0}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

/// A 5-cell progress bar for a 0..1 fraction.
fn bar5(frac: f64) -> String {
    let filled = (frac.clamp(0.0, 1.0) * 5.0).round() as usize;
    (0..5).map(|i| if i < filled { '▓' } else { '░' }).collect()
}

fn usage_color(text: String, pct: f64, warn: f64, crit: f64) -> colored::ColoredString {
    if pct >= crit {
        text.bright_red()
    } else if pct >= warn {
        text.yellow()
    } else {
        text.bright_green()
    }
}
