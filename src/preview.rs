//! The preview of `cockpit-tree`: the last lines of the selected pane.
//!
//! The text comes from `zellij action dump-screen`. Pure functions, so the
//! cutting and wrapping are tested without zellij.

use unicode_width::UnicodeWidthChar;

/// The useful part of a pane's screen, as lines.
///
/// - Control characters are dropped: the text comes from the program in the
///   pane, and an escape sequence in it must not reach our terminal.
/// - Claude Code's input box and the status lines under it are cut. They look
///   the same in every pane and would push the useful text out of view.
///   A permission dialog has no input box, so it stays.
/// - Blank lines at both ends go, and a run of blank lines becomes one.
pub fn screen_lines(dump: &str) -> Vec<String> {
    let mut lines: Vec<String> = dump
        .lines()
        .map(|line| {
            line.chars()
                .filter(|c| !c.is_control())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    if let Some(input_box) = input_box_start(&lines) {
        lines.truncate(input_box);
    }
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        let blank = line.is_empty();
        if blank && out.last().is_none_or(|l: &String| l.is_empty()) {
            continue;
        }
        out.push(line);
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out
}

/// Where Claude Code's input box starts: the rule right above the last line
/// that starts with the `❯` prompt. A numbered choice in a dialog
/// (`❯ 1. Yes`) is not the prompt.
fn input_box_start(lines: &[String]) -> Option<usize> {
    let rule = |l: &str| is_rule(l);
    let prompt = |l: &str| {
        l.strip_prefix('❯').is_some_and(|rest| {
            let rest = rest.trim_start();
            !(rest.starts_with(|c: char| c.is_ascii_digit()) && rest[1..].starts_with('.'))
        })
    };
    (1..lines.len())
        .rev()
        .find(|&i| prompt(&lines[i]) && rule(&lines[i - 1]))
        .map(|i| i - 1)
}

/// A line drawn across the screen with `─`, like the ones around Claude
/// Code's input box and dialogs.
fn is_rule(line: &str) -> bool {
    line.chars().count() >= 10 && line.chars().all(|c| c == '─')
}

/// Cut `lines` to fit `width` columns. A long line goes on over several rows,
/// broken at spaces, and its next rows line up under its text. A rule (a line
/// of `─`) is cut to the width instead: wrapped, it would leave a stray piece
/// of rule on the next row.
pub fn wrap(lines: &[String], width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for line in lines {
        if is_rule(line) {
            out.push(line.chars().take(width).collect());
        } else {
            wrap_line(line, width, &mut out);
        }
    }
    out
}

fn wrap_line(line: &str, width: usize, out: &mut Vec<String>) {
    let text = line.trim_start_matches(' ');
    let lead = line.len() - text.len();
    // Next rows start under the text, after a "● " or "- " marker, like
    // Claude Code wraps its own text. Never more than half the width.
    let marker = ["● ", "- ", "* "].iter().any(|m| text.starts_with(m));
    let hang = " ".repeat((lead + if marker { 2 } else { 0 }).min(width / 2));

    let mut row = " ".repeat(lead.min(width / 2));
    let mut used = row.len();
    let mut empty = true; // no word on this row yet
    for word in text.split(' ') {
        let w = str_width(word);
        if !empty && used + 1 + w > width {
            out.push(std::mem::replace(&mut row, hang.clone()));
            used = hang.len();
        } else if !empty {
            row.push(' ');
            used += 1;
        }
        if used + w <= width {
            row.push_str(word);
            used += w;
        } else {
            // A word longer than a row: break it where it has to.
            for c in word.chars() {
                let cw = c.width().unwrap_or(0);
                if used + cw > width && used > hang.len() {
                    out.push(std::mem::replace(&mut row, hang.clone()));
                    used = hang.len();
                }
                row.push(c);
                used += cw;
            }
        }
        empty = false;
    }
    out.push(row);
}

fn str_width(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// The last `height` rows, at the bottom like in the pane itself: blank rows
/// fill the top when there are fewer.
pub fn bottom(rows: Vec<String>, height: usize) -> Vec<String> {
    if rows.len() >= height {
        return rows[rows.len() - height..].to_vec();
    }
    let mut out = vec![String::new(); height - rows.len()];
    out.extend(rows);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    const RULE: &str = "────────────────────────────────────────";

    #[test]
    fn cuts_claude_codes_input_box_and_status_lines() {
        let dump = format!(
            "● I merged it.\n\n  I will mark the task done if both pass.\n\n\
             ✻ Waiting for 1 background agent   \n\n{RULE}\n❯ \n{RULE}\n  \
             me@desktop: game [Opus]\n  ⏵⏵ auto mode on\n"
        );
        assert_eq!(
            screen_lines(&dump),
            lines(
                "● I merged it.\n\n  I will mark the task done if both pass.\n\n\
                 ✻ Waiting for 1 background agent"
            )
        );
    }

    #[test]
    fn a_prompt_with_typed_text_is_still_the_input_box() {
        let dump = format!("● Done.\n{RULE}\n❯ merge it\n{RULE}\n  status\n");
        assert_eq!(screen_lines(&dump), lines("● Done."));
    }

    #[test]
    fn keeps_a_permission_dialog() {
        let dump = format!(
            "● Pushing.\n{RULE}\n Bash command\n\n   git push origin main\n\n \
             Do you want to proceed?\n ❯ 1. Yes\n   2. No\n\n Esc to cancel\n"
        );
        let out = screen_lines(&dump);
        assert!(out.contains(&" ❯ 1. Yes".to_owned()), "{out:?}");
        assert_eq!(out.last().unwrap(), " Esc to cancel");
    }

    #[test]
    fn a_choice_right_under_a_rule_is_not_the_prompt() {
        let dump = format!("● Pick one.\n{RULE}\n❯ 1. Yes\n  2. No\n");
        assert_eq!(screen_lines(&dump).len(), 4);
    }

    #[test]
    fn only_the_last_input_box_counts() {
        // An older box drawn in the scrollback, then text, then the real one.
        let dump = format!("{RULE}\n❯ old\n{RULE}\n● New text.\n{RULE}\n❯ \n{RULE}\n");
        assert_eq!(
            screen_lines(&dump),
            lines(&format!("{RULE}\n❯ old\n{RULE}\n● New text."))
        );
    }

    #[test]
    fn a_plain_shell_keeps_everything() {
        assert_eq!(
            screen_lines("\n\n$ ls\na  b\n\n\n\n$ \n\n"),
            lines("$ ls\na  b\n\n$")
        );
    }

    #[test]
    fn control_characters_never_reach_the_terminal() {
        let out = screen_lines("safe\x1b]0;evil\x07 text\x1b[2J\n");
        assert_eq!(out, vec!["safe]0;evil text[2J".to_owned()]);
        assert!(out[0].chars().all(|c| !c.is_control()));
    }

    #[test]
    fn wraps_at_spaces_and_lines_up_under_the_text() {
        assert_eq!(
            wrap(&lines("● I merged the change and rebuilt it."), 16),
            lines("● I merged the\n  change and\n  rebuilt it.")
        );
        assert_eq!(
            wrap(&lines("  - the four browser specs"), 14),
            lines("  - the four\n    browser\n    specs")
        );
        assert_eq!(wrap(&lines("short\n\nxy"), 10), lines("short\n\nxy"));
    }

    #[test]
    fn breaks_a_word_longer_than_a_row_and_counts_wide_characters_as_two() {
        assert_eq!(wrap(&lines("abcdefg"), 3), lines("abc\ndef\ng"));
        assert_eq!(wrap(&lines("ok 💬💬💬"), 4), lines("ok\n💬💬\n💬"));
        // A character wider than the panel still shows, alone on its row.
        assert_eq!(wrap(&lines("💬"), 1), lines("💬"));
    }

    #[test]
    fn no_row_is_wider_than_the_panel() {
        let text = lines(
            "● I merged the plain-words change into develop and rebuilt the game.\n  \
             - the four browser specs whose expected text changed, in Docker Chromium.\n\
             a/very/long/path/without/any/space/in/it/at/all/that/goes/on",
        );
        for width in 1..40 {
            for row in wrap(&text, width) {
                // A row may only overflow when one character is wider than the panel.
                assert!(str_width(&row) <= width.max(2), "{width}: {row:?}");
            }
        }
    }

    #[test]
    fn a_rule_is_cut_to_the_width_not_wrapped() {
        let rule = "─".repeat(12);
        assert_eq!(
            wrap(&[rule.clone(), "x".into()], 5),
            vec!["─".repeat(5), "x".into()]
        );
        // Short lines of ─ in the text are not rules, and wrap as text.
        assert_eq!(wrap(&lines("───"), 2), lines("──\n─"));
    }

    #[test]
    fn keeps_the_last_rows_at_the_bottom() {
        assert_eq!(bottom(lines("a\nb\nc"), 2), lines("b\nc"));
        assert_eq!(bottom(lines("a"), 3), vec!["", "", "a"]);
    }
}
