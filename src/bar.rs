//! Drawing the left-hand side of the bar: tab names and their markers.
//!
//! Kept free of `zellij_tile` so it builds and tests natively. The plugin maps
//! zellij's `TabInfo` onto [`TabView`] and hands the result here.

use std::collections::BTreeMap;
use unicode_width::UnicodeWidthChar;

use colored::Colorize;

use crate::activity::Tracker;
use crate::config::{DisplayConfig, Glyphs};
use crate::types::Board;

/// What the bar needs to know about one tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabView {
    pub position: usize,
    pub name: String,
    pub active: bool,
}

/// What a pane's program wants you to know, from zellij's attention state.
/// Ordered from least to most urgent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Attn {
    Working,
    Done,
    Failed,
    Waiting,
}

impl Attn {
    /// Map zellij's attention, given as the `as_str()` names of
    /// `PaneAttention::effective_status()` and `PaneAttention::source`, which
    /// already account for muting.
    ///
    /// "Working" that comes from a shell command (zellij's `track_commands`
    /// option) is left out: the running-command marker covers that, so the
    /// working icon stays about coding agents. New output, quiet and idle
    /// panes get no icon, like in zellij's own tab bar.
    pub fn from_zellij(status: &str, source: Option<&str>) -> Option<Attn> {
        match status {
            "needs_you" => Some(Attn::Waiting),
            "failed" => Some(Attn::Failed),
            "done" => Some(Attn::Done),
            "working" => match source {
                Some("shell_command" | "foreground_process" | "command_pane") => None,
                _ => Some(Attn::Working),
            },
            _ => None,
        }
    }

    pub fn glyph(self, glyphs: &Glyphs) -> String {
        match self {
            Attn::Working => format!("{}", glyphs.working.yellow()),
            Attn::Waiting => format!("{}", glyphs.waiting.bright_red()),
            Attn::Done => format!("{}", glyphs.done.bright_green()),
            Attn::Failed => format!("{}", glyphs.failed.red()),
        }
    }
}

/// The most urgent attention of each tab, from `(tab position, attention)`
/// for every pane.
pub fn tab_attention(
    panes: impl IntoIterator<Item = (usize, Option<Attn>)>,
) -> BTreeMap<usize, Attn> {
    let mut tabs: BTreeMap<usize, Attn> = BTreeMap::new();
    for (tab, attn) in panes {
        if let Some(attn) = attn {
            let slot = tabs.entry(tab).or_insert(attn);
            *slot = (*slot).max(attn);
        }
    }
    tabs
}

/// Render the tab strip.
///
/// The active tab never carries an attention icon: you are looking at it. The
/// running-command marker is different: it still matters on the tab you are
/// looking at, because it says the command has not finished yet.
pub fn render_tabs(
    tabs: &[TabView],
    attention: &BTreeMap<usize, Attn>,
    activity: &Tracker,
    pane_to_tab: &BTreeMap<u32, usize>,
    display: &DisplayConfig,
) -> String {
    tab_chips(tabs, attention, activity, pane_to_tab, display)
        .into_iter()
        .map(|(_, chip)| chip)
        .collect()
}

/// Each tab as drawn on the bar, with its position, left to right.
pub fn tab_chips(
    tabs: &[TabView],
    attention: &BTreeMap<usize, Attn>,
    activity: &Tracker,
    pane_to_tab: &BTreeMap<u32, usize>,
    display: &DisplayConfig,
) -> Vec<(usize, String)> {
    let running = &display.glyphs.running;
    let mut parts: Vec<(usize, String)> = Vec::new();
    for tab in tabs {
        let busy = display.show_activity && activity.tab_is_busy(tab.position, pane_to_tab);
        if tab.active {
            let label = if busy {
                format!(" {} {running} ", tab.name)
            } else {
                format!(" {} ", tab.name)
            };
            parts.push((tab.position, active_tab(&label)));
        } else {
            let mut chip = format!(" {}", tab.name.bold());
            if busy {
                chip.push_str(&format!(" {}", running.bright_cyan()));
            }
            if let Some(attn) = attention.get(&tab.position) {
                chip.push_str(&format!(" {}", attn.glyph(&display.glyphs)));
            }
            chip.push(' ');
            parts.push((tab.position, chip));
        }
    }
    parts
}

