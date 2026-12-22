//! The status file: a short text for each repo row of the tree, and a count
//! for the bar.
//!
//! Another program, for example a task board, may write
//! `status.json` in `pr::config_dir`. cockpit only reads it. With no file,
//! nothing changes. The writer should write a temp file and rename it, so
//! cockpit never reads half a file.
//!
//! ```json
//! {
//!   "version": 1,
//!   "updated": 1797540300,
//!   "bar": { "label": "tasks", "count": 57 },
//!   "repos": {
//!     "/home/me/src/shop": {
//!       "text": "2 need you · 1 plan waits",
//!       "url": "https://board.example.com/?show=shop"
//!     }
//!   }
//! }
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::types::Board;

/// Data up to this old shows as is.
pub const FRESH_SECS: u64 = 10 * 60;
/// Data older than this shows nowhere.
pub const SHOWN_SECS: u64 = 60 * 60;
/// A repo's text is cut to this many characters.
pub const TEXT_CHARS: usize = 40;
/// The bar's label is cut to this many characters.
pub const LABEL_CHARS: usize = 20;

/// The status file: `status.json` in `pr::config_dir`.
pub fn file() -> Option<PathBuf> {
    Some(crate::pr::config_dir()?.join("status.json"))
}

/// The status file, read and checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    /// When the writer wrote it, in Unix seconds.
    pub updated: u64,
    pub bar: Option<Board>,
    /// By the repo's main checkout path, as the tree groups panes.
    pub repos: HashMap<String, Entry>,
}

/// What the file says about one repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Printable, and at most `TEXT_CHARS` characters.
    pub text: String,
    /// Only ever a `link::safe_url`.
    pub url: Option<String>,
}

/// A repo's text, as the tree shows it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    pub url: Option<String>,
    /// "25m old" when the data is no longer fresh. The tree shows it dim.
    pub old: Option<String>,
}

/// How old the data is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Age {
    /// Shown as is.
    Fresh,
    /// Shown dim on the tree, with its age in minutes. Not on the bar.
    Old(u64),
    /// Shown nowhere.
    Gone,
}

/// The age of data written at `updated`, at `now`, both in Unix seconds.
/// A time in the future counts as fresh: the clocks may differ a little.
/// `parse` refuses a time more than `FRESH_SECS` ahead.
pub fn age(updated: u64, now: u64) -> Age {
    let secs = now.saturating_sub(updated);
    if secs <= FRESH_SECS {
        Age::Fresh
    } else if secs <= SHOWN_SECS {
        Age::Old(secs / 60)
    } else {
        Age::Gone
    }
}

/// The largest status file cockpit reads, in KiB. The tree reads it every
/// 2 seconds and the bar every 3: a huge file would slow both.
pub const MAX_KIB: u64 = 256;

/// Read the status file at `path`, at `now` in Unix seconds. Ok(None): no
/// file. A file above `MAX_KIB` is refused before it is read.
pub fn load(path: &Path, now: u64) -> Result<Option<Status>, String> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let max = MAX_KIB * 1024;
    let too_big = |bytes: u64| {
        format!(
            "status.json is too big ({} KiB, at most {MAX_KIB})",
            bytes.div_ceil(1024)
        )
    };
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if size > max {
        return Err(too_big(size));
    }
    // The file may grow between the check and the read: read one byte past
    // the limit at most.
    let mut text = String::new();
    file.take(max + 1)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if text.len() as u64 > max {
        return Err(too_big(text.len() as u64));
    }
    parse(&text, now).map(Some)
}

#[derive(Deserialize)]
struct Version {
    version: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct RawStatus {
    updated: u64,
    #[serde(default)]
    bar: Option<RawBar>,
    #[serde(default)]
    repos: HashMap<String, RawEntry>,
}

#[derive(Deserialize)]
struct RawBar {
    #[serde(default)]
    label: String,
    count: u64,
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(default)]
    text: String,
    #[serde(default)]
    url: Option<String>,
}

