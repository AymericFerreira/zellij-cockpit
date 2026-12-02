//! The past Claude Code conversations of a folder, for `R` in cockpit-tree.
//!
//! Claude Code keeps each conversation in
//! `~/.claude/projects/<folder>/<id>.jsonl`. `<folder>` is the folder it
//! ran in, with each character other than a letter or a digit turned into
//! `-`. A name longer than 200 characters is cut, and Claude Code adds a
//! hash of the whole path. Each line of the file is a JSON record.
//!
//! The title comes from these records, the first one found wins:
//! - `custom-title`: the name you gave it with `/rename`,
//! - `ai-title`: the title Claude Code made up,
//! - `summary`: the summary older versions wrote,
//! - the first message you typed,
//! - `last-prompt`: the last message you typed.
//!
//! Claude Code writes the title records again near the end of the file as
//! the conversation goes on. So only the start and the end of each file are
//! read: a conversation file can be tens of MB.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::Value;

/// How much of the start of a file is read, for the first message.
pub const HEAD_BYTES: u64 = 256 * 1024;
/// How much of the end of a file is read, for the title records.
pub const TAIL_BYTES: u64 = 256 * 1024;
/// Titles are cut to this many characters.
pub const TITLE_CHARS: usize = 120;

/// One past conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    /// The conversation id, for `claude --resume`.
    pub id: String,
    pub title: String,
    /// When the file last changed, in ms since the epoch.
    pub modified_ms: u64,
}

/// Past this, Claude Code cuts the folder name and adds a hash.
pub const FOLDER_CHARS: usize = 200;

/// The name of the folder under `~/.claude/projects` that holds the
/// conversations started in `cwd`, before any cut. Claude Code works on
/// UTF-16 units, so a character outside the BMP, like an emoji, gives two
/// dashes.
pub fn project_folder(cwd: &str) -> String {
    let mut out = String::with_capacity(cwd.len());
    for c in cwd.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            out.extend(std::iter::repeat_n('-', c.len_utf16()));
        }
    }
    out
}

/// The folder of `cwd` among the folder `names` under
/// `~/.claude/projects`. A long name ends in a hash this code cannot make,
/// so it is found by its cut start, when only one folder has that start.
pub fn find_folder<'a>(cwd: &str, names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let full = project_folder(cwd);
    let mut names = names.into_iter();
    if full.len() <= FOLDER_CHARS {
        return names.find(|n| *n == full);
    }
    let start = format!("{}-", &full[..FOLDER_CHARS]);
    let mut found = names.filter(|n| n.starts_with(&start));
    match (found.next(), found.next()) {
        (Some(one), None) => Some(one),
        _ => None,
    }
}

/// The title of a conversation, from the start (`head`) and the end
/// (`tail`) of its file. Either can end in a cut line: lines that are not
/// JSON are skipped. None when nothing in it can be a title.
pub fn title(head: &str, tail: &str) -> Option<String> {
    let mut custom = None;
    let mut ai = None;
    let mut summary = None;
    let mut first = None;
    let mut last = None;
    // The tail comes last, so its records win: they are the newest.
    for line in head.lines().chain(tail.lines()) {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let text = |key: &str| record[key].as_str().map(one_line).filter(|t| !t.is_empty());
        match record["type"].as_str() {
            Some("custom-title") => custom = text("customTitle").or(custom),
            Some("ai-title") => ai = text("aiTitle").or(ai),
            Some("summary") => summary = text("summary").or(summary),
            Some("last-prompt") => last = text("lastPrompt").or(last),
            Some("user") if first.is_none() => first = typed(&record),
            _ => {}
        }
    }
    custom
        .or(ai)
        .or(summary)
        .or(first)
        .or(last)
        // The text comes from files: no escape sequence may reach the terminal.
        .map(|t| cut(&crate::preview::printable(&t), TITLE_CHARS))
}