/// The position of the tab drawn at column `col`, from the left edge of the
/// bar, if any.
pub fn tab_at(chips: &[(usize, String)], col: usize) -> Option<usize> {
    let mut start = 0;
    for (position, chip) in chips {
        let end = start + visible_len(chip);
        if (start..end).contains(&col) {
            return Some(*position);
        }
        start = end;
    }
    None
}

/// The length of a rate-limit window, as the bar labels it: "5h", "7d",
/// "30d". 0 means unknown: Claude's and Codex's usual window is 5 hours.
pub fn window_label(minutes: f64) -> String {
    let minutes = if minutes > 0.0 { minutes } else { 300.0 };
    let hours = (minutes / 60.0).round() as u64;
    if hours >= 48 {
        format!("{}d", (minutes / 1440.0).round() as u64)
    } else {
        format!("{}h", hours.max(1))
    }
}

/// Time until the window resets: "45m", "3h05m", or "28d7h" past two days.
pub fn human_duration(minutes: f64) -> String {
    let total = minutes.max(0.0).round() as u64;
    let (d, h, m) = (total / 1440, total / 60 % 24, total % 60);
    if total >= 48 * 60 {
        format!("{d}d{h}h")
    } else if total >= 60 {
        format!("{}h{m:02}m", total / 60)
    } else {
        format!("{m}m")
    }
}

/// Count screen columns, skipping ANSI escape sequences (`\x1b[ … letter`).
/// An emoji such as 💬 takes two columns.
pub fn visible_len(s: &str) -> usize {
    let mut count = 0usize;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for c2 in chars.by_ref() {
                if c2.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            count += c.width().unwrap_or(0);
        }
    }
    count
}

/// Below this many columns, the pane title is left out: a few letters of it
/// would only look like noise.
pub const MIN_TITLE_COLS: usize = 10;

/// The active tab's label: bold true black on the terminal's green. True
/// black, not the palette's black: many terminals draw bold text of the
/// first 8 colors in their bright version, and bright black is a gray that
/// is hard to read on green. Written by hand, like `muted`, because the
/// `colored` crate turns a 24-bit color back into palette black when
/// `COLORTERM` is not set, and a zellij plugin has no `COLORTERM`.
pub fn active_tab(label: &str) -> String {
    format!("\x1b[1;42;38;2;0;0;0m{label}\x1b[0m")
}

/// The grey of labels and secondary text in the bar and in `cockpit-tree`.
/// A fixed light grey: the terminal's own dim style or bright black were too
/// dark to read on some dark backgrounds.
pub const MUTED: (u8, u8, u8) = (176, 180, 186);

/// `text` in the `MUTED` grey, as a 24-bit color escape. Written by hand:
/// the `colored` crate turns 24-bit colors into plain white unless
/// `COLORTERM` says the terminal supports them, and a zellij plugin has no
/// `COLORTERM`.
pub fn muted(text: &str) -> String {
    let (r, g, b) = MUTED;
    format!("\x1b[38;2;{r};{g};{b}m{text}\x1b[39m")
}

/// `title` cut to fit `width` columns, with "…" when cut. None when there is
/// no room for it. Pane titles come from the programs in the panes, so
/// characters that could change the terminal or reorder text are dropped.
pub fn fit_title(title: &str, width: usize) -> Option<String> {
    let title: String = title
        .chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    let title = title.trim();
    if title.is_empty() || width < MIN_TITLE_COLS {
        return None;
    }
    if visible_len(title) <= width {
        return Some(title.to_owned());
    }
    let mut out = String::new();
    let mut used = 0;
    for c in title.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        out.push(c);
        used += w;
    }
    let mut out = out.trim_end().to_owned();
    out.push('…');
    Some(out)
}