/// Read the text of a status file, at `now` in Unix seconds. The version
/// is checked first, so a newer file says so, and not that its shape is
/// wrong.
pub fn parse(text: &str, now: u64) -> Result<Status, String> {
    let bad = |e: serde_json::Error| format!("not valid JSON: {e}");
    let version: Version = serde_json::from_str(text).map_err(bad)?;
    match version.version {
        Some(v) if v == 1 => {}
        Some(v) => return Err(format!("version {v}, cockpit reads version 1")),
        None => return Err("no version".to_owned()),
    }
    let raw: RawStatus = serde_json::from_str(text).map_err(bad)?;
    // Milliseconds would stay fresh for ever.
    if raw.updated > now.saturating_add(FRESH_SECS) {
        return Err("updated is in the future: use Unix seconds".to_owned());
    }
    let repos = raw
        .repos
        .into_iter()
        .map(|(path, entry)| {
            let url = entry
                .url
                .as_deref()
                .and_then(crate::link::safe_url)
                .map(str::to_owned);
            let text = cut(&entry.text, TEXT_CHARS);
            (path, Entry { text, url })
        })
        .collect();
    let bar = raw.bar.map(|b| Board {
        label: cut(&b.label, LABEL_CHARS),
        count: b.count,
    });
    Ok(Status {
        updated: raw.updated,
        bar,
        repos,
    })
}

