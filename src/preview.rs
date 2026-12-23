//! The preview of `cockpit-tree`: the last lines of the selected pane.
//!
//! The text comes from `zellij action dump-screen`. Pure functions, so the
//! cutting and wrapping are tested without zellij.

use std::collections::HashMap;
use std::ops::Range;

use unicode_width::UnicodeWidthChar;

use crate::link;

/// `text` without the characters that change how a terminal shows text:
/// - control characters, so an escape sequence cannot redraw or reconfigure
///   our terminal;
/// - bidirectional formatting characters, so text cannot be shown in another
///   order than it is, for example to make a command look like another one.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .collect()
}

/// The useful part of a pane's screen, as lines.
///
/// - Only `printable` text is kept: it comes from the program in the pane,
///   and must not change our terminal or how it shows text.
/// - Claude Code's input box and the status lines under it are cut. They look
///   the same in every pane and would push the useful text out of view.
///   A permission dialog has no input box, so it stays.
/// - A side panel on the right, like the one `/diff` opens, is cut.
/// - Blank lines at both ends go, and a run of blank lines becomes one.
pub fn screen_lines(dump: &str) -> Vec<String> {
    let (lines, panel) = main_lines_and_panel(dump);
    let mut lines: Vec<String> = lines
        .into_iter()
        .map(|line| line.trim_end().to_owned())
        .collect();
    if let Some(input_box) = input_box_start(&lines, panel) {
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

/// The `printable` lines of `dump`, without a side panel.
///
/// Claude Code can show a panel on the right, like the one `/diff` opens.
/// A `│` line splits it from the conversation, at the same column on every
/// row, often down to the bottom of a dialog. Its text is not part of the
/// conversation, and the `│` at the end of each row hides the rules a dialog
/// is made of. So each row that has the divider is cut before it.
fn main_lines(dump: &str) -> Vec<String> {
    main_lines_and_panel(dump).0
}

/// `main_lines`, and the display column of the side panel's divider, if
/// one was cut.
fn main_lines_and_panel(dump: &str) -> (Vec<String>, Option<usize>) {
    let lines: Vec<String> = dump.lines().map(printable).collect();
    let column = side_panel_column(&lines);
    match column {
        Some(column) => (
            lines.iter().map(|l| before_column(l, column)).collect(),
            Some(column),
        ),
        None => (lines, None),
    }
}

/// The characters a panel's divider is drawn with.
fn is_divider(c: char) -> bool {
    matches!(c, '│' | '├' | '┤' | '┼' | '┬' | '┴')
}

/// The display column of the side panel's divider, if `lines` have one.
///
/// The divider is the longest run of rows with a divider character at the
/// same column. It counts when it covers at least half of the rows, and at
/// least `MIN_ROWS`. A box or a table in the conversation is shorter. Columns
/// near the left edge do not count: a box's left side is not a panel. On a
/// tie, the rightmost column wins, so the least text is cut.
fn side_panel_column(lines: &[String]) -> Option<usize> {
    const MIN_ROWS: usize = 8;
    const MIN_COLUMN: usize = 20;
    let rows = lines.iter().rposition(|l| !l.trim().is_empty())? + 1;
    // For each column: the row after the run that goes on there, its length,
    // and the longest run so far.
    let mut runs: HashMap<usize, (usize, usize, usize)> = HashMap::new();
    for (row, line) in lines[..rows].iter().enumerate() {
        let mut column = 0;
        for c in line.chars() {
            if is_divider(c) && column >= MIN_COLUMN {
                let (next, length, longest) = runs.entry(column).or_default();
                *length = if *next == row { *length + 1 } else { 1 };
                *next = row + 1;
                *longest = (*longest).max(*length);
            }
            column += c.width().unwrap_or(0);
        }
    }
    runs.into_iter()
        .map(|(column, (_, _, longest))| (longest, column))
        .filter(|&(longest, _)| longest >= MIN_ROWS && longest * 2 >= rows)
        .max()
        .map(|(_, column)| column)
}

/// `line` up to display column `column`, when a divider is there.
fn before_column(line: &str, column: usize) -> String {
    let mut at = 0;
    for (i, c) in line.char_indices() {
        if at == column {
            return if is_divider(c) {
                line[..i].to_owned()
            } else {
                line.to_owned()
            };
        }
        at += c.width().unwrap_or(0);
        if at > column {
            break;
        }
    }
    line.to_owned()
}

/// Where Claude Code's input box starts. The box is a rule (or the rule
/// with the session's name, see `is_named_rule`), a line that starts with
/// the `❯` prompt, maybe more lines of typed text, then another
/// rule. Asking for both rules keeps other programs' output whole. A numbered
/// choice in a dialog (`❯ 1. Yes`, `❯ 10. Yes`) is not the prompt. Only a
/// side panel cuts the end of the rule with the name, so that rule runs up
/// to the panel's divider at column `panel`. A heading in the output stops
/// before it.
fn input_box_start(lines: &[String], panel: Option<usize>) -> Option<usize> {
    /// Lines of typed text a box can hold before its closing rule.
    const TYPED_LINES: usize = 8;
    let prompt = |l: &str| {
        l.strip_prefix('❯').is_some_and(|rest| {
            let rest = rest.trim_start();
            let number = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            !(number.len() < rest.len() && number.starts_with('.'))
        })
    };
    let closed = |i: usize| lines[i + 1..].iter().take(TYPED_LINES).any(|l| is_rule(l));
    (1..lines.len())
        .rev()
        .find(|&i| {
            let above = &lines[i - 1];
            // Beside a side panel, the real rule with the name ends right at
            // the divider, with no space before it: see the last line of
            // src/testdata/dialog-beside-diff-panel-claude-2.1.346-title-rule.txt.
            let cut_by_panel = panel.is_some_and(|column| str_width(above.trim_end()) >= column);
            let named = is_named_rule(above) || (cut_by_panel && is_end_cut_named_rule(above));
            prompt(&lines[i]) && (is_rule(above) || named) && closed(i)
        })
        .map(|i| i - 1)
}

/// A line drawn across the screen with `─`, like the ones around Claude
/// Code's input box and dialogs.
fn is_rule(line: &str) -> bool {
    line.chars().count() >= 10 && line.chars().all(|c| c == '─')
}

/// One row of the preview, and the links on it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    /// Parts of `text`, as byte ranges, and the URL each one opens. A URL
    /// wrapped over two rows has a part on each, and both open the whole URL.
    pub links: Vec<(Range<usize>, String)>,
}

impl Row {
    fn new(text: String) -> Row {
        Row {
            text,
            links: Vec::new(),
        }
    }

    /// Add `piece`, which starts at byte `from` of a line with `urls` in it.
    fn push(&mut self, piece: &str, from: usize, urls: &[(Range<usize>, &str)]) {
        let at = self.text.len();
        self.text.push_str(piece);
        let to = from + piece.len();
        for (url, target) in urls {
            let (start, end) = (url.start.max(from), url.end.min(to));
            if start >= end {
                continue;
            }
            let range = at + start - from..at + end - from;
            match self.links.last_mut() {
                Some((last, t)) if last.end == range.start && t == target => last.end = range.end,
                _ => self.links.push((range, (*target).to_owned())),
            }
        }
    }
}

/// Cut `lines` to fit `width` columns. A long line goes on over several rows,
/// broken at spaces, and its next rows line up under its text. A rule (a line
/// of `─`) is cut to the width instead: wrapped, it would leave a stray piece
/// of rule on the next row. A rule with the session's name keeps to one row
/// too (see `fit_named_rule`).
///
/// The URLs of each line become links, found before the wrap, so a URL cut
/// over two rows still opens the whole URL. A URL the program itself broke
/// over two lines cannot be put back together, and links only its parts.
pub fn wrap(lines: &[String], width: usize) -> Vec<Row> {
    let width = width.max(1);
    let mut out = Vec::new();
    // Under a dialog's cancel line, the rule with the name can be cut too.
    let mut under_cancel = false;
    for line in lines {
        let named = is_named_rule(line) || (under_cancel && is_cut_named_rule(line));
        if is_rule(line) {
            out.push(Row::new(line.chars().take(width).collect()));
        } else if named && str_width(line) > width {
            out.push(Row::new(fit_named_rule(line, width)));
        } else {
            wrap_line(line, width, &mut out);
        }
        let line = line.trim();
        under_cancel = is_cancel_line(line)
            || (under_cancel && (line.is_empty() || is_rule(line) || is_cut_named_rule(line)));
    }
    out
}

fn wrap_line(line: &str, width: usize, out: &mut Vec<Row>) {
    let urls: Vec<(Range<usize>, &str)> = link::find_urls(line)
        .into_iter()
        .map(|r| (r.clone(), &line[r]))
        .collect();
    let text = line.trim_start_matches(' ');
    let lead = line.len() - text.len();
    // Next rows start under the text, after a "● " or "- " marker, like
    // Claude Code wraps its own text. Never more than half the width.
    let marker = ["● ", "- ", "* "].iter().any(|m| text.starts_with(m));
    let hang = Row::new(" ".repeat((lead + if marker { 2 } else { 0 }).min(width / 2)));

    let mut row = Row::new(" ".repeat(lead.min(width / 2)));
    let mut used = row.text.len();
    let mut empty = true; // no word on this row yet
    let mut from = lead; // where `word` starts in `line`
    for word in text.split(' ') {
        let w = str_width(word);
        if !empty && used + 1 + w > width {
            out.push(std::mem::replace(&mut row, hang.clone()));
            used = hang.text.len();
        } else if !empty {
            row.text.push(' ');
            used += 1;
        }
        if used + w <= width {
            row.push(word, from, &urls);
            used += w;
        } else {
            // A word longer than a row: break it where it has to.
            for (i, c) in word.char_indices() {
                let cw = c.width().unwrap_or(0);
                if used + cw > width && used > hang.text.len() {
                    out.push(std::mem::replace(&mut row, hang.clone()));
                    used = hang.text.len();
                }
                row.push(&word[i..i + c.len_utf8()], from + i, &urls);
                used += cw;
            }
        }
        empty = false;
        from += word.len() + 1;
    }
    out.push(row);
}

fn str_width(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// The last `height` rows, at the bottom like in the pane itself: blank rows
/// fill the top when there are fewer.
pub fn bottom<T: Clone + Default>(rows: Vec<T>, height: usize) -> Vec<T> {
    if rows.len() >= height {
        return rows[rows.len() - height..].to_vec();
    }
    let mut out = vec![T::default(); height - rows.len()];
    out.extend(rows);
    out
}

/// A numbered choice that a pane waits on, like Claude Code's permission
/// dialogs. The same rules as Ori's `waiting.py`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    /// What to show above the choices: the title, the command or the file
    /// (at most `DIALOG_BODY_LINES`), and the question.
    pub lines: Vec<String>,
    pub choices: Vec<String>,
    /// The choice the `❯` cursor is on, from 0. The first when none shows it.
    pub selected: usize,
    /// Its top scrolled off the screen, with the `─` rule and the title.
    pub cut: bool,
    /// Everything between the rule and the cancel line. Two reads show the
    /// same dialog only when this is the same.
    block: Vec<String>,
}

/// Lines of the command or the file a dialog shows, before "…".
const DIALOG_BODY_LINES: usize = 12;

/// The last line of a dialog, with the keys it takes. Claude Code starts it
/// with "Esc to cancel", and from 2.1.341 on ends it with "esc to cancel".
fn is_cancel_line(line: &str) -> bool {
    line.to_lowercase().contains("esc to cancel")
}

/// The keys line of a question form (AskUserQuestion). It ends with "esc to
/// cancel" too, but its choices are not answered like a dialog's:
/// "↑/↓ to navigate · ←/→ to switch · enter to select · esc to cancel".
/// It says "space to toggle" on a question with boxes, and "enter to
/// submit" on "Type something else". A permission dialog says none of
/// these.
///
/// On "Next" it says "enter to confirm", and a narrow pane can leave only
/// "enter to confirm · esc to cancel". Other numbered prompts can say that
/// too, so it counts only under a form's tabs line: see `has_form_tabs`.
/// `lines[from..]` are the keys lines.
fn is_form_keys<S: AsRef<str>>(lines: &[S], from: usize) -> bool {
    let keys: Vec<&str> = lines[from..].iter().map(|l| l.as_ref().trim()).collect();
    let keys = keys.join(" ").to_lowercase();
    [
        "to navigate",
        "to switch",
        "to select",
        "to toggle",
        "to submit",
    ]
    .iter()
    .any(|k| keys.contains(k))
        || (keys.contains("to confirm") && has_form_tabs(&lines[..from]))
}

/// The first line under the last `─` rule is a form's tabs line: "Ask  Color
/// ✔   Toppings   Submit", or "Ask · Color".
fn has_form_tabs<S: AsRef<str>>(lines: &[S]) -> bool {
    let Some(rule) = lines.iter().rposition(|l| is_rule(l.as_ref().trim())) else {
        return false;
    };
    lines[rule + 1..]
        .iter()
        .map(|l| l.as_ref().trim())
        .find(|l| !l.is_empty())
        .is_some_and(|l| l.starts_with("Ask  ") || l.starts_with("Ask ·"))
}

/// The rule with the session's name that Claude Code 2.1.346 draws when the
/// session has one: "──── name ─", under a dialog and over the input box.
fn is_named_rule(line: &str) -> bool {
    line.starts_with('─') && line.ends_with(" ─")
}

/// The rule with the session's name, with its end cut by a side panel:
/// "──── Demo ti".
fn is_end_cut_named_rule(line: &str) -> bool {
    line.starts_with(&"─".repeat(10)) && !is_rule(line)
}

/// The rule with the session's name, as it can look under a dialog. A long
/// name in a narrow pane leaves no `─` before it, and a side panel can cut
/// its end. Only for the lines under a cancel line: other text can look
/// like this.
fn is_cut_named_rule(line: &str) -> bool {
    let line = line.trim();
    line.starts_with(&"─".repeat(10)) || line.ends_with(" ─")
}

/// A rule with the session's name in `width` columns: it loses `─` on its
/// left first, like Claude Code draws it in a narrower pane, then its end
/// is cut.
fn fit_named_rule(line: &str, width: usize) -> String {
    let text = line.trim_start_matches('─');
    let mut used = width.saturating_sub(str_width(text));
    let mut out = "─".repeat(used);
    for c in text.chars() {
        used += c.width().unwrap_or(0);
        if used > width {
            break;
        }
        out.push(c);
    }
    out
}

/// Where the cancel line of a dialog is. Under it can be blank lines, plain
/// rules, and one rule with the session's name, like Claude Code draws.
/// Anything else, like the input box or more output, means the dialog is
/// gone. A question form's keys line is no cancel line (see `is_form_keys`).
fn cancel_line_at<S: AsRef<str>>(lines: &[S]) -> Option<usize> {
    let (from, at) = keys_lines_at(lines)?;
    (is_cancel_line(lines[at].as_ref()) && !is_form_keys(&lines[..=at], from)).then_some(at)
}

/// The keys lines at the end of a dialog or a form, as the range
/// `from..=at`. Under them can be blank lines, plain rules, and one rule
/// with the session's name, like Claude Code draws.
fn keys_lines_at<S: AsRef<str>>(lines: &[S]) -> Option<(usize, usize)> {
    let mut named = false;
    let at = lines.iter().rposition(|l| {
        let l = l.as_ref().trim();
        if l.is_empty() || is_rule(l) {
            return false;
        }
        if !named && is_cut_named_rule(l) {
            named = true;
            return false;
        }
        true
    })?;
    // A narrow pane wraps a form's keys line, and the last line can be only
    // "esc to cancel". So read the keys up from the cancel line, until a
    // blank line or a choice.
    let from = lines[..at]
        .iter()
        .rposition(|l| {
            let l = l.as_ref().trim();
            l.is_empty() || choice(l).is_some()
        })
        .map_or(0, |b| b + 1);
    Some((from, at))
}

/// The dialog at the bottom of a pane's screen, if it waits on one.
///
/// A dialog is a `─` rule, a title, maybe the command or the file between
/// `╌` rules, a question, numbered choices, then the cancel line (see `is_cancel_line`).
/// A named session has a rule with its name under it (see `cancel_line_at`).
/// A question form is no dialog (see `is_form_keys`).
/// The command or the file can have lines that look like choices, so only
/// the lines after the last `╌` rule count.
pub fn dialog(dump: &str) -> Option<Dialog> {
    let mut lines: Vec<String> = main_lines(dump)
        .into_iter()
        .map(|line| line.trim().to_owned())
        .collect();
    lines.truncate(cancel_line_at(&lines)? + 1);
    let frame = |l: &str| l.chars().count() >= 10 && l.chars().all(|c| c == '╌');
    // A dialog taller than the pane has its top scrolled away, with the `─`
    // rule and the title. Claude Code draws on the alternate screen, so the
    // scrollback has nothing more. Its last `╌` rule still marks where the
    // command ends and the question starts.
    let rule = lines.iter().rposition(|l| is_rule(l));
    if rule.is_none() && !lines.iter().any(|l| frame(l)) {
        return None;
    }
    let block = lines[rule.map_or(0, |r| r + 1)..lines.len() - 1].to_vec();
    let frames: Vec<usize> = (0..block.len()).filter(|&i| frame(&block[i])).collect();
    let start = frames.last().map_or(0, |f| f + 1);
    let first = (start..block.len())
        .find(|&i| block[i].starts_with("1. ") || block[i].starts_with("❯ 1. "))?;
    let mut choices: Vec<String> = Vec::new();
    let mut selected = 0;
    for line in &block[first..] {
        // "↑ 11 more lines": the scrolled dialog says what is above.
        if is_more_lines(line) {
            continue;
        }
        match choice(line) {
            Some((number, text)) if number == choices.len() + 1 => {
                if line.starts_with('❯') {
                    selected = choices.len();
                }
                choices.push(text.to_owned());
            }
            _ => {
                // A long choice wraps on the next lines.
                if let (false, Some(last)) = (line.is_empty(), choices.last_mut()) {
                    if !(last.ends_with('-') || last.ends_with('/')) {
                        last.push(' ');
                    }
                    last.push_str(line);
                }
            }
        }
    }
    let (head, body, question): (&[String], &[String], &[String]) =
        match (rule, frames.first(), frames.last()) {
            // Scrolled: everything above the last `╌` rule is the end of
            // the command, and the title is gone.
            (None, _, Some(&fl)) => (&[], &block[..fl], &block[start..first]),
            (Some(_), Some(&f0), Some(&fl)) => (
                &block[..f0],
                if fl > f0 { &block[f0 + 1..fl] } else { &[] },
                &block[start..first],
            ),
            _ => (&block[..first], &[], &[]),
        };
    let mut body: Vec<String> = body.iter().filter(|l| !l.is_empty()).cloned().collect();
    if body.len() > DIALOG_BODY_LINES {
        if rule.is_some() {
            body.truncate(DIALOG_BODY_LINES);
            body.push("…".to_owned());
        } else {
            // Its start is off the screen already: keep the end, near the
            // question.
            body.drain(..body.len() - DIALOG_BODY_LINES);
            body.insert(0, "…".to_owned());
        }
    }
    let shown = head
        .iter()
        .chain(&body)
        .chain(question)
        .filter(|l| !l.is_empty() && !l.starts_with("Tip:"))
        .cloned()
        .collect();
    Some(Dialog {
        lines: shown,
        choices,
        selected,
        cut: rule.is_none(),
        block,
    })
}

impl Dialog {
    /// The keys that answer choice `number` (from 1), for `zellij action
    /// send-keys`. Up to 9 choices, its digit, like a person would press.
    /// From 10 choices on, a digit could be read as the start of "10", so
    /// the arrows move the cursor to the choice, then Enter picks it.
    pub fn keys_for(&self, number: usize) -> Option<Vec<String>> {
        let index = number.checked_sub(1).filter(|&i| i < self.choices.len())?;
        if self.choices.len() <= 9 {
            return Some(vec![number.to_string()]);
        }
        let (key, steps) = if index >= self.selected {
            ("Down", index - self.selected)
        } else {
            ("Up", self.selected - index)
        };
        let mut keys = vec![key.to_owned(); steps];
        keys.push("Enter".to_owned());
        Some(keys)
    }
}

/// The screen ends like a dialog, with the cancel line. When `dialog` finds
/// none there, its top scrolled off the screen: read the scrollback too.
pub fn ends_like_a_dialog(dump: &str) -> bool {
    cancel_line_at(&main_lines(dump)).is_some()
}

/// "↑ 11 more lines" or "↓ 1 more line", which a dialog taller than the
/// pane shows in place of what it scrolled away.
fn is_more_lines(line: &str) -> bool {
    let Some(rest) = line.strip_prefix(['↑', '↓']) else {
        return false;
    };
    let mut words = rest.split_whitespace();
    words.next().is_some_and(|n| n.parse::<u32>().is_ok())
        && words.next() == Some("more")
        && matches!(words.next(), Some("line" | "lines"))
        && words.next().is_none()
}

/// `1. Yes` or `❯ 1. Yes` as (1, "Yes").
fn choice(line: &str) -> Option<(usize, &str)> {
    let line = line.strip_prefix('❯').map_or(line, str::trim_start);
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let number = line[..digits].parse().ok()?;
    let rest = line[digits..].strip_prefix('.')?;
    let text = rest.trim_start();
    (text.len() < rest.len() && !text.is_empty()).then_some((number, text))
}

// ---- Question forms

/// A character on screen, and how it was drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    c: char,
    /// Reverse video: Claude Code draws the open tab of a form like this.
    reverse: bool,
    /// Dim: the "Type something else" placeholder of an empty text field.
    dim: bool,
}