/// The first segment on the right of the bar: the status file's count,
/// as "tasks 57". None at 0, or with no count. The label comes from another
/// program, so it is cleaned and cut here too.
pub fn board_segment(board: Option<&Board>) -> Option<String> {
    let board = board.filter(|b| b.count > 0)?;
    let label = fit_title(&board.label, 20).unwrap_or_else(|| "tasks".to_owned());
    Some(format!(
        "{} {}",
        muted(&label),
        board.count.to_string().bright_yellow().bold()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Render, then drop the color codes, so a test reads the text the way a
    /// user sees it. Tests must not switch colors off with
    /// `colored::control::set_override`: that is global, and tests run in
    /// parallel, so one test would switch colors back on under another.
    fn plain(
        tabs: &[TabView],
        attention: &BTreeMap<usize, Attn>,
        activity: &Tracker,
        display: &DisplayConfig,
    ) -> String {
        strip_colors(&render_tabs(tabs, attention, activity, &panes(), display))
    }

    /// Drop ANSI escape sequences (`\x1b[ … letter`).
    fn strip_colors(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c2 in chars.by_ref() {
                    if c2.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    /// Pane 7 lives on tab 0, pane 8 on tab 1.
    fn panes() -> BTreeMap<u32, usize> {
        BTreeMap::from([(7, 0), (8, 1)])
    }

    fn tabs() -> Vec<TabView> {
        vec![
            TabView {
                position: 0,
                name: "edit".into(),
                active: false,
            },
            TabView {
                position: 1,
                name: "build".into(),
                active: true,
            },
        ]
    }

    /// A tracker with a command drawn in `pane`.
    fn running_in(pane: u32) -> Tracker {
        let mut tracker = Tracker::default();
        tracker.started(pane);
        for _ in 0..crate::activity::SHOW_AFTER_TICKS {
            tracker.tick();
        }
        tracker
    }

    fn config(pairs: &[(&str, &str)]) -> DisplayConfig {
        DisplayConfig::from_map(
            &pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
    }

    #[test]
    fn an_idle_bar_is_just_the_tab_names() {
        let out = plain(&tabs(), &BTreeMap::new(), &Tracker::default(), &config(&[]));
        assert_eq!(out, " edit  build ");
    }

    #[test]
    fn a_busy_inactive_tab_gets_the_marker() {
        let out = plain(&tabs(), &BTreeMap::new(), &running_in(7), &config(&[]));
        assert_eq!(out, " edit ▶  build ");
    }

    #[test]
    fn the_marker_shows_on_the_tab_you_are_looking_at() {
        // The whole point: attention hides itself on the focused tab, but a
        // running command still has not finished.
        let out = plain(&tabs(), &BTreeMap::new(), &running_in(8), &config(&[]));
        assert_eq!(out, " edit  build ▶ ");
    }

    #[test]
    fn a_tab_can_carry_both_a_marker_and_an_attention_icon() {
        let attention = BTreeMap::from([(0, Attn::Waiting)]);
        let out = plain(&tabs(), &attention, &running_in(7), &config(&[]));
        assert_eq!(out, " edit ▶ ●  build ");
    }

    #[test]
    fn attention_alone_still_renders() {
        let attention = BTreeMap::from([(0, Attn::Done)]);
        let out = plain(&tabs(), &attention, &Tracker::default(), &config(&[]));
        assert_eq!(out, " edit ✓  build ");
    }

    #[test]
    fn turning_activity_off_hides_the_marker_everywhere() {
        let display = config(&[("activity", "false")]);
        assert_eq!(
            plain(&tabs(), &BTreeMap::new(), &running_in(7), &display),
            " edit  build "
        );
        assert_eq!(
            plain(&tabs(), &BTreeMap::new(), &running_in(8), &display),
            " edit  build "
        );
    }

    #[test]
    fn ascii_and_custom_glyphs_reach_the_marker() {
        assert_eq!(
            plain(
                &tabs(),
                &BTreeMap::new(),
                &running_in(7),
                &config(&[("ascii", "true")])
            ),
            " edit >  build "
        );
        assert_eq!(
            plain(
                &tabs(),
                &BTreeMap::new(),
                &running_in(7),
                &config(&[("glyph_running", "RUN")])
            ),
            " edit RUN  build "
        );
    }

    #[test]
    fn attention_on_a_tab_with_no_panes_is_still_drawn() {
        // Attention is keyed by tab, activity by pane: a tab whose panes we
        // have not seen yet must still show its icon.
        let attention = BTreeMap::from([(0, Attn::Working)]);
        let out = plain(&tabs(), &attention, &Tracker::default(), &config(&[]));
        assert_eq!(out, " edit ◐  build ");
    }

    #[test]
    fn the_active_tab_never_carries_attention() {
        let attention = BTreeMap::from([(1, Attn::Waiting)]);
        let out = plain(&tabs(), &attention, &Tracker::default(), &config(&[]));
        assert_eq!(out, " edit  build ");
    }

    #[test]
    fn a_failed_tab_gets_its_glyph() {
        let attention = BTreeMap::from([(0, Attn::Failed)]);
        assert_eq!(
            plain(&tabs(), &attention, &Tracker::default(), &config(&[])),
            " edit ✗  build "
        );
        assert_eq!(
            plain(
                &tabs(),
                &attention,
                &Tracker::default(),
                &config(&[("ascii", "true")])
            ),
            " edit x  build "
        );
    }

    #[test]
    fn maps_zellij_attention() {
        assert_eq!(
            Attn::from_zellij("needs_you", Some("program_status")),
            Some(Attn::Waiting)
        );
        assert_eq!(
            Attn::from_zellij("needs_you", Some("bell")),
            Some(Attn::Waiting)
        );
        assert_eq!(Attn::from_zellij("failed", None), Some(Attn::Failed));
        assert_eq!(
            Attn::from_zellij("done", Some("program_status")),
            Some(Attn::Done)
        );
        assert_eq!(
            Attn::from_zellij("working", Some("program_status")),
            Some(Attn::Working)
        );
        // A shell command is the marker's job, not the working icon's.
        for source in ["shell_command", "foreground_process", "command_pane"] {
            assert_eq!(Attn::from_zellij("working", Some(source)), None);
        }
        for status in ["idle", "new_output", "quiet", "something_new"] {
            assert_eq!(Attn::from_zellij(status, None), None);
        }
    }

    #[test]
    fn a_tab_shows_its_most_urgent_pane() {
        let tabs = tab_attention([
            (0, Some(Attn::Working)),
            (0, Some(Attn::Waiting)),
            (0, Some(Attn::Done)),
            (1, Some(Attn::Done)),
            (1, Some(Attn::Failed)),
            (2, None),
            (3, Some(Attn::Working)),
        ]);
        assert_eq!(
            tabs,
            BTreeMap::from([(0, Attn::Waiting), (1, Attn::Failed), (3, Attn::Working)])
        );
    }

    #[test]
    fn the_window_is_labeled_by_its_length() {
        assert_eq!(window_label(300.0), "5h");
        assert_eq!(window_label(0.0), "5h");
        assert_eq!(window_label(10_080.0), "7d");
        assert_eq!(window_label(43_200.0), "30d");
    }

    #[test]
    fn long_waits_count_in_days() {
        assert_eq!(human_duration(45.0), "45m");
        assert_eq!(human_duration(185.0), "3h05m");
        assert_eq!(human_duration(47.0 * 60.0), "47h00m");
        // Codex's free plan: a 30-day window with 28 days left.
        assert_eq!(human_duration(40_782.8), "28d7h");
    }

    #[test]
    fn a_title_fits_its_room() {
        assert_eq!(fit_title("Design doc", 20).as_deref(), Some("Design doc"));
        assert_eq!(
            fit_title("Design doc PR info section", 12).as_deref(),
            Some("Design doc…")
        );
        // Too little room, or nothing to show.
        assert_eq!(fit_title("Design doc", MIN_TITLE_COLS - 1), None);
        assert_eq!(fit_title("   ", 40), None);
    }

    #[test]
    fn a_title_counts_wide_characters_and_drops_controls() {
        let fit = fit_title("#12 CI✓ 💬1 · Answer from the tree", 14).unwrap();
        assert!(visible_len(&fit) <= 14, "{fit}");
        assert_eq!(fit, "#12 CI✓ 💬1 ·…");
        assert_eq!(
            fit_title("evil\x1b[2J\u{202E} title", 40).as_deref(),
            Some("evil[2J title")
        );
    }

    #[test]
    fn visible_len_counts_an_emoji_as_two_columns() {
        assert_eq!(visible_len("💬2"), 3);
    }

    #[test]
    fn the_active_tab_is_true_black_on_green() {
        let chip = active_tab(" UISG ");
        assert!(chip.contains("38;2;0;0;0"));
        assert_eq!(visible_len(&chip), 6);
        assert_eq!(strip_colors(&chip), " UISG ");
    }

    #[test]
    fn a_click_finds_the_tab_under_it() {
        let chips = vec![
            (0, " ethernetIP ".to_owned()),
            (1, format!("{}", " UISG ".black().on_green())),
            (2, " #195 ● ".to_owned()),
        ];
        // " ethernetIP " is columns 0 to 11, " UISG " 12 to 17, " #195 ● " 18 to 25.
        assert_eq!(tab_at(&chips, 0), Some(0));
        assert_eq!(tab_at(&chips, 11), Some(0));
        assert_eq!(tab_at(&chips, 12), Some(1));
        assert_eq!(tab_at(&chips, 25), Some(2));
        // Past the last tab: the pane title or the metrics.
        assert_eq!(tab_at(&chips, 26), None);
        assert_eq!(tab_at(&[], 0), None);
    }

    #[test]
    fn the_tabs_are_the_chips_side_by_side() {
        let display = config(&[]);
        let pane_to_tab = panes();
        let activity = Tracker::default();
        let chips = tab_chips(&tabs(), &BTreeMap::new(), &activity, &pane_to_tab, &display);
        let joined: String = chips.iter().map(|(_, c)| c.as_str()).collect();
        assert_eq!(
            joined,
            render_tabs(&tabs(), &BTreeMap::new(), &activity, &pane_to_tab, &display)
        );
        let positions: Vec<usize> = chips.iter().map(|(p, _)| *p).collect();
        assert_eq!(
            positions,
            tabs().iter().map(|t| t.position).collect::<Vec<_>>()
        );
    }

    #[test]
    fn visible_len_ignores_color_codes() {
        // Bold green "edit", written out: `colored` would only emit codes
        // when the global override is on.
        assert_eq!(visible_len("\x1b[1;32medit\x1b[0m"), 4);
        assert_eq!(strip_colors("\x1b[1;32medit\x1b[0m"), "edit");
    }

    #[test]
    fn visible_len_counts_the_marker_as_one_column() {
        assert_eq!(visible_len(" edit ▶ "), 8);
    }

    fn board(label: &str, count: u64) -> Board {
        Board {
            label: label.to_owned(),
            count,
        }
    }

    #[test]
    fn the_board_segment_shows_its_count() {
        let seg = board_segment(Some(&board("tasks", 57))).unwrap();
        assert_eq!(strip_colors(&seg), "tasks 57");
        assert_eq!(visible_len(&seg), 8);
    }

    #[test]
    fn the_board_segment_is_left_out_at_0() {
        assert_eq!(board_segment(Some(&board("tasks", 0))), None);
        assert_eq!(board_segment(None), None);
    }

    #[test]
    fn the_board_label_is_cleaned_and_cut() {
        let seg = board_segment(Some(&board("ta\x1b[2Jsks", 3))).unwrap();
        assert_eq!(strip_colors(&seg), "ta[2Jsks 3");
        let seg = board_segment(Some(&board(&"x".repeat(30), 3))).unwrap();
        assert_eq!(strip_colors(&seg), format!("{}… 3", "x".repeat(19)));
        // A label too short to keep still gives a count with a name.
        let seg = board_segment(Some(&board("", 3))).unwrap();
        assert_eq!(strip_colors(&seg), "tasks 3");
    }
}