/// What you typed in a `user` record, or None when the record is not a
/// message you typed: a tool result, a note Claude Code added, a subagent's.
fn typed(record: &Value) -> Option<String> {
    if record["isMeta"].as_bool() == Some(true) || record["isSidechain"].as_bool() == Some(true) {
        return None;
    }
    let content = &record["message"]["content"];
    let text = match content.as_str() {
        Some(text) => text.to_owned(),
        // A message with an image comes as a list of blocks. A tool result
        // has no text block.
        None => content
            .as_array()?
            .iter()
            .filter(|b| b["type"].as_str() == Some("text"))
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join(" "),
    };
    let text = text.trim();
    // A slash command: show it the way you typed it.
    if let Some(name) = between(text, "<command-name>", "</command-name>") {
        let args = between(text, "<command-args>", "</command-args>").unwrap_or("");
        return Some(one_line(&format!("{name} {args}"))).filter(|t| !t.is_empty());
    }
    const NOT_TYPED: [&str; 5] = [
        "<local-command-",
        "<command-message>",
        "<system-reminder>",
        "Caveat:",
        "[Request interrupted",
    ];
    if text.is_empty() || NOT_TYPED.iter().any(|p| text.starts_with(p)) {
        return None;
    }
    Some(one_line(text))
}

/// The text between `open` and `close`.
fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let len = text[start..].find(close)?;
    Some(text[start..start + len].trim())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max - 1).collect();
    format!("{}…", kept.trim_end())
}

/// Leave out the conversations in `running`, and put the newest first.
pub fn newest_first(mut list: Vec<Conversation>, running: &HashSet<String>) -> Vec<Conversation> {
    list.retain(|c| !running.contains(&c.id));
    list.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms).then(a.id.cmp(&b.id)));
    list
}

/// The past conversations started in `cwd`, newest first, without the ones
/// in `running`. `projects` is `~/.claude/projects`. A folder with no
/// conversation yet gives an empty list.
pub fn read(
    projects: &Path,
    cwd: &str,
    running: &HashSet<String>,
) -> Result<Vec<Conversation>, String> {
    let names: Vec<String> = match std::fs::read_dir(projects) {
        Ok(entries) => entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", projects.display())),
    };
    let Some(folder) = find_folder(cwd, names.iter().map(String::as_str)) else {
        return Ok(Vec::new());
    };
    let dir = projects.join(folder);
    let entries =
        std::fs::read_dir(&dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut list = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        // Only a file, not a link: a link could point anywhere.
        let Some(meta) = entry.metadata().ok().filter(|m| m.is_file()) else {
            continue;
        };
        if running.contains(id) {
            continue;
        }
        let Ok((head, tail)) = head_and_tail(&path, meta.len()) else {
            continue;
        };
        let Some(title) = title(&head, &tail) else {
            continue;
        };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        list.push(Conversation {
            id: id.to_owned(),
            title,
            modified_ms,
        });
    }
    Ok(newest_first(list, running))
}

