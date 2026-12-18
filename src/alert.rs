//! Usage alerts: tell the notify hook when the used share of a rate-limit
//! window passes a level, and when a window that hit its limit resets.
//!
//! `cockpit-helper` calls `step` on every tick, under a lock, with the real
//! quota of each window. It saves what was sent in `usage-alerts.json`, so a
//! new helper, or a helper of another zellij session, never sends it again.
//! Then a detached `cockpit-helper notify` runs the hook, so the bar never
//! waits on it. This file holds the pure parts.

use serde::{Deserialize, Serialize};

use crate::types::ProviderUsage;

/// Two readings of the same window can give reset times a little apart.
/// Further apart than this, it is another window.
const SAME_WINDOW_SECS: i64 = 600;
/// A reset found later than this, for example because no zellij session ran
/// at the time, is old news: it sends nothing.
const RESET_LATE_MAX_SECS: i64 = 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Claude, Provider::Codex];

    /// The `provider` field of the hook JSON, and the app name of its panes.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Codex => "Codex",
        }
    }

    /// How the line the agent prints when the limit stops it begins, as its
    /// logs record it, in lower case. Claude Code 2.1.319 to 2.1.346:
    /// "You've hit your 5-hour limit · resets 3:20pm (America/Toronto)". Its
    /// weekly limit says "weekly limit" and is left out: a 5-hour reset does
    /// not clear it. Codex: "You've hit your usage limit. Visit ... or try
    /// again at ...".
    fn limit_line(self) -> &'static str {
        match self {
            Provider::Claude => "you've hit your 5-hour limit",
            Provider::Codex => "you've hit your usage limit",
        }
    }

    /// What can come before that line on its row. Claude Code puts its
    /// errors under the prompt, after `⎿`. Codex logs it after `ERROR:`,
    /// and its screen marks an error with `■`.
    fn line_marks(self) -> &'static [&'static str] {
        match self {
            Provider::Claude => &["⎿"],
            Provider::Codex => &["error:", "■"],
        }
    }
}

/// The real quota of a window right now. Never the time-elapsed estimate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// Share of the quota used, 0..1.
    pub used_frac: f64,
    /// When the window resets, as Unix time.
    pub resets_at: i64,
    pub window_min: u32,
    /// When the provider gave this number, as Unix time.
    pub at: i64,
}

impl Reading {
    /// The quota in `usage`, read at `at`, if it is real quota of an open
    /// window.
    pub fn from_usage(usage: &ProviderUsage, at: i64, now: i64) -> Option<Reading> {
        (usage.block_active && usage.block_is_quota && usage.block_resets_at > now).then(|| {
            Reading {
                used_frac: usage.block_elapsed_frac,
                resets_at: usage.block_resets_at,
                window_min: usage.block_window_min.round().max(0.0) as u32,
                at,
            }
        })
    }
}

/// What was sent for one window. Saved between helper runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    pub resets_at: i64,
    pub window_min: u32,
    /// The levels already sent for this window.
    pub sent: Vec<u32>,
    /// The highest share seen, 0..1.
    pub peak: f64,
}

/// What one provider's alerts know: its window, and the newest reading taken.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub window: Option<Window>,
    /// `Reading::at` of the newest reading taken. An older one is dropped.
    pub seen_at: i64,
}

/// `usage-alerts.json`: one track per provider.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub claude: Track,
    pub codex: Track,
}

impl State {
    pub fn track_mut(&mut self, provider: Provider) -> &mut Track {
        match provider {
            Provider::Claude => &mut self.claude,
            Provider::Codex => &mut self.codex,
        }
    }
}

/// An event to send.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Due {
    /// The used share passed `level`.
    Level {
        level: u32,
        used_percent: u32,
        resets_at: i64,
        window_min: u32,
    },
    /// The window reset. `hit` is true when its quota reached 100%.
    Reset {
        resets_at: i64,
        window_min: u32,
        hit: bool,
    },
}

/// What `cockpit-helper` hands to the detached `cockpit-helper notify`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub provider: Provider,
    pub due: Due,
}

