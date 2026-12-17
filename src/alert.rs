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

    /// The words the agent prints when the limit stops it, as its logs
    /// record them. Claude Code 2.1.319 to 2.1.346: "You've hit your 5-hour
    /// limit · resets 3:20pm (America/Toronto)". Its weekly limit says
    /// "weekly limit" and is left out: a 5-hour reset does not clear it.
    /// Codex: "You've hit your usage limit. Visit ... or try again at ...".
    /// The match starts after "You've", which comes with a straight or a
    /// curly apostrophe.
    fn limit_words(self) -> &'static str {
        match self {
            Provider::Claude => "hit your 5-hour limit",
            Provider::Codex => "hit your usage limit",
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
}

impl Reading {
    /// The quota in `usage`, if it is real quota of an open window.
    pub fn from_usage(usage: &ProviderUsage, now: i64) -> Option<Reading> {
        (usage.block_active
            && usage.block_is_quota
            && usage.block_elapsed_frac > 0.0
            && usage.block_resets_at > now)
            .then(|| Reading {
                used_frac: usage.block_elapsed_frac,
                resets_at: usage.block_resets_at,
                window_min: usage.block_window_min.round().max(0.0) as u32,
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

/// `usage-alerts.json`: one window per provider.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub claude: Option<Window>,
    pub codex: Option<Window>,
}

impl State {
    pub fn window_mut(&mut self, provider: Provider) -> &mut Option<Window> {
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

/// Take one reading of a window into `window`, and say what to send.
///
/// - Each level is sent once per window. A reading that jumps over several
///   levels sends one event, for the highest, and marks them all as sent.
/// - The window is over once its reset time passed, or once a reading names
///   another window, for example when the provider resets early. If it
///   reached a level or 100%, a `Reset` is due: the caller then looks for
///   the panes the limit stopped. A new window starts with nothing sent.
/// - No levels: alerts are off, nothing changes.
pub fn step(
    window: &mut Option<Window>,
    reading: Option<Reading>,
    levels: &[u32],
    now: i64,
) -> Vec<Due> {
    let mut due = Vec::new();
    if levels.is_empty() {
        return due;
    }
    if let Some(w) = window.as_ref()
        && now >= w.resets_at
    {
        let hit = w.peak >= 1.0;
        if (hit || !w.sent.is_empty()) && now - w.resets_at < RESET_LATE_MAX_SECS {
            due.push(Due::Reset {
                resets_at: w.resets_at,
                window_min: w.window_min,
                hit,
            });
        }
        *window = None;
    }
    let Some(r) = reading.filter(|r| r.used_frac > 0.0 && r.resets_at > now) else {
        return due;
    };
    let w = match window {
        Some(w) if (r.resets_at - w.resets_at).abs() <= SAME_WINDOW_SECS => {
            // The latest reset time any reading gave, so the reset event never
            // comes before the real reset.
            w.resets_at = w.resets_at.max(r.resets_at);
            w
        }
        old => {
            // Another window while this one has not reset yet: it ended
            // early. Its stopped panes can go on now.
            if let Some(w) = old.as_ref()
                && (w.peak >= 1.0 || !w.sent.is_empty())
            {
                due.push(Due::Reset {
                    resets_at: w.resets_at,
                    window_min: w.window_min,
                    hit: w.peak >= 1.0,
                });
            }
            old.insert(Window {
                resets_at: r.resets_at,
                window_min: r.window_min,
                ..Window::default()
            })
        }
    };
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

/// True when `screen`, the text of a pane, shows the line the agent prints
/// when the limit stops it.
pub fn shows_limit(provider: Provider, screen: &str) -> bool {
    let words = provider.limit_words();
    screen.lines().any(|l| l.to_lowercase().contains(words))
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
            panes: None,
        }),
        Due::Reset {
            resets_at,
            window_min,
            hit,
        } => {
            if !hit && panes.is_empty() {
                return None;
            }
            panes.sort_by(|a, b| (&a.session, a.pane_id).cmp(&(&b.session, b.pane_id)));
            let message = match panes.len() {
                0 => format!("{} limit reset", p.label()),
                1 => format!("{} limit reset: 1 pane can go on", p.label()),
                n => format!("{} limit reset: {n} panes can go on", p.label()),
            };
            Some(Notice {
                event: "usage_reset",
                message,
                provider: p.name(),
                level: None,
                used_percent: None,
                resets_at,
                window_minutes: window_min,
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
        Some(Reading {
            used_frac: used,
            resets_at,
            window_min: 300,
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
        let mut w = None;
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
        let mut w = None;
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
        let mut w = None;
        assert_eq!(
            levels_of(&step(&mut w, read(0.97, RESETS), LEVELS, NOW)),
            [95]
        );
        assert_eq!(w.as_ref().unwrap().sent, [80, 95]);
        assert!(step(&mut w, read(0.97, RESETS), LEVELS, NOW + 1).is_empty());
    }

    #[test]
    fn what_was_sent_survives_a_save_and_a_new_helper() {
        let mut state = State::default();
        step(
            state.window_mut(Provider::Claude),
            read(0.85, RESETS),
            LEVELS,
            NOW,
        );
        let saved = serde_json::to_string(&state).unwrap();
        let mut again: State = serde_json::from_str(&saved).unwrap();
        assert!(
            step(
                again.window_mut(Provider::Claude),
                read(0.85, RESETS),
                LEVELS,
                NOW + 3
            )
            .is_empty()
        );
        // Each provider has its own window.
        assert_eq!(
            levels_of(&step(
                again.window_mut(Provider::Codex),
                read(0.85, RESETS),
                LEVELS,
                NOW + 3
            )),
            [80]
        );
    }

    #[test]
    fn a_reset_time_that_moves_a_little_is_the_same_window() {
        let mut w = None;
        step(&mut w, read(0.85, RESETS), LEVELS, NOW);
        assert!(step(&mut w, read(0.86, RESETS + 2), LEVELS, NOW + 600).is_empty());
        assert!(step(&mut w, read(0.86, RESETS - 1), LEVELS, NOW + 1200).is_empty());
        // The latest reset time wins.
        assert_eq!(w.as_ref().unwrap().resets_at, RESETS + 2);
    }

    #[test]
    fn a_new_window_starts_over() {
        let mut w = None;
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
        assert_eq!(w.as_ref().unwrap().resets_at, next);
    }

    #[test]
    fn an_early_reset_ends_the_old_window() {
        let mut w = None;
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
        assert_eq!(w.as_ref().unwrap().resets_at, next);
        // The old reset time passing later sends nothing more.
        assert!(step(&mut w, read(0.1, next), LEVELS, RESETS + 1).is_empty());

        // A quiet old window ends with no event.
        let mut w = None;
        step(&mut w, read(0.4, RESETS), LEVELS, NOW);
        assert!(step(&mut w, read(0.1, next), LEVELS, NOW + 60).is_empty());
    }

    #[test]
    fn a_window_that_hit_its_limit_sends_a_reset_once() {
        let mut w = None;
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
        assert!(w.is_none());
        assert!(step(&mut w, None, LEVELS, RESETS + 5).is_empty());
    }

    #[test]
    fn a_quiet_window_or_a_late_reset_sends_nothing() {
        let mut w = None;
        step(&mut w, read(0.4, RESETS), LEVELS, NOW);
        assert!(step(&mut w, None, LEVELS, RESETS + 1).is_empty());

        let mut w = None;
        step(&mut w, read(1.0, RESETS), LEVELS, NOW);
        // No helper ran at the reset: two hours later it is old news.
        assert!(step(&mut w, None, LEVELS, RESETS + 7200).is_empty());
        assert!(w.is_none());
    }

    #[test]
    fn a_stale_or_empty_reading_is_ignored() {
        let mut w = None;
        assert!(step(&mut w, read(0.9, NOW - 1), LEVELS, NOW).is_empty());
        assert!(step(&mut w, read(0.0, RESETS), LEVELS, NOW).is_empty());
        assert!(w.is_none());
    }

    #[test]
    fn other_levels() {
        let mut w = None;
        assert_eq!(
            levels_of(&step(&mut w, read(0.6, RESETS), &[50], NOW)),
            [50]
        );
        assert!(step(&mut w, read(0.99, RESETS), &[50], NOW + 1).is_empty());
    }

    #[test]
    fn no_levels_turns_it_off() {
        let mut w = None;
        assert!(step(&mut w, read(1.0, RESETS), &[], NOW).is_empty());
        assert!(w.is_none());
        let mut w = Some(Window {
            resets_at: RESETS,
            window_min: 300,
            sent: vec![80],
            peak: 1.0,
        });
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
        assert_eq!(Reading::from_usage(&u, NOW), read(0.85, RESETS));
        u.block_is_quota = false;
        assert_eq!(Reading::from_usage(&u, NOW), None);
        u.block_is_quota = true;
        u.block_resets_at = 0;
        assert_eq!(Reading::from_usage(&u, NOW), None);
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
        let n = notice(&pending, Vec::new(), at).unwrap();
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
        let n = notice(&pending, vec![pane("work", 9), pane("work", 2)], at).unwrap();
        assert_eq!(
            serde_json::to_value(&n).unwrap(),
            serde_json::json!({
                "event": "usage_reset",
                "message": "Codex limit reset: 2 panes can go on",
                "provider": "codex",
                "resets_at": RESETS,
                "window_minutes": 43_200,
                "panes": [
                    {"session": "work", "tab": "api", "pane_id": 2, "pane_title": null, "folder": "/home/me/code/api"},
                    {"session": "work", "tab": "api", "pane_id": 9, "pane_title": null, "folder": "/home/me/code/api"},
                ],
            })
        );
        // Never at 100%, and no pane stopped: nothing to say.
        assert_eq!(notice(&pending, Vec::new(), at), None);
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
            notice(&hit, Vec::new(), at).unwrap().message,
            "Codex limit reset"
        );
    }

    #[test]
    fn window_names() {
        assert_eq!(window_name(300), "5-hour");
        assert_eq!(window_name(10_080), "7-day");
        assert_eq!(window_name(90), "90-minute");
    }
}