/// The lines of `dump`, with escape sequences read and taken out. `dump`
/// comes from `zellij action dump-screen --ansi`, or without `--ansi`, then
/// nothing is reverse or dim. Only `printable` characters are kept.
fn styled_lines(dump: &str) -> Vec<Vec<Cell>> {
    let mut out = Vec::new();
    let (mut reverse, mut dim) = (false, false);
    for line in dump.lines() {
        let mut cells = Vec::new();
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\u{1b}' {
                if printable(c.encode_utf8(&mut [0; 4])).is_empty() {
                    continue;
                }
                cells.push(Cell { c, reverse, dim });
                continue;
            }
            match chars.next() {
                // CSI: parameters, then a final byte from @ to ~.
                Some('[') => {
                    let mut params = String::new();
                    for p in chars.by_ref() {
                        if ('@'..='~').contains(&p) {
                            if p == 'm' {
                                sgr(&params, &mut reverse, &mut dim);
                            }
                            break;
                        }
                        params.push(p);
                    }
                }
                // OSC, like a link: up to BEL or ESC \.
                Some(']') => {
                    while let Some(p) = chars.next() {
                        if p == '\u{7}' || (p == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        out.push(cells);
    }
    out
}

/// Apply the SGR parameters `params` ("1;7", "38;5;153", "") to the styles
/// a form needs.
fn sgr(params: &str, reverse: &mut bool, dim: &mut bool) {
    let mut codes = params
        .split([';', ':'])
        .map(|p| p.parse::<u32>().unwrap_or(0));
    while let Some(code) = codes.next() {
        match code {
            0 => (*reverse, *dim) = (false, false),
            2 => *dim = true,
            22 => *dim = false,
            7 => *reverse = true,
            27 => *reverse = false,
            // A colour: skip its arguments.
            38 | 48 | 58 => match codes.next() {
                Some(5) => {
                    codes.next();
                }
                Some(2) => {
                    codes.nth(2);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// `dump` without its escape sequences, like `dump-screen` without `--ansi`
/// gives it.
pub fn strip_ansi(dump: &str) -> String {
    let lines: Vec<String> = styled_lines(dump)
        .iter()
        .map(|cells| cells.iter().map(|cell| cell.c).collect())
        .collect();
    lines.join("\n")
}

/// The text of a line of cells.
fn text_of(cells: &[Cell]) -> String {
    cells.iter().map(|cell| cell.c).collect()
}

/// A question form of Claude Code (the AskUserQuestion tool), at the bottom
/// of a pane, as `form` reads it. It has one tab per question, and a last
/// tab to submit the answers. A form with one question has no last tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    /// The tabs, with the last one to submit when there is one.
    pub tabs: Vec<FormTab>,
    /// The open tab, from 0. None when the screen was read without styles.
    pub open: Option<usize>,
    /// The tab that lists the answers, with "Submit answers" and "Cancel".
    pub review: bool,
    /// The question, or on the review tab the answers, one per line.
    pub question: Vec<String>,
    pub choices: Vec<FormChoice>,
    /// The question takes several answers: each choice has a box.
    pub multi: bool,
    /// "Next", or "Submit" in a form with one question: the button under
    /// the choices of a question with boxes.
    pub button: Option<String>,
    pub cursor: FormCursor,
    /// The choice that opens a text field: "Type something else". Only on
    /// a question without boxes.
    pub other: Option<usize>,
    pub field: Field,
    /// The keys line, as one line.
    pub keys: String,
    /// The screen was read with its styles, see `styled_lines`.
    pub styled: bool,
    /// A hash of all the form's lines and of its open tab: two reads show
    /// the same form only when it is the same.
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormTab {
    pub name: String,
    /// It has a ✔: the question has an answer.
    pub answered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormChoice {
    pub text: String,
    /// The lines under it, like its description.
    pub detail: Vec<String>,
    /// Its box is checked. None on a question without boxes.
    pub checked: Option<bool>,
}

/// Where the `❯` cursor of a form is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormCursor {
    /// On a choice, from 0.
    Choice(usize),
    /// On the button, see `Form::button`.
    Button,
    /// Nowhere on screen.
    None,
}

/// The text field of "Type something else".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    /// Not open: the cursor is not on "Type something else".
    Closed,
    /// Open, and empty: it shows a dim "Type something else".
    Empty,
    /// Open, with this text in it.
    Text(String),
    /// Open, but the screen was read without styles: it shows "Type
    /// something else", empty or typed.
    Unknown,
}

/// What the last choice of a question shows before anything is typed.
pub const OTHER: &str = "Type something else";

/// The screen ends like a question form: with its keys line. `dump` can be
/// read with or without `--ansi`.
pub fn ends_like_a_form(dump: &str) -> bool {
    let lines: Vec<String> = main_lines(&strip_ansi(dump))
        .iter()
        .map(|l| l.trim().to_owned())
        .collect();
    keys_lines_at(&lines)
        .is_some_and(|(from, at)| is_cancel_line(&lines[at]) && is_form_keys(&lines[..=at], from))
}

/// The question form at the bottom of a pane's screen, if it shows one
/// that this reader fully knows. `dump` is best read with `--ansi`: the
/// open tab and an empty text field only show in the styles.
///
/// A form is a `─` rule, the tabs line ("Ask  Color ✔   Toppings   Submit",
/// or "Ask · Color" with one question), the question, the numbered choices
/// with their descriptions under them, maybe the button, then the keys line
/// (see `is_form_keys`). Anything else gives None: the tree then says to
/// open the pane, and never guesses.
pub fn form(dump: &str) -> Option<Form> {
    let styled = dump.contains('\u{1b}');
    let mut lines = styled_lines(dump);
    if let Some(column) = side_panel_column(&lines.iter().map(|l| text_of(l)).collect::<Vec<_>>()) {
        for line in &mut lines {
            let mut at = 0;
            if let Some(cut) = line.iter().position(|cell| {
                let here = at;
                at += cell.c.width().unwrap_or(0);
                here == column && is_divider(cell.c)
            }) {
                line.truncate(cut);
            }
        }
    }
    let text: Vec<String> = lines.iter().map(|l| text_of(l).trim().to_owned()).collect();
    let (from, at) = keys_lines_at(&text)?;
    let keys = text[from..=at].join(" ");
    if !is_cancel_line(&text[at]) || !is_form_keys(&text[..=at], from) {
        return None;
    }
    let rule = text[..from].iter().rposition(|l| is_rule(l))?;
    let body: Vec<usize> = (rule + 1..from).filter(|&i| !text[i].is_empty()).collect();
    let (&tabs_at, rest) = body.split_first()?;
    let (tabs, open) = form_tabs(&lines[tabs_at])?;
    let first = rest
        .iter()
        .position(|&i| choice(&text[i]).is_some_and(|(n, _)| n == 1))?;
    let question: Vec<String> = rest[..first]
        .iter()
        .map(|&i| text[i].strip_prefix("│ ").unwrap_or(&text[i]).to_owned())
        .collect();
    let mut choices: Vec<FormChoice> = Vec::new();
    let (mut cursor, mut button) = (FormCursor::None, None);
    let mut other_dim = false;
    for &i in &rest[first..] {
        let line = text[i].as_str();
        // A preview box beside the choices would mix into them.
        if line.chars().any(|c| {
            matches!(
                c,
                '│' | '┃' | '┌' | '┐' | '└' | '┘' | '╭' | '╮' | '╰' | '╯' | '├' | '┤'
            )
        }) {
            return None;
        }
        let on = line.starts_with('❯');
        if button.is_some() {
            return None;
        }
        match choice(line) {
            Some((n, label)) if n == choices.len() + 1 => {
                if on {
                    cursor = FormCursor::Choice(choices.len());
                }
                let (checked, label) = match label.strip_prefix("[ ] ") {
                    Some(rest) => (Some(false), rest),
                    None => match label.strip_prefix("[✔] ") {
                        Some(rest) => (Some(true), rest),
                        None => (None, label),
                    },
                };
                // The placeholder of an empty field is dim, typed text is
                // not. Skip the padding after it, like before a side panel.
                other_dim = label == OTHER
                    && lines[i]
                        .iter()
                        .rev()
                        .skip_while(|cell| cell.c.is_whitespace())
                        .take(OTHER.chars().count())
                        .all(|cell| cell.dim);
                choices.push(FormChoice {
                    text: label.to_owned(),
                    detail: Vec::new(),
                    checked,
                });
            }
            _ => {
                let name = line.trim_start_matches('❯').trim();
                if matches!(name, "Next" | "Submit") && choices.iter().all(|c| c.checked.is_some())
                {
                    if on {
                        cursor = FormCursor::Button;
                    }
                    button = Some(name.to_owned());
                    continue;
                }
                if on {
                    return None;
                }
                choices.last_mut()?.detail.push(line.to_owned());
            }
        }
    }
    let multi = choices.iter().all(|c| c.checked.is_some());
    if !multi && choices.iter().any(|c| c.checked.is_some()) {
        return None;
    }
    if multi != button.is_some() || choices.len() > 9 {
        return None;
    }
    let has_review_tab = tabs.len() > 1;
    let review = has_review_tab
        && choices.len() == 2
        && choices[0].text == "Submit answers"
        && choices[1].text == "Cancel"
        && open.is_none_or(|o| o + 1 == tabs.len());
    if open.is_some_and(|o| has_review_tab && o + 1 == tabs.len()) && !review {
        return None;
    }
    let last = choices.len() - 1;
    let on_last = cursor == FormCursor::Choice(last);
    let other = (!multi
        && !review
        && (choices[last].text == OTHER || (on_last && keys.contains("to submit"))))
    .then_some(last);
    let field = match other {
        Some(o) if on_last && keys.contains("to submit") => {
            let typed = std::iter::once(choices[o].text.clone())
                .chain(choices[o].detail.iter().cloned())
                .collect::<Vec<_>>()
                .join(" ");
            if choices[o].text != OTHER {
                Field::Text(typed)
            } else if !styled {
                Field::Unknown
            } else if other_dim && choices[o].detail.is_empty() {
                Field::Empty
            } else {
                Field::Text(typed)
            }
        }
        _ => Field::Closed,
    };
    let mut hash = Fnv::default();
    for &i in &body {
        hash.write(&text[i]);
    }
    hash.write(&keys);
    hash.write(&format!("{open:?}"));
    Some(Form {
        tabs,
        open,
        review,
        question,
        choices,
        multi,
        button,
        cursor,
        other,
        field,
        keys,
        styled,
        id: hash.hex(),
    })
}

/// The tabs of a form, and the open one when the styles show it.
/// "Ask  Color ✔   Toppings   Submit": the names are apart by two spaces or
/// more, and the open one is drawn in reverse video. "Ask · Color": a form
/// with one question.
fn form_tabs(cells: &[Cell]) -> Option<(Vec<FormTab>, Option<usize>)> {
    let line = text_of(cells);
    // Only the start is trimmed: `rest` must end where the line ends, so
    // the places below count right, even with padding after it.
    let rest = line.trim_start().strip_prefix("Ask")?;
    let tab = |name: &str| {
        let name = name.trim();
        match name.strip_suffix('✔') {
            Some(n) => FormTab {
                name: n.trim_end().to_owned(),
                answered: true,
            },
            None => FormTab {
                name: name.to_owned(),
                answered: false,
            },
        }
    };
    if let Some(name) = rest.trim_start().strip_prefix('·') {
        return Some((vec![tab(name)], Some(0)));
    }
    if !rest.starts_with("  ") {
        return None;
    }
    // Each name with where it is on the line, in characters: two tabs can
    // have the same name, so the open one is found by its place.
    let start = line.chars().count() - rest.chars().count();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut blanks = 2;
    for (i, c) in rest.chars().enumerate() {
        if c == ' ' {
            blanks += 1;
        } else {
            if blanks >= 2 {
                spans.push((start + i, start + i));
            }
            blanks = 0;
            if let Some(span) = spans.last_mut() {
                span.1 = start + i + 1;
            }
        }
    }
    let chars: Vec<char> = line.chars().collect();
    let tabs: Vec<FormTab> = spans
        .iter()
        .map(|&(from, to)| tab(&chars[from..to].iter().collect::<String>()))
        .collect();
    if tabs.len() < 2 || tabs.last()?.name != "Submit" {
        return None;
    }
    let open = match cells.iter().position(|cell| cell.reverse && cell.c != ' ') {
        None => None,
        Some(at) => Some(
            spans
                .iter()
                .position(|&(from, to)| (from..to).contains(&at))?,
        ),
    };
    Some((tabs, open))
}

impl Form {
    /// The open question and how many there are: (2, 3) for "question 2 of
    /// 3". None on the review tab, or when the open tab is not known.
    pub fn number(&self) -> Option<(usize, usize)> {
        let questions = if self.tabs.len() > 1 {
            self.tabs.len() - 1
        } else {
            1
        };
        match self.open {
            Some(o) if !self.review && o < questions => Some((o + 1, questions)),
            _ => None,
        }
    }

    /// The name of the open tab, when known.
    pub fn tab_name(&self) -> Option<&str> {
        self.open
            .and_then(|o| self.tabs.get(o))
            .map(|t| t.name.as_str())
    }

    /// The question takes typed text, with "Type something else".
    pub fn free_text(&self) -> bool {
        self.other.is_some()
    }

    /// Both show the same question: the same tab, text and choices. The
    /// cursor, the boxes, the ✔ on the tabs and the typed text can differ.
    pub fn same_question(&self, other: &Form) -> bool {
        let names = |f: &Form| f.tabs.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        let labels = |f: &Form| {
            f.choices
                .iter()
                .enumerate()
                .map(|(i, c)| (Some(i) != f.other).then(|| (c.text.clone(), c.checked.is_some())))
                .collect::<Vec<_>>()
        };
        names(self) == names(other)
            && self.open == other.open
            && self.review == other.review
            && self.question == other.question
            && self.multi == other.multi
            && self.button == other.button
            && self.other == other.other
            && labels(self) == labels(other)
    }
}

/// FNV-1a, 64 bits: a short id that stays the same from one build and one
/// run to the next, unlike `std`'s hasher.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    fn write(&mut self, text: &str) {
        for b in text.bytes().chain(*b"\n") {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn hex(&self) -> String {
        format!("{:016x}", self.0)
    }
}

impl Dialog {
    /// A hash of the dialog's lines, like `Form::id`.
    pub fn id(&self) -> String {
        let mut hash = Fnv::default();
        for line in &self.block {
            hash.write(line);
        }
        hash.hex()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    /// The text of the wrapped rows, without their links.
    fn wrapped(lines: &[String], width: usize) -> Vec<String> {
        wrap(lines, width).into_iter().map(|r| r.text).collect()
    }

    /// Each row's links, as (linked text, URL).
    fn links(rows: &[Row]) -> Vec<Vec<(&str, &str)>> {
        rows.iter()
            .map(|r| {
                r.links
                    .iter()
                    .map(|(range, url)| (&r.text[range.clone()], url.as_str()))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn urls_become_links_and_the_text_stays_the_same() {
        let line = lines("● See https://a.io/x. Or (https://b.io/y) now");
        let rows = wrap(&line, 80);
        assert_eq!(rows[0].text, line[0]);
        assert_eq!(
            links(&rows),
            vec![vec![
                ("https://a.io/x", "https://a.io/x"),
                ("https://b.io/y", "https://b.io/y")
            ]]
        );
        // No URL, no link.
        assert!(
            wrap(&lines("plain ftp://a.io text"), 80)[0]
                .links
                .is_empty()
        );
    }

    #[test]
    fn a_url_wrapped_over_rows_opens_the_whole_url_from_each_part() {
        let url = "https://github.com/o/r/actions/runs/123/job/456?pr=7";
        let rows = wrap(&[format!("  log is {url} ok")], 24);
        assert_eq!(
            rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            vec![
                "  log is",
                "  https://github.com/o/r",
                "  /actions/runs/123/job/",
                "  456?pr=7 ok"
            ]
        );
        assert_eq!(
            links(&rows),
            vec![
                vec![],
                vec![("https://github.com/o/r", url)],
                vec![("/actions/runs/123/job/", url)],
                vec![("456?pr=7", url)],
            ]
        );
    }

    #[test]
    fn links_survive_wide_characters_before_them() {
        let rows = wrap(&lines("日本 💬 https://a.io/x"), 40);
        assert_eq!(
            links(&rows),
            vec![vec![("https://a.io/x", "https://a.io/x")]]
        );
    }

    const RULE: &str = "────────────────────────────────────────";

    const BASH_DIALOG: &str = "● Bash(git push origin main)
────────────────────────────────────────
 Bash command
 Tip: auto mode handles these prompts for you
 Push the branch
╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
 git push origin main
╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
 Do you want to proceed?
 ❯ 1. Yes
   2. Yes, and don't ask again for git push commands in /home/x/probe-core/.claude/worktrees/agent-
      afe1
   3. No

 Esc to cancel · Tab to amend


";

    /// A dialog taller than the pane: Claude Code scrolled its top away, so
    /// the `─` rule, the title and the first `╌` rule are off the screen.
    const TALL_DIALOG: &str = " │ step one
 │ 1. not a choice
 │ step three
╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
 Rule Bash(rm *) from user settings overrides auto mode.

 Do you want to proceed?
 ❯ 1. Yes
   2. No
 ↑ 11 more lines
 Esc to cancel · Tab to amend · ctrl+x ctrl+k twice to stop background agents
";

    #[test]
    fn reads_a_dialog_whose_top_scrolled_away() {
        let d = dialog(TALL_DIALOG).unwrap();
        assert_eq!(d.choices, vec!["Yes", "No"]);
        assert_eq!(d.selected, 0);
        assert_eq!(
            d.lines,
            vec![
                "│ step one",
                "│ 1. not a choice",
                "│ step three",
                "Rule Bash(rm *) from user settings overrides auto mode.",
                "Do you want to proceed?",
            ]
        );
    }

    #[test]
    fn a_scrolled_dialog_keeps_the_end_of_a_long_command() {
        let body: String = (1..=20).map(|n| format!(" │ line {n}\n")).collect();
        let d = dialog(&format!(
            "{body}{}",
            TALL_DIALOG.split_once("step three\n").unwrap().1
        ))
        .unwrap();
        assert_eq!(d.lines.first().map(String::as_str), Some("…"));
        assert_eq!(d.lines[DIALOG_BODY_LINES].as_str(), "│ line 20");
        assert_eq!(d.choices, vec!["Yes", "No"]);
    }

    #[test]
    fn without_a_rule_or_a_frame_there_is_no_dialog() {
        assert_eq!(dialog(" 1. Yes\n 2. No\n Esc to cancel\n"), None);
    }

    const WRITE_DIALOG: &str = "────────────────────────────────────────
 Create file
 notes.md
╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
  1 1. not a choice
  2 beta
╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
 Do you want to create notes.md?
 ❯ 1. Yes
   2. Yes, allow all edits during this session (shift+tab)
   3. No

 Esc to cancel · Tab to amend
";

    #[test]
    fn reads_the_title_command_question_and_choices() {
        let d = dialog(BASH_DIALOG).unwrap();
        assert_eq!(
            d.lines,
            [
                "Bash command",
                "Push the branch",
                "git push origin main",
                "Do you want to proceed?"
            ]
        );
        assert_eq!(
            d.choices,
            [
                "Yes",
                "Yes, and don't ask again for git push commands in /home/x/probe-core/.claude/worktrees/agent-afe1",
                "No"
            ]
        );
    }

    /// Claude Code 2.1.341 and newer write "esc to cancel" in lowercase, at
    /// the end of the last line. This is a real screen of 2.1.346.
    #[test]
    fn reads_a_dialog_that_ends_with_esc_to_cancel_in_lowercase() {
        let screen = include_str!("testdata/dialog-claude-2.1.346.txt");
        assert!(ends_like_a_dialog(screen));
        let d = dialog(screen).unwrap();
        assert_eq!(
            d.lines,
            [
                "Bash command",
                "Create output directory path",
                "mkdir -p /tmp/demo-project/out/2.1.346",
                "Do you want to proceed?"
            ]
        );
        assert_eq!(
            d.choices,
            [
                "Yes",
                "Yes, and always allow access to /tmp/demo-project/out from this project",
                "Yes, and switch to auto mode · auto mode handles these prompts for you",
                "No"
            ]
        );
        assert_eq!(d.selected, 0);
    }

    /// A session with a name (`claude -n`, `/rename`, or a fork) gets a `─`
    /// rule with that name under the dialog. This is a real screen of 2.1.346.
    #[test]
    fn reads_a_dialog_with_the_session_title_under_it() {
        let screen = include_str!("testdata/dialog-claude-2.1.346-title-rule.txt");
        assert!(ends_like_a_dialog(screen));
        let d = dialog(screen).unwrap();
        assert_eq!(
            d.lines,
            [
                "Bash command",
                "Create the out/demo folder",
                "mkdir -p out/demo",
                "Do you want to proceed?"
            ]
        );
        assert_eq!(
            d.choices,
            [
                "Yes",
                "Yes, and always allow access to /tmp/demo-project/proj/out from this project",
                "Yes, and switch to auto mode · auto mode handles these prompts for you",
                "No"
            ]
        );
        assert_eq!(d.selected, 0);
    }

    /// A long name in a narrow pane leaves no `─` before it. A side panel
    /// cuts the rule in the middle of the name, so no `─` ends it.
    #[test]
    fn reads_a_dialog_under_a_title_rule_that_is_cut() {
        let screen = include_str!("testdata/dialog-claude-2.1.346.txt");
        let want = dialog(screen).unwrap();
        for title in [
            " A very long session name that goes on and on past the width … ─",
            "─────────────────────────────────────────── Demo ti",
            "──────────────────── Demo title rule check (Branch) ─\n",
        ] {
            let screen = format!("{screen}{title}\n");
            assert!(ends_like_a_dialog(&screen), "{title}");
            assert_eq!(dialog(&screen).as_ref(), Some(&want), "{title}");
        }
    }

    /// Claude Code draws one rule with the name under a dialog. More lines
    /// like it mean other output came after an old dialog: it is gone.
    #[test]
    fn two_named_rules_under_the_cancel_line_are_no_dialog() {
        let named = "──────────── Demo title ─";
        for after in [
            format!("{named}\n{named}\n"),
            format!("{named}\n\n  a → b ─\n"),
            format!("──────────── ok\n{RULE}\n  done ─\n"),
        ] {
            let screen = format!("{BASH_DIALOG}{after}");
            assert!(!ends_like_a_dialog(&screen), "{after}");
            assert_eq!(dialog(&screen), None, "{after}");
        }
        // One, with blank lines and plain rules, is still read.
        let screen = format!("{BASH_DIALOG}\n{RULE}\n{named}\n\n");
        assert!(dialog(&screen).is_some());
    }

    /// The keys line of a form can wrap over more than 3 lines in a narrow
    /// pane.
    #[test]
    fn reads_all_the_keys_lines_of_a_form() {
        let form = format!(
            "{RULE}\n Pick a color\n ❯ 1. Red\n   2. Blue\n\n  ↑/↓ to navigate\n  · ctrl+g to edit\n  in my-editor\n  · esc to cancel\n"
        );
        assert_eq!(dialog(&form), None);
        assert!(!ends_like_a_dialog(&form));
    }

    /// A choice above the cancel line is not part of the keys, even when it
    /// says "to select".
    #[test]
    fn a_choice_is_not_read_as_form_keys() {
        let bash = format!(
            "{RULE}\n Bash command\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and allow edits to selected files\n   3. No\n Esc to cancel\n"
        );
        assert_eq!(
            dialog(&bash).map(|d| d.choices),
            Some(vec![
                "Yes".to_owned(),
                "Yes, and allow edits to selected files".to_owned(),
                "No".to_owned()
            ])
        );
    }

    /// The title rule also sits above the prompt box. A dialog in the
    /// scrollback, then the prompt box, is no dialog.
    #[test]
    fn a_title_rule_does_not_hide_what_comes_after_it() {
        let title = "──────────────────────── Demo title rule check ─";
        for after in [
            format!("{title}\n❯ \n{RULE}\n  user@host: proj [Model]\n  ⏵⏵ auto mode on\n"),
            format!("{title}\n● Done.\n"),
            format!("{title}\n  ⏵⏵ auto mode on\n"),
        ] {
            let screen = format!("{BASH_DIALOG}{after}");
            assert!(!ends_like_a_dialog(&screen), "{after}");
            assert_eq!(dialog(&screen), None, "{after}");
        }
    }

    /// Other dialogs that a digit answers are still read, and their keys
    /// line is not taken for a form's. These are real screens of 2.1.346 in
    /// a named session: Write and Edit approval, and plan approval
    /// (ExitPlanMode), at 140 and at 60 columns.
    #[test]
    fn reads_write_edit_and_plan_dialogs() {
        let accept = "Yes, and switch to accept edits (auto-approve file edits and common file commands) for this session (shift+tab)";
        for (screen, title) in [
            (
                include_str!("testdata/write-claude-2.1.346-title-rule.txt"),
                "Create file",
            ),
            (
                include_str!("testdata/edit-claude-2.1.346-title-rule.txt"),
                "Edit file",
            ),
            (
                include_str!("testdata/edit-narrow-claude-2.1.346-title-rule.txt"),
                "Edit file",
            ),
        ] {
            assert!(ends_like_a_dialog(screen), "{title}");
            let d = dialog(screen).expect(title);
            assert_eq!(d.choices, ["Yes", accept, "No"], "{title}");
            assert_eq!(d.lines.first().map(String::as_str), Some(title));
        }
        for screen in [
            include_str!("testdata/plan-claude-2.1.346-title-rule.txt"),
            include_str!("testdata/plan-narrow-claude-2.1.346-title-rule.txt"),
        ] {
            assert!(ends_like_a_dialog(screen));
            let d = dialog(screen).unwrap();
            assert_eq!(d.lines, ["Would you like to proceed?"]);
            assert_eq!(d.choices.len(), 3);
            assert_eq!(
                d.choices[..2],
                ["Yes, and use auto mode", "Yes, manually approve edits"]
            );
            assert!(d.choices[2].starts_with("Tell Claude what to change"));
            assert_eq!(d.selected, 0);
        }
    }

    /// A question form (AskUserQuestion) has numbered choices and ends with
    /// "esc to cancel" too, but digits do not answer it like a dialog. These
    /// are real screens of 2.1.346, with the title rule under them and
    /// without it: a tab with one choice, a tab with boxes to toggle, the
    /// cursor on "Type something else", the Submit tab, a form with one
    /// question, and a 50-column pane, where the keys line wraps over two
    /// lines and only "esc to cancel" is on the last one.
    #[test]
    fn a_question_form_is_not_a_permission_dialog() {
        for screen in [
            include_str!("testdata/form-claude-2.1.346-title-rule.txt"),
            include_str!("testdata/form-multi-claude-2.1.346-title-rule.txt"),
            include_str!("testdata/form-other-claude-2.1.346-title-rule.txt"),
            include_str!("testdata/form-submit-claude-2.1.346-title-rule.txt"),
            include_str!("testdata/form-single-claude-2.1.346-title-rule.txt"),
            include_str!("testdata/form-narrow-claude-2.1.346-title-rule.txt"),
        ] {
            let lines: Vec<&str> = screen.trim_end().lines().collect();
            let without_title = lines[..lines.len() - 1].join("\n");
            assert_eq!(dialog(screen), None);
            assert_eq!(dialog(&without_title), None);
        }
    }

    #[test]
    fn file_lines_are_not_choices() {
        let d = dialog(WRITE_DIALOG).unwrap();
        assert_eq!(
            d.choices,
            [
                "Yes",
                "Yes, allow all edits during this session (shift+tab)",
                "No"
            ]
        );
        assert!(
            d.lines.contains(&"1 1. not a choice".to_owned()),
            "{:?}",
            d.lines
        );
    }

    #[test]
    fn no_dialog_at_the_bottom_means_none() {
        assert_eq!(dialog(&format!("{BASH_DIALOG}\n● Done.\n❯\n")), None);
        assert_eq!(dialog(""), None);
        assert_eq!(dialog("$ ls\nEsc to cancel\n"), None);
    }

    #[test]
    fn the_same_dialog_reads_the_same_and_another_one_does_not() {
        assert_eq!(
            dialog(BASH_DIALOG),
            dialog(&format!("old line\n{BASH_DIALOG}"))
        );
        let other = BASH_DIALOG.replace("git push origin main\n", "git push --force\n");
        assert_ne!(dialog(BASH_DIALOG), dialog(&other));
    }

    #[test]
    fn a_dialog_cut_at_the_top_ends_like_one() {
        let cut = BASH_DIALOG.split_once("╌\n").unwrap().1;
        assert!(dialog(cut).unwrap().cut);
        assert!(!dialog(BASH_DIALOG).unwrap().cut);
        assert!(ends_like_a_dialog(cut));
        assert!(!ends_like_a_dialog("● Done.\n❯\n"));
    }

    /// What Claude Code showed with its `/diff` panel open on the right: a
    /// `│` at the end of every row, and the panel's text after some.
    const BESIDE_A_PANEL: &str = include_str!("testdata/dialog-beside-diff-panel.txt");

    #[test]
    fn a_dialog_beside_a_side_panel_is_read() {
        assert!(ends_like_a_dialog(BESIDE_A_PANEL));
        let d = dialog(BESIDE_A_PANEL).unwrap();
        assert!(!d.cut);
        assert_eq!(
            d.choices,
            [
                "Yes",
                "Yes, and always allow access to /tmp/demo-project/build-output/scratch-dir from this project",
                "Yes, and switch to auto mode · auto mode handles these prompts for you",
                "No",
            ]
        );
        assert_eq!(
            d.lines,
            [
                "Bash command",
                "Create the probe-dir directory",
                "mkdir -p /tmp/demo-project/build-output/scratch-dir/probe-dir",
                "Do you want to proceed?",
            ]
        );
    }

    #[test]
    fn a_tall_dialog_beside_a_side_panel_is_read() {
        // Its top scrolled off the screen: the rows from its first `╌` rule.
        let start = BESIDE_A_PANEL.find("╌").unwrap();
        let cut = &BESIDE_A_PANEL[BESIDE_A_PANEL[..start].rfind('\n').unwrap() + 1..];
        assert!(ends_like_a_dialog(cut));
        let d = dialog(cut).unwrap();
        assert!(d.cut);
        assert_eq!(d.choices.len(), 4);
        assert_eq!(d.choices[3], "No");
        assert!(d.lines.contains(&"Do you want to proceed?".to_owned()));
    }

    #[test]
    fn the_preview_leaves_out_a_side_panel() {
        let lines = screen_lines(BESIDE_A_PANEL);
        assert!(lines.iter().all(|l| !l.contains('│')), "{lines:#?}");
        assert!(lines.iter().all(|l| !l.contains("No changes this session")));
        assert!(lines.contains(&"   4. No".to_owned()), "{lines:#?}");
    }

    #[test]
    fn a_table_is_not_a_side_panel() {
        let row = format!("│ {:<30}│ {:<30}│ c", "a", "b");
        // Fewer than 8 rows.
        let short = format!("{row}\n").repeat(7);
        assert!(screen_lines(&short).iter().all(|l| *l == row));
        // 8 rows, but less than half of the screen.
        let tall = format!("{}{}", format!("{row}\n").repeat(8), "● text\n".repeat(9));
        assert!(screen_lines(&tall)[..8].iter().all(|l| *l == row));
        // A table that fills the screen loses only its right side: the
        // rightmost column wins, and nothing is after it.
        let table = format!("│ {:<30}│ {:<30}│\n", "a", "b").repeat(10);
        let want = format!("│ {:<30}│ {:<30}", "a", "b").trim_end().to_owned();
        assert!(screen_lines(&table).iter().all(|l| *l == want));
    }

    #[test]
    fn choices_from_ten_on_are_their_own_choices() {
        let mut text = format!("{RULE}\n Pick one\n");
        for n in 1..=11 {
            text.push_str(&format!(
                " {}{n}. option {n}\n",
                if n == 1 { "❯ " } else { "  " }
            ));
        }
        text.push_str("\n Esc to cancel\n");
        let d = dialog(&text).unwrap();
        assert_eq!(d.choices.len(), 11);
        assert_eq!(d.choices[9], "option 10");
    }

    /// A dialog with `count` choices, the cursor on choice `at` (from 1).
    fn numbered(count: usize, at: usize) -> Dialog {
        let mut text = format!("{RULE}\n Pick one\n");
        for n in 1..=count {
            let mark = if n == at { "❯ " } else { "  " };
            text.push_str(&format!(" {mark}{n}. option {n}\n"));
        }
        text.push_str("\n Esc to cancel\n");
        dialog(&text).unwrap()
    }

    #[test]
    fn reads_which_choice_the_cursor_is_on() {
        assert_eq!(numbered(3, 1).selected, 0);
        assert_eq!(numbered(11, 4).selected, 3);
        assert_eq!(numbered(11, 11).selected, 10);
    }

    #[test]
    fn up_to_nine_choices_a_digit_answers() {
        let d = numbered(9, 1);
        assert_eq!(d.keys_for(1).unwrap(), ["1"]);
        assert_eq!(d.keys_for(9).unwrap(), ["9"]);
        assert_eq!(d.keys_for(10), None);
        assert_eq!(d.keys_for(0), None);
    }

    #[test]
    fn from_ten_choices_the_arrows_move_to_the_choice_then_enter() {
        let d = numbered(11, 1);
        assert_eq!(d.keys_for(1).unwrap(), ["Enter"]);
        assert_eq!(d.keys_for(3).unwrap(), ["Down", "Down", "Enter"]);
        assert_eq!(d.keys_for(11).unwrap().len(), 11);
        assert_eq!(d.keys_for(12), None);
        // The cursor already moved: count from where it is.
        let d = numbered(12, 5);
        assert_eq!(d.keys_for(3).unwrap(), ["Up", "Up", "Enter"]);
        assert_eq!(
            d.keys_for(12).unwrap(),
            [vec!["Down"; 7], vec!["Enter"]].concat()
        );
    }

    #[test]
    fn a_dialog_without_the_command_frame_still_reads() {
        let d = dialog(&format!(
            "{RULE}\n Allow this?\n ❯ 1. Yes\n   2. No\n\n Esc to cancel\n"
        ))
        .unwrap();
        assert_eq!(d.lines, ["Allow this?"]);
        assert_eq!(d.choices, ["Yes", "No"]);
    }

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

    /// A named session has a rule with its name over the input box, in place
    /// of the plain rule. This is a real screen of 2.1.346, from a fork.
    #[test]
    fn cuts_the_input_box_under_the_session_title() {
        let screen = include_str!("testdata/prompt-claude-2.1.346-title-rule.txt");
        let out = screen_lines(screen);
        assert_eq!(
            out.last().map(|l| l.trim()),
            Some("Update available · run mise upgrade claude"),
            "{out:#?}"
        );
        assert!(out[0].starts_with("❯ Is the branch ready?"), "{out:#?}");
    }

    /// A side panel can cut the end of the rule with the name over the
    /// input box. It still tops the box.
    #[test]
    fn cuts_the_input_box_under_a_cut_named_rule() {
        let rows = [
            "● Done.",
            "",
            "──────────── Demo ti",
            "❯ ",
            "────────────────────",
            "  status",
            "",
            "",
            "",
            "",
        ];
        let beside = |panel: &str| -> String {
            rows.iter()
                .enumerate()
                .map(|(i, r)| format!("{r:<20}│{}\n", if i == 0 { panel } else { "" }))
                .collect()
        };
        assert_eq!(screen_lines(&beside("No changes")), lines("● Done."));
    }

    /// Real screens of 2.1.346 in a named session, with the `/diff` panel
    /// open. Idle, the panel stops above the input box, so the rule with the
    /// name over `❯` runs the whole width. Under a dialog, that rule ends
    /// right at the panel's divider.
    #[test]
    fn reads_a_named_session_beside_a_real_diff_panel() {
        let idle = include_str!("testdata/prompt-beside-diff-panel-claude-2.1.346-title-rule.txt");
        let out = screen_lines(idle);
        assert_eq!(
            out.last().map(|l| l.trim()),
            Some("Update available · run mise upgrade claude"),
            "{out:#?}"
        );
        assert!(out.iter().all(|l| !l.contains("user@host")), "{out:#?}");

        let screen =
            include_str!("testdata/dialog-beside-diff-panel-claude-2.1.346-title-rule.txt");
        let raw: Vec<String> = screen.lines().map(printable).collect();
        let column = side_panel_column(&raw).unwrap();
        let rule = main_lines(screen).last().unwrap().clone();
        assert!(rule.ends_with("side panel check ─"), "{rule}");
        assert_eq!(str_width(&rule), column, "no gap before the divider");
        let d = dialog(screen).unwrap();
        assert_eq!(
            d.lines.last().map(String::as_str),
            Some("Do you want to proceed?")
        );
        assert_eq!(d.choices.len(), 4);
    }

    /// A heading of `─` and text beside a side panel is not the rule with the
    /// name: the panel cut that rule, so it runs up to the panel's divider.
    /// A heading in the output stops before it.
    #[test]
    fn a_heading_beside_a_panel_does_not_top_the_input_box() {
        // A heading one column short of the divider is not cut by the panel.
        let short = format!("{:─<39}", "──────────── Notes ");
        let rows = [
            "● Done.",
            short.as_str(),
            "❯ next step",
            "──────────────────────────────",
            "  more",
            "",
            "",
            "",
            "",
            "",
        ];
        let dump: String = rows
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{r:<40}│{}\n", if i == 0 { "No changes" } else { "" }))
            .collect();
        assert_eq!(
            screen_lines(&dump),
            lines(&format!(
                "● Done.\n{short}\n❯ next step\n──────────────────────────────\n  more"
            ))
        );

        let rows = [
            "● Done.",
            "──────────── Notes",
            "❯ next step",
            "──────────────────────────────",
            "  more",
            "",
            "",
            "",
            "",
            "",
        ];
        let dump: String = rows
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{r:<40}│{}\n", if i == 0 { "No changes" } else { "" }))
            .collect();
        assert_eq!(
            screen_lines(&dump),
            lines(
                "● Done.\n──────────── Notes\n❯ next step\n──────────────────────────────\n  more"
            )
        );
    }

    /// Only a side panel cuts the end of the rule with the name. Without a
    /// panel, a rule with other text over a `❯` line stays.
    #[test]
    fn a_rule_with_other_text_does_not_top_the_input_box() {
        let dump = format!("● Done.\n──────────── Section one\n❯ next step\n{RULE}\n  more\n");
        assert_eq!(
            screen_lines(&dump),
            lines(&format!(
                "● Done.\n──────────── Section one\n❯ next step\n{RULE}\n  more"
            ))
        );
    }

    /// Only a rule with a name ("──── name ─") can top the input box. Other
    /// text that ends with " ─" stays, even over a `❯` line and a rule.
    #[test]
    fn a_line_that_only_ends_like_a_named_rule_does_not_top_the_input_box() {
        for above in ["  a → b ─", " A long session name … ─"] {
            let dump = format!("● Done.\n{above}\n❯ next step\n{RULE}\n  more\n");
            assert_eq!(
                screen_lines(&dump),
                lines(&format!("● Done.\n{above}\n❯ next step\n{RULE}\n  more")),
                "{above}"
            );
        }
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
    fn a_choice_numbered_ten_or_more_is_not_the_prompt() {
        let dump = format!("● Pick one.\n{RULE}\n❯ 10. Yes\n  11. No\n{RULE}\n");
        assert_eq!(screen_lines(&dump).len(), 5);
    }

    #[test]
    fn a_rule_and_a_prompt_without_a_closing_rule_are_kept() {
        // Another program's output can have this shape; it is not Claude's box.
        let dump = format!("$ make\n{RULE}\n❯ step one\nstep two\n");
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
    fn bidi_controls_cannot_reorder_the_text() {
        // U+202E would show "rm -rf ~" reversed, as something harmless.
        assert_eq!(
            screen_lines("git push \u{202E}~ fr- mr\u{202C} ok\u{2066}x\u{2069}"),
            vec!["git push ~ fr- mr okx".to_owned()]
        );
    }

    #[test]
    fn wraps_at_spaces_and_lines_up_under_the_text() {
        assert_eq!(
            wrapped(&lines("● I merged the change and rebuilt it."), 16),
            lines("● I merged the\n  change and\n  rebuilt it.")
        );
        assert_eq!(
            wrapped(&lines("  - the four browser specs"), 14),
            lines("  - the four\n    browser\n    specs")
        );
        assert_eq!(wrapped(&lines("short\n\nxy"), 10), lines("short\n\nxy"));
    }

    #[test]
    fn breaks_a_word_longer_than_a_row_and_counts_wide_characters_as_two() {
        assert_eq!(wrapped(&lines("abcdefg"), 3), lines("abc\ndef\ng"));
        assert_eq!(wrapped(&lines("ok 💬💬💬"), 4), lines("ok\n💬💬\n💬"));
        // A character wider than the panel still shows, alone on its row.
        assert_eq!(wrapped(&lines("💬"), 1), lines("💬"));
    }

    #[test]
    fn no_row_is_wider_than_the_panel() {
        let text = lines(
            "● I merged the plain-words change into develop and rebuilt the game.\n  \
             - the four browser specs whose expected text changed, in Docker Chromium.\n\
             a/very/long/path/without/any/space/in/it/at/all/that/goes/on",
        );
        for width in 1..40 {
            for row in wrapped(&text, width) {
                // A row may only overflow when one character is wider than the panel.
                assert!(str_width(&row) <= width.max(2), "{width}: {row:?}");
            }
        }
    }

    #[test]
    fn a_rule_is_cut_to_the_width_not_wrapped() {
        let rule = "─".repeat(12);
        assert_eq!(
            wrapped(&[rule.clone(), "x".into()], 5),
            vec!["─".repeat(5), "x".into()]
        );
        // Short lines of ─ in the text are not rules, and wrap as text.
        assert_eq!(wrapped(&lines("───"), 2), lines("──\n─"));
    }

    /// The rule with the session's name keeps to one row too. It loses `─`
    /// on its left, like Claude Code draws it in a narrower pane, so the
    /// name stays.
    #[test]
    fn a_title_rule_is_cut_to_the_width_not_wrapped() {
        let rule = format!("{} Rate limiter work ─", "─".repeat(60));
        assert_eq!(
            wrapped(&[rule.clone(), "x".into()], 30),
            vec![
                format!("{} Rate limiter work ─", "─".repeat(10)),
                "x".into()
            ]
        );
        // Narrower than the name: the end is cut.
        assert_eq!(wrapped(std::slice::from_ref(&rule), 8), vec![" Rate li"]);
        // When it fits, it stays as it is.
        assert_eq!(wrapped(std::slice::from_ref(&rule), 100), vec![rule]);
        // Text that ends with ─ is not a title rule, and wraps as text.
        assert_eq!(wrapped(&lines("a b ─"), 3), lines("a b\n─"));
    }

    /// A side panel cuts the rule with the session's name in the middle of
    /// the name. Under a dialog, it still keeps to one row.
    #[test]
    fn a_cut_named_rule_under_a_dialog_keeps_to_one_row() {
        let cut = format!("{} Demo ti", "─".repeat(40));
        let rows = wrapped(&[" esc to cancel".into(), String::new(), cut.clone()], 20);
        assert_eq!(
            rows,
            vec![
                " esc to cancel".to_owned(),
                String::new(),
                format!("{} Demo ti", "─".repeat(12))
            ]
        );
        // Elsewhere it wraps as text.
        assert_eq!(
            wrapped(&["● Done.".into(), cut], 20),
            vec![
                "● Done.".to_owned(),
                "─".repeat(20),
                "─".repeat(20),
                "Demo ti".to_owned()
            ]
        );
    }

    /// A rule with text that does not end with " ─" is not the rule with
    /// the session's name. It wraps as text, so nothing is lost.
    #[test]
    fn a_rule_with_other_text_wraps_as_text() {
        let line = format!("{} Section one", "─".repeat(12));
        let rows = wrapped(std::slice::from_ref(&line), 14);
        assert_eq!(rows, vec!["─".repeat(12), "Section one".to_owned()]);
    }

    #[test]
    fn keeps_the_last_rows_at_the_bottom() {
        assert_eq!(bottom(lines("a\nb\nc"), 2), lines("b\nc"));
        assert_eq!(bottom(lines("a"), 3), vec!["", "", "a"]);
    }

    // ---- Question forms

    const FORM_COLOR: &str = include_str!("testdata/form3-color-claude-2.1.354-title-rule.ansi");
    const FORM_TOPPINGS: &str =
        include_str!("testdata/form3-toppings-claude-2.1.354-title-rule.ansi");
    const FORM_CHECKED: &str =
        include_str!("testdata/form3-checked-claude-2.1.354-title-rule.ansi");
    const FORM_ON_NEXT: &str = include_str!("testdata/form3-on-next-claude-2.1.354-title-rule.txt");
    const FORM_SIZE: &str = include_str!("testdata/form3-size-claude-2.1.354-title-rule.txt");
    const FORM_EMPTY: &str =
        include_str!("testdata/form3-other-empty-claude-2.1.354-title-rule.ansi");
    const FORM_TEXT: &str =
        include_str!("testdata/form3-other-text-claude-2.1.354-title-rule.ansi");
    const FORM_REVIEW: &str = include_str!("testdata/form3-review-claude-2.1.354-title-rule.ansi");
    const FORM_REVIEW_PLAIN: &str =
        include_str!("testdata/form3-review-claude-2.1.354-title-rule.txt");
    const FORM_ONE_MULTI: &str =
        include_str!("testdata/form1-multi-claude-2.1.354-title-rule.ansi");
    const FORM_NARROW_NEXT: &str =
        include_str!("testdata/form2-narrow-on-next-claude-2.1.354-title-rule.ansi");

    /// A form in one line: the tabs with ✔, the question, each choice with
    /// its box and description, and the button.
    fn summary(form: &Form) -> String {
        let tabs: Vec<String> = form
            .tabs
            .iter()
            .map(|t| format!("{}{}", t.name, if t.answered { " ✔" } else { "" }))
            .collect();
        let choices: Vec<String> = form
            .choices
            .iter()
            .map(|c| {
                let boxed = match c.checked {
                    Some(true) => "[✔] ",
                    Some(false) => "[ ] ",
                    None => "",
                };
                format!("{boxed}{} ({})", c.text, c.detail.join(" "))
            })
            .collect();
        format!(
            "tabs: {} | {} | {} | button: {}",
            tabs.join(", "),
            form.question.join(" / "),
            choices.join("; "),
            form.button.as_deref().unwrap_or("-")
        )
    }

    fn texts(form: &Form) -> Vec<(&str, Option<bool>)> {
        form.choices
            .iter()
            .map(|c| (c.text.as_str(), c.checked))
            .collect()
    }

    fn tab_names(form: &Form) -> Vec<(&str, bool)> {
        form.tabs
            .iter()
            .map(|t| (t.name.as_str(), t.answered))
            .collect()
    }

    /// Every real form screen reads, with and without the title rule under
    /// it, and with and without its styles: the tabs and their ✔, the
    /// question, each choice with its box and description, and the button.
    /// Each 2.1.354 screen was read with `dump-screen --ansi`.
    #[test]
    fn reads_every_real_form_screen() {
        for (screen, want) in [
            (
                include_str!("testdata/form-claude-2.1.346-title-rule.txt"),
                "tabs: Color, Toppings, Submit | What is your favorite color? | Red (The color red.); Green (The color green.); Blue (The color blue.); Type something else () | button: -",
            ),
            (
                include_str!("testdata/form-multi-claude-2.1.346-title-rule.txt"),
                "tabs: Color, Toppings, Submit | Which pizza toppings do you like? | [ ] Cheese (Cheese topping.); [ ] Olives (Olive topping.); [ ] Ham (Ham topping.); [ ] Type something else () | button: Next",
            ),
            (
                include_str!("testdata/form-other-claude-2.1.346-title-rule.txt"),
                "tabs: Color, Toppings, Submit | What is your favorite color? | Red (The color red.); Green (The color green.); Blue (The color blue.); Type something else () | button: -",
            ),
            (
                include_str!("testdata/form-submit-claude-2.1.346-title-rule.txt"),
                "tabs: Color, Toppings, Submit | Color:     Not answered / Toppings:  Not answered | Submit answers (); Cancel () | button: -",
            ),
            (
                include_str!("testdata/form-single-claude-2.1.346-title-rule.txt"),
                "tabs: Color | What is your favorite color? | Red (The color red.); Green (The color green.); Blue (The color blue.); Type something else () | button: -",
            ),
            (
                include_str!("testdata/form-narrow-claude-2.1.346-title-rule.txt"),
                "tabs: Color, Toppings, Submit | What is your favorite color? | Red (The color red.); Green (The color green.); Blue (The color blue.); Type something else () | button: -",
            ),
            (
                FORM_COLOR,
                "tabs: Color, Toppings, Size, Submit | What is your favorite color? | Red (The color red.); Green (The color green.); Blue (The color blue.); Type something else () | button: -",
            ),
            (
                FORM_TOPPINGS,
                "tabs: Color ✔, Toppings, Size, Submit | Which pizza toppings do you want? Pick all that apply. | [ ] Cheese (Cheese topping.); [ ] Olives (Olives topping.); [ ] Ham (Ham topping.); [ ] Type something else () | button: Next",
            ),
            (
                FORM_CHECKED,
                "tabs: Color ✔, Toppings ✔, Size, Submit | Which pizza toppings do you want? Pick all that apply. | [✔] Cheese (Cheese topping.); [ ] Olives (Olives topping.); [✔] Ham (Ham topping.); [ ] Type something else () | button: Next",
            ),
            (
                FORM_ON_NEXT,
                "tabs: Color ✔, Toppings ✔, Size, Submit | Which pizza toppings do you want? Pick all that apply. | [✔] Cheese (Cheese topping.); [ ] Olives (Olives topping.); [✔] Ham (Ham topping.); [ ] Type something else () | button: Next",
            ),
            (
                FORM_SIZE,
                "tabs: Color ✔, Toppings ✔, Size, Submit | What size do you want? | Small (A small size.); Large (A large size.); Type something else () | button: -",
            ),
            (
                FORM_EMPTY,
                "tabs: Color ✔, Toppings ✔, Size, Submit | What size do you want? | Small (A small size.); Large (A large size.); Type something else () | button: -",
            ),
            (
                FORM_TEXT,
                "tabs: Color ✔, Toppings ✔, Size, Submit | What size do you want? | Small (A small size.); Large (A large size.); Medium () | button: -",
            ),
            (
                FORM_REVIEW,
                "tabs: Color ✔, Toppings ✔, Size ✔, Submit | Color:     Blue / Toppings:  Cheese, Ham / Size:      Medium | Submit answers (); Cancel () | button: -",
            ),
            (
                FORM_REVIEW_PLAIN,
                "tabs: Color ✔, Toppings ✔, Size ✔, Submit | Color:     Blue / Toppings:  Cheese, Ham / Size:      Medium | Submit answers (); Cancel () | button: -",
            ),
            (
                FORM_ONE_MULTI,
                "tabs: Toppings | Which pizza toppings do you want? Pick all that apply. | [ ] Cheese (Cheese topping.); [✔] Olives (Olives topping.); [ ] Ham (Ham topping.); [ ] Type something else () | button: Submit",
            ),
            (
                include_str!("testdata/form1-multi-on-submit-claude-2.1.354-title-rule.txt"),
                "tabs: Toppings | Which pizza toppings do you want? Pick all that apply. | [ ] Cheese (Cheese topping.); [✔] Olives (Olives topping.); [ ] Ham (Ham topping.); [ ] Type something else () | button: Submit",
            ),
            (
                include_str!("testdata/form3-multi-other-claude-2.1.354-title-rule.txt"),
                "tabs: Color ✔, Toppings ✔, Size, Submit | Which pizza toppings do you want? Pick all that apply. | [✔] Cheese (Cheese topping.); [ ] Olives (Olives topping.); [✔] Ham (Ham topping.); [ ] Type something else () | button: Next",
            ),
            (
                FORM_NARROW_NEXT,
                "tabs: Toppings ✔, Size, Submit | Which pizza toppings do you want? Pick all / that apply. | [✔] Cheese (Cheese topping.); [ ] Olives (Olives topping.); [ ] Ham (Ham topping.); [ ] Type something else () | button: Next",
            ),
        ] {
            let lines: Vec<&str> = screen.trim_end().lines().collect();
            let without_title = lines[..lines.len() - 1].join("\n");
            for screen in [screen.to_owned(), without_title, strip_ansi(screen)] {
                let form = form(&screen).unwrap_or_else(|| panic!("no form in:\n{screen}"));
                assert_eq!(summary(&form), want);
                // Not a permission dialog either.
                assert_eq!(dialog(&screen), None);
            }
        }
    }

    #[test]
    fn reads_the_tabs_question_choices_and_descriptions() {
        let f = form(FORM_COLOR).unwrap();
        assert_eq!(
            tab_names(&f),
            [
                ("Color", false),
                ("Toppings", false),
                ("Size", false),
                ("Submit", false)
            ]
        );
        assert_eq!(f.open, Some(0));
        assert_eq!(f.number(), Some((1, 3)));
        assert_eq!(f.tab_name(), Some("Color"));
        assert_eq!(f.question, ["What is your favorite color?"]);
        assert_eq!(
            texts(&f),
            [
                ("Red", None),
                ("Green", None),
                ("Blue", None),
                ("Type something else", None)
            ]
        );
        assert_eq!(f.choices[0].detail, ["The color red."]);
        assert!(f.choices[3].detail.is_empty());
        assert_eq!(f.cursor, FormCursor::Choice(0));
        assert!(!f.multi && !f.review);
        assert_eq!(f.button, None);
        assert_eq!(f.other, Some(3));
        assert!(f.free_text());
        assert_eq!(f.field, Field::Closed);
    }

    #[test]
    fn reads_the_boxes_the_answered_tab_and_the_button() {
        let f = form(FORM_TOPPINGS).unwrap();
        assert_eq!(f.open, Some(1));
        assert_eq!(f.number(), Some((2, 3)));
        assert_eq!(tab_names(&f)[..2], [("Color", true), ("Toppings", false)]);
        assert_eq!(
            f.question,
            ["Which pizza toppings do you want? Pick all that apply."]
        );
        assert!(f.multi);
        assert_eq!(f.button.as_deref(), Some("Next"));
        assert_eq!(f.other, None);
        assert!(!f.free_text());
        let checked = form(FORM_CHECKED).unwrap();
        assert_eq!(
            texts(&checked),
            [
                ("Cheese", Some(true)),
                ("Olives", Some(false)),
                ("Ham", Some(true)),
                ("Type something else", Some(false))
            ]
        );
        assert_eq!(checked.choices[1].detail, ["Olives topping."]);
        // A box changes the form, not the question.
        assert_ne!(f.id, checked.id);
        assert!(f.same_question(&checked));
        assert!(!f.same_question(&form(FORM_COLOR).unwrap()));
        let next = form(FORM_ON_NEXT).unwrap();
        assert_eq!(next.cursor, FormCursor::Button);
        // Read without styles: the open tab is not known.
        assert_eq!(next.open, None);
        assert_eq!(next.number(), None);
    }

    #[test]
    fn reads_an_empty_text_field_and_one_with_text() {
        let empty = form(FORM_EMPTY).unwrap();
        assert_eq!(empty.number(), Some((3, 3)));
        assert_eq!(empty.cursor, FormCursor::Choice(2));
        assert_eq!(empty.field, Field::Empty);
        let typed = form(FORM_TEXT).unwrap();
        assert_eq!(typed.field, Field::Text("Medium".to_owned()));
        assert_eq!(typed.other, Some(2));
        assert!(empty.same_question(&typed));
        // Without the styles, "Type something else" can be typed text too.
        assert_eq!(form(&strip_ansi(FORM_EMPTY)).unwrap().field, Field::Unknown);
        // Not on it: no field.
        assert_eq!(form(FORM_SIZE).unwrap().field, Field::Closed);
    }

    /// Padding after the field, like before a side panel, is not part of
    /// it: the field is still empty.
    #[test]
    fn an_empty_field_with_padding_after_it_is_empty() {
        let padded = FORM_EMPTY.replacen(
            "Type something else\n",
            "Type something else\u{1b}[m                    \n",
            1,
        );
        assert_ne!(padded, FORM_EMPTY);
        assert_eq!(form(&padded).unwrap().field, Field::Empty);
    }

    /// Padding after the tabs line, like before a side panel: the form
    /// still reads, with the right open tab.
    #[test]
    fn padding_after_the_tabs_line_keeps_the_open_tab() {
        let padded = FORM_TOPPINGS.replacen("Submit\n", "Submit                    \n", 1);
        assert_ne!(padded, FORM_TOPPINGS);
        let f = form(&padded).expect("a form");
        assert_eq!(f.open, Some(1));
        assert_eq!(f.number(), Some((2, 3)));
    }

    /// Two tabs with the same name: the open one is found by its place.
    #[test]
    fn the_open_tab_is_found_by_its_place() {
        let plain = strip_ansi(FORM_COLOR);
        let twice = plain.replacen(
            "  Ask  Color   Toppings   Size   Submit",
            "  Ask  Color  \u{1b}[7m Color \u{1b}[m  Size   Submit",
            1,
        );
        assert_ne!(twice, plain);
        let f = form(&twice).unwrap();
        assert_eq!(tab_names(&f)[..2], [("Color", false), ("Color", false)]);
        assert_eq!(f.open, Some(1));
        assert_eq!(f.number(), Some((2, 3)));
    }

    #[test]
    fn reads_the_review_tab_with_the_answers() {
        let f = form(FORM_REVIEW).unwrap();
        assert!(f.review);
        assert_eq!(f.open, Some(3));
        assert_eq!(f.number(), None);
        assert_eq!(
            f.question,
            [
                "Color:     Blue",
                "Toppings:  Cheese, Ham",
                "Size:      Medium"
            ]
        );
        assert_eq!(texts(&f), [("Submit answers", None), ("Cancel", None)]);
        assert_eq!(f.other, None);
        assert!(tab_names(&f)[..3].iter().all(|&(_, answered)| answered));
        assert!(form(FORM_REVIEW_PLAIN).unwrap().review);
    }

    #[test]
    fn reads_a_form_with_one_question() {
        let f = form(FORM_ONE_MULTI).unwrap();
        assert_eq!(tab_names(&f), [("Toppings", false)]);
        assert_eq!(f.number(), Some((1, 1)));
        assert_eq!(f.button.as_deref(), Some("Submit"));
        assert_eq!(f.choices[1].checked, Some(true));
        let single = form(include_str!(
            "testdata/form-single-claude-2.1.346-title-rule.txt"
        ))
        .unwrap();
        assert_eq!(single.number(), Some((1, 1)));
        assert_eq!(single.field, Field::Unknown);
    }

    #[test]
    fn reads_a_narrow_form() {
        let f = form(FORM_NARROW_NEXT).unwrap();
        assert_eq!(
            f.question,
            ["Which pizza toppings do you want? Pick all", "that apply."]
        );
        assert_eq!(f.cursor, FormCursor::Button);
        assert_eq!(f.keys, "enter to confirm · esc to cancel");
        let narrow = form(include_str!(
            "testdata/form-narrow-claude-2.1.346-title-rule.txt"
        ))
        .unwrap();
        assert_eq!(narrow.field, Field::Unknown);
    }

    #[test]
    fn the_same_form_has_the_same_id() {
        let a = form(FORM_COLOR).unwrap();
        assert_eq!(a.id, form(FORM_COLOR).unwrap().id);
        assert_eq!(a.id.len(), 16);
        assert_ne!(a.id, form(FORM_EMPTY).unwrap().id);
        let d = dialog(include_str!("testdata/dialog-claude-2.1.346.txt")).unwrap();
        assert_eq!(d.id(), d.clone().id());
    }

    /// A numbered prompt that says "Enter to confirm" without a form's tabs
    /// line is still a dialog.
    #[test]
    fn enter_to_confirm_without_tabs_is_a_dialog() {
        let screen = "\
────────────────────────────────────────
 Do you trust the files in this folder?

 ❯ 1. Yes, proceed
   2. No, exit

 Enter to confirm · Esc to cancel
";
        let d = dialog(screen).expect("a dialog");
        assert_eq!(d.choices, ["Yes, proceed", "No, exit"]);
        assert!(!ends_like_a_form(screen));
        assert_eq!(form(screen), None);
    }

    /// A form with a preview box beside its choices: cockpit does not read
    /// it, so the tree says to open the pane.
    #[test]
    fn a_form_with_a_preview_box_is_not_read() {
        let plain = strip_ansi(FORM_COLOR);
        assert!(form(&plain).is_some());
        let boxed = plain
            .replacen("  ❯ 1. Red", "  ❯ 1. Red          ┌──────────┐", 1)
            .replacen(
                "       The color red.",
                "       The color red. │ #ff0000  │",
                1,
            );
        assert_ne!(boxed, plain);
        assert_eq!(form(&boxed), None);
        assert!(ends_like_a_form(&boxed));
    }

    #[test]
    fn a_permission_dialog_is_no_form() {
        for screen in [
            include_str!("testdata/dialog-claude-2.1.346.txt"),
            include_str!("testdata/write-claude-2.1.346-title-rule.txt"),
            include_str!("testdata/plan-claude-2.1.346-title-rule.txt"),
        ] {
            assert_eq!(form(screen), None);
            assert!(!ends_like_a_form(screen));
        }
        assert!(ends_like_a_form(FORM_COLOR));
    }

    #[test]
    fn the_styles_go_and_the_text_stays() {
        let plain: Vec<&str> = FORM_REVIEW_PLAIN.lines().map(str::trim_end).collect();
        let stripped = strip_ansi(FORM_REVIEW);
        let stripped: Vec<&str> = stripped.lines().map(str::trim_end).collect();
        assert_eq!(stripped, plain);
        assert_eq!(
            strip_ansi("a\u{1b}]8;;http://x\u{1b}\\b\u{1b}[7mc\u{7}"),
            "abc"
        );
    }
}