/// Take one reading of a window into `track`, and say what to send.
///
/// - Each level is sent once per window. A reading that jumps over several
///   levels sends one event, for the highest, and marks them all as sent.
/// - The window is over once its reset time passed, or once a reading names
///   another window, for example when the provider resets early. A reading
///   at 0% is enough for that. If it reached a level or 100%, a `Reset` is
///   due: the caller then looks for the panes the limit stopped. A reset
///   found more than an hour late sends nothing. A new window starts with
///   nothing sent.
/// - A reading older than one already taken is dropped. Two helpers can
///   read the cache in one order and take the lock in the other.
/// - No levels: alerts are off, nothing changes.
pub fn step(track: &mut Track, reading: Option<Reading>, levels: &[u32], now: i64) -> Vec<Due> {
    let mut due = Vec::new();
    if levels.is_empty() {
        return due;
    }
    // A newest reading in the future: the clock moved back. Start over.
    if track.seen_at > now {
        track.seen_at = 0;
    }
    let reading = reading.filter(|r| r.at >= track.seen_at);
    if let Some(r) = reading {
        track.seen_at = r.at;
    }
    let window = &mut track.window;
    if let Some(w) = window.as_ref()
        && now >= w.resets_at
    {
        if w.armed() && now - w.resets_at < RESET_LATE_MAX_SECS {
            due.push(w.reset());
        }
        *window = None;
    }
    let Some(r) = reading.filter(|r| r.resets_at > now) else {
        return due;
    };
    let same = window
        .as_ref()
        .is_some_and(|w| (r.resets_at - w.resets_at).abs() <= SAME_WINDOW_SECS);
    if !same && let Some(w) = window.take() {
        // Another window while this one has not reset yet: it ended early.
        // The new window started `window_min` before its reset, and the old
        // one ended before that.
        let ended_by = r.resets_at - i64::from(r.window_min) * 60;
        if w.armed() && now - ended_by < RESET_LATE_MAX_SECS {
            due.push(w.reset());
        }
    }
    // 0% ends the old window, above, but starts none: Claude then gives a
    // reset time that is only a placeholder, five hours from now.
    if r.used_frac <= 0.0 {
        return due;
    }
    let w = window.get_or_insert_with(|| Window {
        resets_at: r.resets_at,
        window_min: r.window_min,
        ..Window::default()
    });
    // The latest reset time any reading gave, so the reset event never
    // comes before the real reset.
    w.resets_at = w.resets_at.max(r.resets_at);
    w.peak = w.peak.max(r.used_frac);
    // A little slack, so 0.95 counts as 95%.
    let percent = r.used_frac * 100.0 + 1e-6;
    let crossed: Vec<u32> = levels
        .iter()
        .copied()
        .filter(|&l| f64::from(l) <= percent && !w.sent.contains(&l))
        .collect();
    if let Some(&level) = crossed.iter().max() {
        w.sent.extend(&crossed);
        w.sent.sort_unstable();
        due.push(Due::Level {
            level,
            used_percent: percent.floor().min(100.0) as u32,
            resets_at: w.resets_at,
            window_min: w.window_min,
        });
    }
    due
}

impl Window {
    /// Worth a reset event: it reached a level or 100%.
    fn armed(&self) -> bool {
        self.peak >= 1.0 || !self.sent.is_empty()
    }

    fn reset(&self) -> Due {
        Due::Reset {
            resets_at: self.resets_at,
            window_min: self.window_min,
            hit: self.peak >= 1.0,
        }
    }
}

