//! Clickable links and the clipboard for `cockpit-tree`.
//!
//! A terminal makes text clickable when the program wraps it in an OSC 8
//! escape sequence: `ESC ] 8 ; params ; URL ESC \ text ESC ] 8 ; ; ESC \`.
//! The click opens the URL on the computer that runs the terminal, so it works
//! over SSH too. OSC 52 (`ESC ] 52 ; c ; base64 ESC \`) puts text on the
//! clipboard of that same computer. zellij passes both on to the terminal of
//! each attached client.
//!
//! The URLs come from pane output, so only plain http and https URLs made of
//! printable ASCII get through. Nothing else may reach the terminal inside an
//! escape sequence.

use std::num::NonZeroU16;
use std::ops::Range;

use ratatui::buffer::{Buffer, CellDiffOption, CellWidth};
use ratatui::layout::Rect;

/// `url` when it is safe to put in an escape sequence or hand to a browser:
/// - `http://` or `https://`, then a host;
/// - only printable ASCII, so no space, no escape or control character, and
///   no character that could show the text in another order;
/// - no `;`. zellij splits an OSC sequence at each `;`, so it would cut the
///   link there and open the wrong page. zellij links such a URL on its own.
pub fn safe_url(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host_ok = !rest.is_empty() && !rest.starts_with(['/', '?', '#']);
    let bytes_ok = url.bytes().all(|b| matches!(b, 0x21..=0x7e) && b != b';');
    (host_ok && bytes_ok).then_some(url)
}

/// Where the http and https URLs are in `text`, as byte ranges.
///
/// zellij also finds URLs on the screen and links them itself. It keeps a
/// link the program made only when the link covers exactly the text it takes
/// for the URL, so these rules follow zellij's (`hyperlink_tracker.rs`):
/// a URL ends at a space, a quote, `<>[]{}` or a wide punctuation mark,
/// keeps its parentheses only when they pair up, and loses a last `.,;!?`.
pub fn find_urls(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = next_scheme(text, at) {
        let end = url_end(text, start);
        let url = text[start..end].trim_end_matches(['.', ',', ';', '!', '?']);
        if safe_url(url).is_some() {
            found.push(start..start + url.len());
        }
        at = end.max(start + 1);
    }
    found
}

fn next_scheme(text: &str, from: usize) -> Option<usize> {
    let rest = &text[from..];
    let http = rest.find("http://");
    let https = rest.find("https://");
    let first = match (http, https) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => a.or(b)?,
    };
    Some(from + first)
}

fn url_end(text: &str, start: usize) -> usize {
    let mut depth = 0;
    for (i, c) in text[start..].char_indices() {
        match c {
            '(' if !closes(&text[start + i..]) => return start + i,
            '(' => depth += 1,
            ')' if depth == 0 => return start + i,
            ')' => depth -= 1,
            c if ends_url(c) => return start + i,
            _ => {}
        }
    }
    text.len()
}

/// The `(` that starts `rest` has its `)` before the URL ends.
fn closes(rest: &str) -> bool {
    let mut depth = 0;
    for c in rest.chars() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return true;
                }
            }
            c if ends_url(c) => return false,
            _ => {}
        }
    }
    false
}

fn ends_url(c: char) -> bool {
    matches!(
        c,
        ' ' | '\n'
            | '\r'
            | '\t'
            | '"'
            | '\''
            | '<'
            | '>'
            | '['
            | ']'
            | '{'
            | '}'
            | '⏎'
            | '　'
            | '、'
            | '。'
            | '《'
            | '》'
            | '「'
            | '」'
            | '『'
            | '』'
            | '【'
            | '】'
            | '〔'
            | '〕'
            | '‘'
            | '’'
            | '“'
            | '”'
            | '…'
            | '！'
            | '（'
            | '）'
            | '，'
            | '．'
            | '：'
            | '；'
            | '？'
    )
}

/// `text` as a link to `url`. The caller checks `url` with `safe_url`.
///
/// The `id` is the same for every piece of one URL, so a terminal shows a
/// URL cut over two rows as one link when the mouse is over it.
pub fn osc8(url: &str, text: &str) -> String {
    format!("\x1b]8;id={:x};{url}\x1b\\{text}\x1b]8;;\x1b\\", fnv1a(url))
}