/// `text` without control characters, trimmed, and cut to `max`
/// characters with "…" when longer.
pub fn cut(text: &str, max: usize) -> String {
    let text = crate::preview::printable(text);
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

impl Status {
    /// What the bar shows now. None when the data is not fresh, or the
    /// count is 0.
    pub fn bar_now(&self, now: u64) -> Option<Board> {
        if age(self.updated, now) != Age::Fresh {
            return None;
        }
        self.bar.clone().filter(|b| b.count > 0)
    }

    /// What the tree shows now on the row of the repo at `path`. None when
    /// the file says nothing about it, or the data is too old.
    pub fn note(&self, path: &str, now: u64) -> Option<Note> {
        let old = match age(self.updated, now) {
            Age::Fresh => None,
            Age::Old(minutes) => Some(format!("{minutes}m old")),
            Age::Gone => return None,
        };
        let entry = self.repos.get(path)?;
        Some(Note {
            text: entry.text.clone(),
            url: entry.url.clone(),
            old,
        })
    }

    /// The data still shows: the file counts as there.
    pub fn shown(&self, now: u64) -> bool {
        age(self.updated, now) != Age::Gone
    }

    /// Some repo has a board link now, so `b` is worth showing in the help.
    pub fn has_links(&self, now: u64) -> bool {
        self.shown(now) && self.repos.values().any(|e| e.url.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_797_540_300;

    fn file(updated: u64) -> String {
        format!(
            r#"{{
                "version": 1,
                "updated": {updated},
                "bar": {{ "label": "tasks", "count": 57 }},
                "repos": {{
                    "/home/me/src/shop": {{
                        "text": "2 need you · 1 plan waits",
                        "url": "https://board.example.com/?show=shop"
                    }},
                    "/home/me/src/mill": {{ "text": "1 need you" }}
                }}
            }}"#
        )
    }

    #[test]
    fn reads_a_good_file() {
        let status = parse(&file(NOW), NOW).unwrap();
        assert_eq!(
            status.bar_now(NOW),
            Some(Board {
                label: "tasks".to_owned(),
                count: 57
            })
        );
        assert_eq!(
            status.note("/home/me/src/shop", NOW),
            Some(Note {
                text: "2 need you · 1 plan waits".to_owned(),
                url: Some("https://board.example.com/?show=shop".to_owned()),
                old: None,
            })
        );
        let mill = status.note("/home/me/src/mill", NOW).unwrap();
        assert_eq!((mill.text.as_str(), mill.url), ("1 need you", None));
        assert_eq!(status.note("/home/me/src/other", NOW), None);
        assert!(status.has_links(NOW));
    }

    #[test]
    fn bad_json_is_an_error() {
        let e = parse("{ \"version\": 1, ", NOW).unwrap_err();
        assert!(e.starts_with("not valid JSON"), "{e}");
        let e = parse(r#"{ "version": 1 }"#, NOW).unwrap_err();
        assert!(e.starts_with("not valid JSON"), "{e}");
        let e = parse(r#"{ "version": 1, "updated": "soon" }"#, NOW).unwrap_err();
        assert!(e.starts_with("not valid JSON"), "{e}");
    }

    #[test]
    fn another_version_is_an_error() {
        // Its shape may differ: the version says why, not the shape.
        let e = parse(r#"{ "version": 2, "when": "now" }"#, NOW).unwrap_err();
        assert_eq!(e, "version 2, cockpit reads version 1");
        let e = parse(r#"{ "version": "1", "updated": 1 }"#, NOW).unwrap_err();
        assert_eq!(e, "version \"1\", cockpit reads version 1");
        assert_eq!(parse(r#"{ "updated": 1 }"#, NOW).unwrap_err(), "no version");
    }

    #[test]
    fn a_missing_file_is_no_status() {
        let dir = std::env::temp_dir().join(format!("cockpit-status-{}", std::process::id()));
        assert_eq!(load(&dir.join("status.json"), NOW), Ok(None));
    }

    #[test]
    fn the_text_is_cut_to_40_and_loses_control_characters() {
        let long = "a".repeat(50);
        let text = format!(
            r#"{{ "version": 1, "updated": {NOW}, "repos": {{
                "/a": {{ "text": "{long}" }},
                "/b": {{ "text": "2 need\u001b[2J you\n" }},
                "/c": {{ "text": "{exact}" }}
            }} }}"#,
            exact = "b".repeat(40)
        );
        let status = parse(&text, NOW).unwrap();
        let a = status.note("/a", NOW).unwrap().text;
        assert_eq!(a.chars().count(), 40);
        assert_eq!(a, format!("{}…", "a".repeat(39)));
        assert_eq!(status.note("/b", NOW).unwrap().text, "2 need[2J you");
        assert_eq!(status.note("/c", NOW).unwrap().text, "b".repeat(40));
    }

    #[test]
    fn an_unsafe_url_is_dropped() {
        for url in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://board.example.com/a;b",
            "https://board.example.com/a b",
            "https://",
        ] {
            let text = format!(
                r#"{{ "version": 1, "updated": {NOW}, "repos": {{ "/a": {{ "text": "x", "url": {} }} }} }}"#,
                serde_json::to_string(url).unwrap()
            );
            let status = parse(&text, NOW).unwrap();
            assert_eq!(status.note("/a", NOW).unwrap().url, None, "{url}");
            assert!(!status.has_links(NOW), "{url}");
        }
    }

    #[test]
    fn old_data_is_dim_then_gone() {
        assert_eq!(age(NOW, NOW), Age::Fresh);
        assert_eq!(age(NOW + 300, NOW), Age::Fresh);
        assert_eq!(age(NOW - FRESH_SECS, NOW), Age::Fresh);
        assert_eq!(age(NOW - FRESH_SECS - 1, NOW), Age::Old(10));
        assert_eq!(age(NOW - SHOWN_SECS, NOW), Age::Old(60));
        assert_eq!(age(NOW - SHOWN_SECS - 1, NOW), Age::Gone);

        let status = parse(&file(NOW - 25 * 60 - 5), NOW).unwrap();
        let shop = status.note("/home/me/src/shop", NOW).unwrap();
        assert_eq!(shop.old.as_deref(), Some("25m old"));
        assert!(shop.url.is_some());
        // The bar hides its number once the data is not fresh.
        assert_eq!(status.bar_now(NOW), None);

        let status = parse(&file(NOW - 2 * 60 * 60), NOW).unwrap();
        assert_eq!(status.note("/home/me/src/shop", NOW), None);
        assert!(!status.shown(NOW));
        assert!(!status.has_links(NOW));
    }

    #[test]
    fn the_bar_hides_a_zero_count() {
        let text = format!(
            r#"{{ "version": 1, "updated": {NOW}, "bar": {{ "label": "tasks", "count": 0 }} }}"#
        );
        assert_eq!(parse(&text, NOW).unwrap().bar_now(NOW), None);
        let text = format!(r#"{{ "version": 1, "updated": {NOW} }}"#);
        assert_eq!(parse(&text, NOW).unwrap().bar_now(NOW), None);
    }

    #[test]
    fn a_time_far_in_the_future_is_an_error() {
        let text = |updated: u64| format!(r#"{{ "version": 1, "updated": {updated} }}"#);
        let status = parse(&text(NOW + FRESH_SECS), NOW).unwrap();
        assert_eq!(age(status.updated, NOW), Age::Fresh);
        let why = "updated is in the future: use Unix seconds";
        assert_eq!(parse(&text(NOW + FRESH_SECS + 1), NOW).unwrap_err(), why);
        // Milliseconds, by mistake.
        assert_eq!(parse(&text(NOW * 1000), NOW).unwrap_err(), why);
    }

    #[test]
    fn a_file_too_big_is_refused() {
        let dir = std::env::temp_dir().join(format!("cockpit-status-big-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("status.json");
        let good = format!(r#"{{ "version": 1, "updated": {NOW} }}"#);
        // Padded with spaces to exactly the limit: still read.
        let at_limit = good.clone() + &" ".repeat((MAX_KIB * 1024) as usize - good.len());
        std::fs::write(&path, &at_limit).unwrap();
        assert!(load(&path, NOW).unwrap().is_some());
        std::fs::write(&path, format!("{at_limit}{}", " ".repeat(1024))).unwrap();
        assert_eq!(
            load(&path, NOW).unwrap_err(),
            "status.json is too big (257 KiB, at most 256)"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