/// True when `screen`, the text of a pane, shows the line the agent prints
/// when the limit stops it.
///
/// The line must start its row, after spaces and the agent's own mark, the
/// way the agent prints it. The same words inside other text, for example
/// an agent's reply that quotes them, do not count. A narrow pane can wrap
/// the line: the rows that follow a row that starts it are joined to it.
pub fn shows_limit(provider: Provider, screen: &str) -> bool {
    // Spaces do not count, so a row cut in a word or at a space joins the
    // same way. The apostrophe comes straight or curly.
    let squeeze = |text: &str| -> String {
        text.to_lowercase()
            .replace('’', "'")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    let line = squeeze(provider.limit_line());
    let rows: Vec<String> = screen.lines().map(squeeze).collect();
    rows.iter().enumerate().any(|(i, row)| {
        let start = provider
            .line_marks()
            .iter()
            .find_map(|mark| row.strip_prefix(&squeeze(mark)))
            .unwrap_or(row);
        // The row starts the line, or holds it whole and more.
        let begins = if start.len() <= line.len() {
            line.starts_with(start)
        } else {
            start.starts_with(&line)
        };
        if start.is_empty() || !begins {
            return false;
        }
        // The row starts the line. Join the next rows until it is whole.
        let mut joined = start.to_owned();
        for next in rows.iter().skip(i + 1).take(3) {
            if joined.len() >= line.len() {
                break;
            }
            joined.push_str(next);
        }
        joined.starts_with(&line)
    })
}

/// The running sessions in `zellij list-sessions --no-formatting`. Each line
/// is a name, then ` [Created 2m ago] ` and the state. A name can hold
/// spaces and brackets, so it ends at the last ` [Created `. An exited
/// session has no panes to read: it is left out.
pub fn running_sessions(list: &str) -> Vec<String> {
    list.lines()
        .filter_map(|l| l.rsplit_once(" [Created "))
        .filter(|(name, details)| !name.is_empty() && !details.contains("EXITED"))
        .map(|(name, _)| name.to_owned())
        .collect()
}

/// A pane the limit stopped, in a `usage_reset` event.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoppedPane {
    pub session: String,
    /// Null when zellij did not say.
    pub tab: Option<String>,
    pub pane_id: u32,
    /// Null when the pane has no title.
    pub pane_title: Option<String>,
    /// The pane's working folder. Null when zellij did not say.
    pub folder: Option<String>,
}

/// What the notify hook gets on its stdin for a usage event.
/// The README lists every field: keep both in step.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Notice {
    /// `usage_warning` or `usage_reset`.
    pub event: &'static str,
    pub message: String,
    pub provider: &'static str,
    /// `usage_warning` only: the level it passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
    /// `usage_warning` only: the share used now, in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<u32>,
    pub resets_at: i64,
    pub window_minutes: u32,
    /// `usage_reset` only: false when some sessions or panes could not be
    /// read, so `panes` may miss some.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panes_complete: Option<bool>,
    /// `usage_reset` only: the panes the limit stopped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panes: Option<Vec<StoppedPane>>,
}

/// The event for `pending`. For a reset, `panes` are the panes the limit
/// stopped. A reset of a window that never reached 100%, with no stopped
/// pane, is not worth a message: None. `clock` writes a reset time for a
/// person.
pub fn notice(
    pending: &Pending,
    mut panes: Vec<StoppedPane>,
    complete: bool,
    clock: impl Fn(i64) -> String,
) -> Option<Notice> {
    let p = pending.provider;
    match pending.due {
        Due::Level {
            level,
            used_percent,
            resets_at,
            window_min,
        } => Some(Notice {
            event: "usage_warning",
            message: format!(
                "{}: {used_percent}% of the {} limit used, resets at {}",
                p.label(),
                window_name(window_min),
                clock(resets_at)
            ),
            provider: p.name(),
            level: Some(level),
            used_percent: Some(used_percent),
            resets_at,
            window_minutes: window_min,
            panes_complete: None,
            panes: None,
        }),
        Due::Reset {
            resets_at,
            window_min,
            hit,
        } => {
            // When some panes could not be read, the list may miss the
            // stopped ones: the reset is news then too.
            if !hit && panes.is_empty() && complete {
                return None;
            }
            panes.sort_by(|a, b| (&a.session, a.pane_id).cmp(&(&b.session, b.pane_id)));
            let message = match (panes.len(), complete) {
                (0, true) => format!("{} limit reset", p.label()),
                (0, false) => format!("{} limit reset, some panes could not be read", p.label()),
                (1, _) => format!("{} limit reset: 1 pane can go on", p.label()),
                (n, _) => format!("{} limit reset: {n} panes can go on", p.label()),
            };
            Some(Notice {
                event: "usage_reset",
                message,
                provider: p.name(),
                level: None,
                used_percent: None,
                resets_at,
                window_minutes: window_min,
                panes_complete: Some(complete),
                panes: Some(panes),
            })
        }
    }
}