/// FNV-1a: a short, stable id for a URL. Not for security.
fn fnv1a(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, b| {
        (hash ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// Make the cells from `x` to `x_end` on row `y` a link to `url`, after
/// the text is drawn. Cells outside `area` are left alone, and so is
/// everything when `url` is not `safe_url`.
///
/// Each cell gets its own complete link around its own text. ratatui only
/// redraws the cells that changed, so a link opened in one cell and closed
/// in another could be left open over other text. The escape sequence takes
/// no room on the screen, so each cell keeps the width of its text.
///
/// zellij reads each screen row on its own. When a row's part of a URL
/// starts with `http://` or `https://`, only the text zellij takes for a URL
/// on that row gets the link, see `on_row`. Otherwise zellij would replace
/// the whole link with one to the cut text.
pub fn link_cells(buf: &mut Buffer, area: Rect, y: u16, x: u16, x_end: u16, url: &str) {
    if safe_url(url).is_none() || y < area.top() || y >= area.bottom() {
        return;
    }
    let x_end = x_end.min(area.right());
    let mut cells = Vec::new(); // (x, width, where its text starts)
    let mut text = String::new();
    let mut x = x.max(area.left());
    while x < x_end {
        let symbol = buf[(x, y)].symbol();
        let width = symbol.cell_width().max(1);
        cells.push((x, width, text.len()));
        text.push_str(symbol);
        x = x.saturating_add(width);
    }
    let keep = on_row(&text);
    for (x, width, at) in cells {
        if at >= keep {
            break;
        }
        let cell = &mut buf[(x, y)];
        let text = cell.symbol().to_owned();
        cell.set_symbol(&osc8(url, &text))
            .set_diff_option(CellDiffOption::ForcedWidth(
                NonZeroU16::new(width).unwrap_or(NonZeroU16::MIN),
            ));
    }
}

/// How many bytes of `piece`, a row's part of a URL, can carry the link.
///
/// When the piece starts with the scheme, zellij takes it for a URL: up to
/// the first character that ends one, without a last `.,;!?`. zellij keeps
/// a link only when it covers exactly that text, so the rest of the piece,
/// like a `?` or an open `(` where the row was cut, stays plain text.
fn on_row(piece: &str) -> usize {
    if !piece.starts_with("http://") && !piece.starts_with("https://") {
        return piece.len();
    }
    piece[..url_end(piece, 0)]
        .trim_end_matches(['.', ',', ';', '!', '?'])
        .len()
}

/// The sequence that puts `text` on the clipboard of the terminal.
pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x1b\\", base64(text.as_bytes()))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::{Backend, CrosstermBackend};
    use ratatui::style::{Color, Style};

    fn urls(text: &str) -> Vec<&str> {
        find_urls(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn only_plain_http_urls_are_safe() {
        for good in [
            "https://github.com/o/r/pull/9",
            "http://localhost:3000/x?a=1&b=2#top",
            "https://en.wikipedia.org/wiki/Rust_(programming_language)",
        ] {
            assert_eq!(safe_url(good), Some(good));
        }
        for bad in [
            "",
            "https://",
            "https:///etc/passwd",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ftp://example.com/f",
            "HTTPS://example.com",
            "https://example.com/a b",
            "https://example.com/\x1b]8;;\x1b\\",
            "https://example.com/\x07",
            "https://example.com/\u{9c}",
            "https://example.com/\u{202e}",
            "https://example.com/日本",
            "https://example.com/a;b",
        ] {
            assert_eq!(safe_url(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn finds_urls_like_zellij_does() {
        assert_eq!(
            urls("see https://github.com/o/r/pull/453. Then (https://x.org/a) and"),
            vec!["https://github.com/o/r/pull/453", "https://x.org/a"]
        );
        assert_eq!(
            urls("Wiki: https://en.wikipedia.org/wiki/Rust_(lang), done"),
            vec!["https://en.wikipedia.org/wiki/Rust_(lang)"]
        );
        assert_eq!(
            urls("\"http://a.io/x\" <https://b.io/y> [https://c.io]"),
            vec!["http://a.io/x", "https://b.io/y", "https://c.io"]
        );
        // A URL cut with an ellipsis links what shows, like zellij.
        assert_eq!(
            urls("cut https://example.com/wiki… here"),
            vec!["https://example.com/wiki"]
        );
        // Glued to a word, still found.
        assert_eq!(urls("url:https://a.io/b!"), vec!["https://a.io/b"]);
        assert_eq!(
            urls("x https://a.io/one,https://a.io/two"),
            vec!["https://a.io/one,https://a.io/two"]
        );
    }

    #[test]
    fn leaves_unsafe_urls_to_zellij() {
        assert!(urls("ftp://a.io/f javascript:alert(1) file:///x").is_empty());
        assert!(urls("https://a.io/a;b=c https://a.io/日本 https:// x").is_empty());
        assert!(urls("https://a.io/\u{202e}x").is_empty());
    }

    #[test]
    fn osc8_wraps_the_text_and_closes_the_link() {
        let id = format!("{:x}", fnv1a("https://a.io"));
        assert_eq!(
            osc8("https://a.io", "a"),
            format!("\x1b]8;id={id};https://a.io\x1b\\a\x1b]8;;\x1b\\")
        );
        assert_eq!(fnv1a("https://a.io"), fnv1a("https://a.io"));
        assert_ne!(fnv1a("https://a.io"), fnv1a("https://b.io"));
    }

    #[test]
    fn osc52_is_standard_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(
            osc52("https://a.io/é"),
            "\x1b]52;c;aHR0cHM6Ly9hLmlvL8Op\x1b\\"
        );
    }

    /// The bytes ratatui's crossterm backend writes to draw `buf` on an
    /// empty screen.
    fn drawn(buf: &Buffer) -> String {
        let mut bytes = Vec::new();
        let empty = Buffer::empty(buf.area);
        CrosstermBackend::new(&mut bytes)
            .draw(empty.diff(buf).into_iter())
            .unwrap();
        String::from_utf8(bytes).unwrap()
    }

    fn strip_osc8(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find("\x1b]8;") {
            out.push_str(&rest[..at]);
            let end = rest[at..].find("\x1b\\").unwrap();
            rest = &rest[at + end + 2..];
        }
        out.push_str(rest);
        out
    }

    #[test]
    fn a_linked_buffer_draws_the_same_text_in_the_same_cells() {
        let area = Rect::new(0, 0, 30, 2);
        let mut plain = Buffer::empty(area);
        plain.set_string(
            0,
            0,
            "PR 💬1 https://a.io/x end",
            Style::new().fg(Color::Magenta),
        );
        plain.set_string(0, 1, "日本 https://b.io", Style::new());
        let mut linked = plain.clone();
        // "PR 💬1 " is 7 columns wide: 💬 takes two.
        link_cells(&mut linked, area, 0, 7, 21, "https://a.io/x");
        link_cells(&mut linked, area, 1, 5, 17, "https://b.io");

        let out = drawn(&linked);
        assert!(out.contains("\x1b]8;id="), "{out:?}");
        assert_eq!(out.matches(";https://a.io/x\x1b\\").count(), 14);
        // Without the links, the bytes are the same: same text, same
        // places, same colors.
        assert_eq!(strip_osc8(&out), drawn(&plain));
        // ratatui still sees each cell's real width.
        let cells: Vec<(u16, u16)> = Buffer::empty(area)
            .diff(&linked)
            .iter()
            .filter(|(_, _, c)| c.symbol().contains("\x1b]8;"))
            .map(|&(x, y, _)| (x, y))
            .collect();
        assert_eq!(cells.first(), Some(&(7, 0)));
        assert_eq!(cells.len(), 14 + 12);
    }

    #[test]
    fn a_redraw_sends_only_changed_cells_and_each_is_a_whole_link() {
        let area = Rect::new(0, 0, 20, 1);
        let mut before = Buffer::empty(area);
        before.set_string(0, 0, "https://a.io/abc", Style::new());
        link_cells(&mut before, area, 0, 0, 16, "https://a.io/abc");
        let mut after = Buffer::empty(area);
        after.set_string(0, 0, "https://a.io/abc", Style::new().bg(Color::DarkGray));
        link_cells(&mut after, area, 0, 0, 16, "https://a.io/abc");
        // Same links, new color: every cell goes again, each one closed.
        let changed = before.diff(&after);
        assert_eq!(changed.len(), 16);
        for (_, _, cell) in changed {
            assert!(cell.symbol().ends_with("\x1b]8;;\x1b\\"));
        }
        // Nothing changed: nothing is sent.
        assert!(after.diff(&after.clone()).is_empty());
    }

    /// The text of the cells on row `y` that carry a link.
    fn linked_text(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .filter(|s| s.contains("\x1b]8;"))
            .map(strip_osc8)
            .collect()
    }

    #[test]
    fn a_cut_url_links_only_what_zellij_takes_on_that_row() {
        let url = "https://a.io/x?y=1&z=(2)";
        for (row, linked) in [
            // The row starts the URL and ends where it was cut.
            ("https://a.io/x?", "https://a.io/x"),
            ("https://a.io/x?y=1&z=(", "https://a.io/x?y=1&z="),
            ("https://a.io/x?y=1&z=(2", "https://a.io/x?y=1&z="),
            ("https://a.io/x.", "https://a.io/x"),
            // The whole URL, and a row that goes on with it: all of it.
            (url, url),
            ("y=1&z=(2)", "y=1&z=(2)"),
            ("?", "?"),
        ] {
            let area = Rect::new(0, 0, 30, 1);
            let mut buf = Buffer::empty(area);
            buf.set_string(0, 0, row, Style::new());
            link_cells(&mut buf, area, 0, 0, row.len() as u16, url);
            assert_eq!(linked_text(&buf, 0), linked, "{row:?}");
        }
    }

    #[test]
    fn link_cells_refuses_unsafe_urls_and_stays_in_its_area() {
        let area = Rect::new(2, 0, 4, 1);
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
        buf.set_string(0, 0, "abcdefghij", Style::new());
        let before = buf.clone();
        link_cells(&mut buf, area, 0, 0, 10, "javascript:alert(1)");
        link_cells(&mut buf, area, 1, 0, 10, "https://a.io");
        assert_eq!(buf, before);
        link_cells(&mut buf, area, 0, 0, 10, "https://a.io");
        let linked: Vec<u16> = (0..10)
            .filter(|&x| buf[(x, 0)].symbol().contains("\x1b]8;"))
            .collect();
        assert_eq!(linked, vec![2, 3, 4, 5]);
    }
}