/// The start and the end of a file. A small file is read once, as the head.
fn head_and_tail(path: &Path, len: u64) -> std::io::Result<(String, String)> {
    let mut file = File::open(path)?;
    let mut head = Vec::new();
    (&mut file).take(HEAD_BYTES).read_to_end(&mut head)?;
    let mut tail = Vec::new();
    if len > HEAD_BYTES {
        file.seek(SeekFrom::Start(
            len.saturating_sub(TAIL_BYTES).max(HEAD_BYTES),
        ))?;
        file.take(TAIL_BYTES).read_to_end(&mut tail)?;
    }
    Ok((
        String::from_utf8_lossy(&head).into_owned(),
        String::from_utf8_lossy(&tail).into_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lines(records: &[Value]) -> String {
        records.iter().map(|r| format!("{r}\n")).collect()
    }

    fn user(content: Value) -> Value {
        json!({"type": "user", "message": {"role": "user", "content": content}})
    }

    #[test]
    fn project_folder_turns_each_other_character_into_a_dash() {
        assert_eq!(
            project_folder("/home/me/Work/zellij-cockpit"),
            "-home-me-Work-zellij-cockpit"
        );
        assert_eq!(
            project_folder("/home/me/Work/repo/.claude/worktrees/a_b c"),
            "-home-me-Work-repo--claude-worktrees-a-b-c"
        );
        assert_eq!(project_folder("/w/café/🦀"), "-w-caf----");
    }

    #[test]
    fn find_folder_matches_a_long_name_by_its_start() {
        assert_eq!(find_folder("/w/a", ["-w-b", "-w-a"]), Some("-w-a"));
        assert_eq!(find_folder("/w/a", ["-w-a-b"]), None);
        let long = format!("/w/{}", "x".repeat(300));
        let start = &project_folder(&long)[..FOLDER_CHARS];
        let hashed = format!("{start}-k3j2");
        assert_eq!(
            find_folder(&long, [hashed.as_str(), "-w-a"]),
            Some(hashed.as_str())
        );
        // Two folders share the start: no way to tell which one is right.
        let other = format!("{start}-zz9");
        assert_eq!(find_folder(&long, [hashed.as_str(), other.as_str()]), None);
    }

    #[test]
    fn a_custom_title_wins_over_everything() {
        let head = lines(&[
            user(json!("fix the bar")),
            json!({"type": "ai-title", "aiTitle": "Fix the bar"}),
            json!({"type": "custom-title", "customTitle": "bar work"}),
        ]);
        assert_eq!(title(&head, ""), Some("bar work".into()));
    }

    #[test]
    fn the_newest_title_wins() {
        let head = lines(&[json!({"type": "ai-title", "aiTitle": "Old"})]);
        let tail = lines(&[
            json!({"type": "ai-title", "aiTitle": "New"}),
            json!({"type": "ai-title", "aiTitle": ""}),
        ]);
        assert_eq!(title(&head, &tail), Some("New".into()));
    }

    #[test]
    fn an_ai_title_wins_over_a_summary_and_the_first_message() {
        let head = lines(&[
            json!({"type": "summary", "summary": "Bar fix"}),
            user(json!("fix the bar")),
        ]);
        let tail = lines(&[json!({"type": "ai-title", "aiTitle": "Fix the bar"})]);
        assert_eq!(title(&head, &tail), Some("Fix the bar".into()));
        assert_eq!(title(&head, ""), Some("Bar fix".into()));
    }

    #[test]
    fn without_a_title_the_first_typed_message_is_used() {
        let head = lines(&[
            json!({"type": "file-history-snapshot"}),
            json!({"type": "user", "isMeta": true,
                   "message": {"content": "<local-command-caveat>Caveat: ...</local-command-caveat>"}}),
            user(json!(
                "<local-command-stdout>Set model</local-command-stdout>"
            )),
            json!({"type": "user", "isSidechain": true, "message": {"content": "a subagent task"}}),
            user(json!([{"type": "tool_result", "content": "ok"}])),
            user(json!("  Why is   the\nswap so big?  ")),
            user(json!("second message")),
        ]);
        let tail = lines(&[json!({"type": "last-prompt", "lastPrompt": "thanks"})]);
        assert_eq!(title(&head, &tail), Some("Why is the swap so big?".into()));
    }

    #[test]
    fn a_message_with_an_image_uses_its_text_blocks() {
        let head = lines(&[user(json!([
            {"type": "image", "source": {}},
            {"type": "text", "text": "what is this?"}
        ]))]);
        assert_eq!(title(&head, ""), Some("what is this?".into()));
    }

    #[test]
    fn a_slash_command_shows_as_typed() {
        let head = lines(&[user(json!(
            "<command-name>/review</command-name>\n<command-message>review</command-message>\n<command-args>42</command-args>"
        ))]);
        assert_eq!(title(&head, ""), Some("/review 42".into()));
    }

    #[test]
    fn the_last_prompt_is_the_last_resort() {
        let tail = lines(&[json!({"type": "last-prompt", "lastPrompt": "go on"})]);
        assert_eq!(title("", &tail), Some("go on".into()));
        assert_eq!(title("", ""), None);
    }

    #[test]
    fn cut_lines_are_skipped() {
        let head = format!(
            "{}\n{{\"type\":\"user\",\"message\":{{\"content\":\"cut he",
            json!({"type": "ai-title", "aiTitle": "Kept"})
        );
        // The tail starts in the middle of a line.
        let tail = format!(
            "le\"}}}}\n{}\n",
            json!({"type": "custom-title", "customTitle": "Named"})
        );
        assert_eq!(title(&head, &tail), Some("Named".into()));
    }

    #[test]
    fn a_title_has_no_escape_sequence() {
        let head = lines(&[json!({"type": "ai-title", "aiTitle": "red \u{1b}[31mtext\u{7}"})]);
        assert_eq!(title(&head, ""), Some("red [31mtext".into()));
    }

    #[test]
    fn a_long_title_is_cut() {
        let long = "word ".repeat(100);
        let head = lines(&[user(json!(long))]);
        let got = title(&head, "").unwrap();
        assert_eq!(got.chars().count(), TITLE_CHARS);
        assert!(got.ends_with('…'));
    }

    #[test]
    fn newest_first_leaves_out_the_running_ones() {
        let c = |id: &str, ms: u64| Conversation {
            id: id.into(),
            title: id.into(),
            modified_ms: ms,
        };
        let running = HashSet::from(["b".to_owned()]);
        let got = newest_first(vec![c("a", 1), c("b", 3), c("c", 2)], &running);
        assert_eq!(got, [c("c", 2), c("a", 1)]);
    }

    #[test]
    fn read_lists_the_folder_newest_first() {
        let projects =
            std::env::temp_dir().join(format!("cockpit-conversations-{}", std::process::id()));
        let dir = projects.join("-work-repo");
        std::fs::create_dir_all(dir.join("old/subagents")).unwrap();
        let write = |name: &str, records: &[Value]| {
            std::fs::write(dir.join(name), lines(records)).unwrap();
        };
        write("old.jsonl", &[user(json!("first try"))]);
        write(
            "new.jsonl",
            &[json!({"type": "ai-title", "aiTitle": "Second try"})],
        );
        write("live.jsonl", &[user(json!("running now"))]);
        write("empty.jsonl", &[json!({"type": "file-history-snapshot"})]);
        write("notes.txt", &[user(json!("not a conversation"))]);
        // A big file: the title is only in its tail.
        let mut big = lines(&[user(json!("big start"))]);
        big.push_str(&format!(
            "{}\n",
            json!({"type": "x", "pad": "p".repeat(600 * 1024)})
        ));
        big.push_str(&lines(&[json!({"type": "ai-title", "aiTitle": "Big one"})]));
        std::fs::write(dir.join("big.jsonl"), big).unwrap();
        let at = |name: &str, s: u64| {
            let t = UNIX_EPOCH + std::time::Duration::from_secs(s);
            File::options()
                .write(true)
                .open(dir.join(name))
                .unwrap()
                .set_modified(t)
                .unwrap();
        };
        at("old.jsonl", 1_000);
        at("new.jsonl", 3_000);
        at("big.jsonl", 2_000);
        let running = HashSet::from(["live".to_owned()]);
        let got = read(&projects, "/work/repo", &running);
        let missing = read(&projects, "/work/other", &running);
        let _ = std::fs::remove_dir_all(&projects);
        let got: Vec<(String, String, u64)> = got
            .unwrap()
            .into_iter()
            .map(|c| (c.id, c.title, c.modified_ms))
            .collect();
        assert_eq!(
            got,
            [
                ("new".into(), "Second try".into(), 3_000_000),
                ("big".into(), "Big one".into(), 2_000_000),
                ("old".into(), "first try".into(), 1_000_000),
            ]
        );
        assert_eq!(missing, Ok(Vec::new()));
    }
}