/// `5-hour`, `7-day`: the window's length, for a person.
fn window_name(minutes: u32) -> String {
    match minutes {
        0 => "rate".into(),
        m if m % 1440 == 0 => format!("{}-day", m / 1440),
        m if m % 60 == 0 => format!("{}-hour", m / 60),
        m => format!("{m}-minute"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const RESETS: i64 = NOW + 3600;
    const LEVELS: &[u32] = &[80, 95];

    fn read(used: f64, resets_at: i64) -> Option<Reading> {
        read_at(used, resets_at, NOW)
    }

    fn read_at(used: f64, resets_at: i64, at: i64) -> Option<Reading> {
        Some(Reading {
            used_frac: used,
            resets_at,
            window_min: 300,
            at,
        })
    }

    fn levels_of(due: &[Due]) -> Vec<u32> {
        due.iter()
            .filter_map(|d| match d {
                Due::Level { level, .. } => Some(*level),
                Due::Reset { .. } => None,
            })
            .collect()
    }

    #[test]
    fn crossing_each_level_sends_it_once() {
        let mut w = Track::default();
        assert!(step(&mut w, read(0.5, RESETS), LEVELS, NOW).is_empty());
        let due = step(&mut w, read(0.85, RESETS), LEVELS, NOW + 10);
        assert_eq!(
            due,
            vec![Due::Level {
                level: 80,
                used_percent: 85,
                resets_at: RESETS,
                window_min: 300
            }]
        );
        // The same window again, even many times: nothing more.
        for t in 0..5 {
            assert!(step(&mut w, read(0.86, RESETS), LEVELS, NOW + 20 + t).is_empty());
        }
        assert_eq!(
            levels_of(&step(&mut w, read(0.95, RESETS), LEVELS, NOW + 30)),
            [95]
        );
        assert!(step(&mut w, read(0.99, RESETS), LEVELS, NOW + 40).is_empty());
    }

    #[test]
    fn the_used_percent_is_not_one_short() {
        // 0.57 * 100 is 56.99999999999999 in floating point.
        let mut w = Track::default();
        let due = step(&mut w, read(0.57, RESETS), &[50], NOW);
        assert!(matches!(
            due[0],
            Due::Level {
                used_percent: 57,
                ..
            }
        ));
    }

    #[test]
    fn a_jump_over_two_levels_sends_the_highest_once() {
        let mut w = Track::default();
        assert_eq!(
            levels_of(&step(&mut w, read(0.97, RESETS), LEVELS, NOW)),
            [95]
        );
        assert_eq!(w.window.as_ref().unwrap().sent, [80, 95]);
        assert!(step(&mut w, read(0.97, RESETS), LEVELS, NOW + 1).is_empty());
    }

    #[test]
    fn what_was_sent_survives_a_save_and_a_new_helper() {
        let mut state = State::default();
        step(
            state.track_mut(Provider::Claude),
            read(0.85, RESETS),
            LEVELS,
            NOW,
        );
        let saved = serde_json::to_string(&state).unwrap();
        let mut again: State = serde_json::from_str(&saved).unwrap();
        assert!(
            step(
                again.track_mut(Provider::Claude),
                read(0.85, RESETS),
                LEVELS,
                NOW + 3
            )
            .is_empty()
        );
        // Each provider has its own window.
        assert_eq!(
            levels_of(&step(
                again.track_mut(Provider::Codex),
                read(0.85, RESETS),
                LEVELS,
                NOW + 3
            )),
            [80]
        );
    }

    #[test]
    fn a_reset_time_that_moves_a_little_is_the_same_window() {
        let mut w = Track::default();
        step(&mut w, read(0.85, RESETS), LEVELS, NOW);
        assert!(step(&mut w, read(0.86, RESETS + 2), LEVELS, NOW + 600).is_empty());
        assert!(step(&mut w, read(0.86, RESETS - 1), LEVELS, NOW + 1200).is_empty());
        // The latest reset time wins.
        assert_eq!(w.window.as_ref().unwrap().resets_at, RESETS + 2);
    }

    #[test]
    fn a_new_window_starts_over() {
        let mut w = Track::default();
        step(&mut w, read(0.96, RESETS), LEVELS, NOW);
        let next = RESETS + 5 * 3600;
        let due = step(&mut w, read(0.81, next), LEVELS, RESETS + 60);
        // The old window reached a level: its reset is due, then the new
        // window's own 80%.
        assert!(matches!(
            due[0],
            Due::Reset {
                resets_at: RESETS,
                hit: false,
                ..
            }
        ));
        assert_eq!(levels_of(&due), [80]);
        assert_eq!(w.window.as_ref().unwrap().resets_at, next);
    }

    #[test]
    fn an_early_reset_ends_the_old_window() {
        let mut w = Track::default();
        step(&mut w, read(1.0, RESETS), LEVELS, NOW);
        // The provider reset early: a reading names a new window an hour
        // before the old reset time.
        let next = NOW + 5 * 3600;
        let due = step(&mut w, read(0.1, next), LEVELS, RESETS - 3600);
        assert_eq!(
            due,
            vec![Due::Reset {
                resets_at: RESETS,
                window_min: 300,
                hit: true
            }]
        );
        assert_eq!(w.window.as_ref().unwrap().resets_at, next);
        // The old reset time passing later sends nothing more.
        assert!(step(&mut w, read(0.1, next), LEVELS, RESETS + 1).is_empty());

        // A quiet old window ends with no event.
        let mut w = Track::default();
        step(&mut w, read(0.4, RESETS), LEVELS, NOW);
        assert!(step(&mut w, read(0.1, next), LEVELS, NOW + 60).is_empty());
    }

    #[test]
    fn a_window_that_hit_its_limit_sends_a_reset_once() {
        let mut w = Track::default();
        step(&mut w, read(1.0, RESETS), LEVELS, NOW);
        assert!(step(&mut w, None, LEVELS, RESETS - 1).is_empty());
        assert_eq!(
            step(&mut w, None, LEVELS, RESETS),
            vec![Due::Reset {
                resets_at: RESETS,
                window_min: 300,
                hit: true
            }]
        );
        assert!(w.window.is_none());
        assert!(step(&mut w, None, LEVELS, RESETS + 5).is_empty());
    }

    #[test]
    fn a_quiet_window_or_a_late_reset_sends_nothing() {
        let mut w = Track::default();
        step(&mut w, read(0.4, RESETS), LEVELS, NOW);
        assert!(step(&mut w, None, LEVELS, RESETS + 1).is_empty());

        let mut w = Track::default();
        step(&mut w, read(1.0, RESETS), LEVELS, NOW);
        // No helper ran at the reset: two hours later it is old news.
        assert!(step(&mut w, None, LEVELS, RESETS + 7200).is_empty());
        assert!(w.window.is_none());
    }

    #[test]
    fn a_stale_or_empty_reading_is_ignored() {
        let mut w = Track::default();
        assert!(step(&mut w, read(0.9, NOW - 1), LEVELS, NOW).is_empty());
        assert!(step(&mut w, read(0.0, RESETS), LEVELS, NOW).is_empty());
        assert!(w.window.is_none());
    }

    #[test]
    fn other_levels() {
        let mut w = Track::default();
        assert_eq!(
            levels_of(&step(&mut w, read(0.6, RESETS), &[50], NOW)),
            [50]
        );
        assert!(step(&mut w, read(0.99, RESETS), &[50], NOW + 1).is_empty());
    }

    #[test]
    fn no_levels_turns_it_off() {
        let mut w = Track::default();
        assert!(step(&mut w, read(1.0, RESETS), &[], NOW).is_empty());
        assert!(w.window.is_none());
        let mut w = Track {
            window: Some(Window {
                resets_at: RESETS,
                window_min: 300,
                sent: vec![80],
                peak: 1.0,
            }),
            seen_at: 0,
        };
        assert!(step(&mut w, None, &[], RESETS + 1).is_empty());
    }

    #[test]
    fn only_real_quota_is_a_reading() {
        let mut u = ProviderUsage {
            block_active: true,
            block_is_quota: true,
            block_elapsed_frac: 0.85,
            block_window_min: 300.0,
            block_resets_at: RESETS,
            ..Default::default()
        };
        assert_eq!(Reading::from_usage(&u, NOW, NOW), read(0.85, RESETS));
        u.block_is_quota = false;
        assert_eq!(Reading::from_usage(&u, NOW, NOW), None);
        u.block_is_quota = true;
        u.block_resets_at = 0;
        assert_eq!(Reading::from_usage(&u, NOW, NOW), None);
    }

    #[test]
    fn finds_the_limit_line() {
        let claude = "> Fix it\n\n  ⎿  You've hit your 5-hour limit · resets 3:20pm (America/Toronto) · out of usage credits\n";
        assert!(shows_limit(Provider::Claude, claude));
        assert!(!shows_limit(Provider::Codex, claude));
        assert!(!shows_limit(
            Provider::Claude,
            "You've hit your weekly limit · resets Dec 7, 5am (America/Toronto)"
        ));
        assert!(!shows_limit(Provider::Claude, "● Done."));
        assert!(shows_limit(
            Provider::Codex,
            "■ You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage \
             to purchase more credits or try again at Sep 25th, 2026 3:45 PM."
        ));
    }

    #[test]
    fn a_limit_line_cut_over_two_rows_is_found() {
        // A narrow pane wraps the line, in the middle of a word or at a space.
        let cut_in_a_word = "> Fix it\n  ⎿  You've hit your 5-\nhour limit · resets 3:20pm\n";
        assert!(shows_limit(Provider::Claude, cut_in_a_word));
        let cut_at_a_space = "  ⎿  You've hit your\n     5-hour limit · resets 3:20pm\n";
        assert!(shows_limit(Provider::Claude, cut_at_a_space));
        let codex =
            "■ You’ve hit your usage\nlimit. Visit https://chatgpt.com/codex/settings/usage\n";
        assert!(shows_limit(Provider::Codex, codex));
    }

    #[test]
    fn a_quoted_limit_message_is_not_a_stop() {
        // The agent's own text, quoting the message.
        for screen in [
            "● The log says \"You've hit your 5-hour limit\", so I waited.",
            "  ⎿  grep found: You've hit your 5-hour limit · resets 3pm",
            "● Codex failed with\n  the words You've hit your 5-hour\n  limit in its log.",
            // Wide characters where the line would be cut: no panic.
            "you've hit your 5-h●●●●●●●●●●●●●●●●●●●●●●",
        ] {
            assert!(!shows_limit(Provider::Claude, screen), "{screen:?}");
        }
        assert!(!shows_limit(
            Provider::Codex,
            "● turn.failed with “You've hit your usage limit”; no final message"
        ));
    }

    #[test]
    fn the_real_limit_lines_are_a_stop() {
        // Claude Code under the prompt, and the bare row.
        assert!(shows_limit(
            Provider::Claude,
            "> Fix it\n\n  ⎿  You've hit your 5-hour limit · resets 10:20pm (America/Toronto)\n"
        ));
        assert!(shows_limit(
            Provider::Claude,
            "You've hit your 5-hour limit · resets 3:20pm (America/Toronto) · out of usage credits"
        ));
        // Codex, as its logs record it.
        assert!(shows_limit(
            Provider::Codex,
            "ERROR: You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage \
             to purchase more credits or try again at Sep 25th, 2026 3:45 PM."
        ));
        assert!(shows_limit(
            Provider::Codex,
            "You've hit your usage limit. Visit https://chatgpt.com/codex/settings/usage"
        ));
    }

    fn at(t: i64) -> String {
        format!("t{t}")
    }

    #[test]
    fn the_warning_json() {
        let pending = Pending {
            provider: Provider::Claude,
            due: Due::Level {
                level: 80,
                used_percent: 85,
                resets_at: RESETS,
                window_min: 300,
            },
        };
        let n = notice(&pending, Vec::new(), true, at).unwrap();
        assert_eq!(
            serde_json::to_value(&n).unwrap(),
            serde_json::json!({
                "event": "usage_warning",
                "message": format!("Claude: 85% of the 5-hour limit used, resets at t{RESETS}"),
                "provider": "claude",
                "level": 80,
                "used_percent": 85,
                "resets_at": RESETS,
                "window_minutes": 300,
            })
        );
    }

    #[test]
    fn the_reset_json_lists_the_panes() {
        let pane = |session: &str, id| StoppedPane {
            session: session.into(),
            tab: Some("api".into()),
            pane_id: id,
            pane_title: None,
            folder: Some("/home/me/code/api".into()),
        };
        let pending = Pending {
            provider: Provider::Codex,
            due: Due::Reset {
                resets_at: RESETS,
                window_min: 43_200,
                hit: false,
            },
        };
        let n = notice(&pending, vec![pane("work", 9), pane("work", 2)], true, at).unwrap();
        assert_eq!(
            serde_json::to_value(&n).unwrap(),
            serde_json::json!({
                "event": "usage_reset",
                "message": "Codex limit reset: 2 panes can go on",
                "provider": "codex",
                "resets_at": RESETS,
                "window_minutes": 43_200,
                "panes_complete": true,
                "panes": [
                    {"session": "work", "tab": "api", "pane_id": 2, "pane_title": null, "folder": "/home/me/code/api"},
                    {"session": "work", "tab": "api", "pane_id": 9, "pane_title": null, "folder": "/home/me/code/api"},
                ],
            })
        );
        // Never at 100%, and no pane stopped: nothing to say.
        assert_eq!(notice(&pending, Vec::new(), true, at), None);
        // At 100%, the reset is news even with no pane listed.
        let hit = Pending {
            due: Due::Reset {
                resets_at: RESETS,
                window_min: 300,
                hit: true,
            },
            ..pending
        };
        assert_eq!(
            notice(&hit, Vec::new(), true, at).unwrap().message,
            "Codex limit reset"
        );
    }

    #[test]
    fn a_new_window_at_zero_ends_the_old_one() {
        // Claude says 0% right after a reset, with a reset time five hours
        // out. Stopped panes use nothing, so 0% can last: it must be enough.
        let mut w = Track::default();
        step(&mut w, read(1.0, RESETS), LEVELS, NOW);
        let due = step(
            &mut w,
            read_at(0.0, NOW + 5 * 3600, NOW + 60),
            LEVELS,
            NOW + 60,
        );
        assert_eq!(
            due,
            vec![Due::Reset {
                resets_at: RESETS,
                window_min: 300,
                hit: true
            }]
        );
        // 0% starts no window: its reset time is only a placeholder.
        assert!(w.window.is_none());
        assert!(
            step(
                &mut w,
                read_at(0.0, NOW + 5 * 3600 + 60, NOW + 120),
                LEVELS,
                NOW + 120
            )
            .is_empty()
        );
    }

    #[test]
    fn an_early_reset_found_late_sends_nothing() {
        let mut w = Track::default();
        step(&mut w, read(1.0, NOW + 4 * 3600), LEVELS, NOW);
        // The new window started two hours ago: the old one ended by then.
        let due = step(
            &mut w,
            read_at(0.3, NOW + 3 * 3600, NOW + 60),
            LEVELS,
            NOW + 60,
        );
        assert!(due.is_empty(), "{due:?}");
        assert_eq!(w.window.as_ref().unwrap().resets_at, NOW + 3 * 3600);
    }

    #[test]
    fn an_older_reading_is_dropped() {
        // Two helpers: one took a newer reading of a new window first.
        let next = RESETS + 5 * 3600;
        let mut w = Track::default();
        step(&mut w, read_at(0.85, RESETS, NOW), LEVELS, NOW);
        step(&mut w, read_at(0.2, next, NOW + 600), LEVELS, NOW + 601);
        // The other one comes late, with the older reading of the old window.
        assert!(step(&mut w, read_at(0.85, RESETS, NOW), LEVELS, NOW + 602).is_empty());
        assert_eq!(w.window.as_ref().unwrap().resets_at, next);
        // The newer one again: still nothing.
        assert!(step(&mut w, read_at(0.2, next, NOW + 600), LEVELS, NOW + 603).is_empty());
    }

    #[test]
    fn a_clock_moved_back_does_not_freeze_the_readings() {
        let mut w = Track {
            window: None,
            seen_at: NOW + 86_400,
        };
        assert_eq!(
            levels_of(&step(&mut w, read(0.85, RESETS), LEVELS, NOW)),
            [80]
        );
    }

    #[test]
    fn a_reset_with_panes_that_could_not_be_read_says_so() {
        let pending = Pending {
            provider: Provider::Claude,
            due: Due::Reset {
                resets_at: RESETS,
                window_min: 300,
                hit: false,
            },
        };
        // A level was reached, and no pane could be read: say the reset,
        // and that the list may miss panes.
        let n = notice(&pending, Vec::new(), false, at).unwrap();
        assert_eq!(n.panes_complete, Some(false));
        assert_eq!(
            n.message,
            "Claude limit reset, some panes could not be read"
        );
        assert_eq!(notice(&pending, Vec::new(), true, at), None);
    }

    #[test]
    fn finds_the_running_sessions() {
        let list = "work [Created 2h ago] (current)\n\
                    old one [Created 3days ago] (EXITED - attach to resurrect)\n\
                    a [b] c [Created 5m ago] \n";
        assert_eq!(running_sessions(list), ["work", "a [b] c"]);
        assert!(running_sessions("").is_empty());
    }

    #[test]
    fn window_names() {
        assert_eq!(window_name(300), "5-hour");
        assert_eq!(window_name(10_080), "7-day");
        assert_eq!(window_name(90), "90-minute");
    }
}
