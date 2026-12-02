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
//!
//! A repo's conversations are not all in one folder. A conversation started
//! in a git worktree, or in a sub-folder, has the folder of that path. The
//! folder name cannot tell which repo it belongs to: `-` stands for many
//! characters, so `repo-old` and `repo/old` give the same name. So each
//! file is checked by the `cwd` its records hold: the folder Claude Code ran
//! in. The first one is where the conversation started, as Claude Code
//! itself reads it. A conversation can `cd` elsewhere later, so later
//! `cwd`s do not count.
//!
//! The transcripts of subagents, in `<id>/subagents/`, are left out:
//! `claude --resume` takes only a conversation id. Their work is part of the
//! conversation that started them.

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
    /// The folder it started in: the repo, a worktree, or a sub-folder.
    pub cwd: String,
    /// Where it started, short, when that is not the repo folder itself.
    pub place: Option<String>,
    /// Its folder is gone, like a deleted worktree.
    pub gone: bool,
}

/// The folder a conversation runs in when it is resumed: the one it
/// started in, or the repo when that one is gone. Claude Code finds the
/// conversation from any folder, by its id.
pub fn resume_in<'a>(conversation: &'a Conversation, repo: &'a str) -> &'a str {
    if conversation.gone {
        repo
    } else {
        &conversation.cwd
    }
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

/// The folders among `names` that can hold conversations of the repo at
/// `repo`: the exact folder of the repo and of each of its `worktrees`, and
/// every folder whose name starts like the repo's, for its sub-folders and
/// deleted worktrees. Some of these are another repo's, like `repo-old`:
/// `belongs` tells them apart by the `cwd` inside the files.
///
/// No worktree at all means `repo` is not a git repo: a git repo lists at
/// least its main checkout. Then `repo` is just a folder, like the home
/// folder, and only its exact folder counts: the folders below it are not
/// one project.
pub fn candidates<'a>(repo: &str, worktrees: &[String], names: &'a [String]) -> Vec<&'a str> {
    let names_str = || names.iter().map(String::as_str);
    let mut found: Vec<&str> = std::iter::once(repo)
        .chain(worktrees.iter().map(String::as_str))
        .filter_map(|path| find_folder(path, names_str()))
        .collect();
    if worktrees.is_empty() {
        return found;
    }
    let full = project_folder(repo);
    let start = format!("{}-", &full[..full.len().min(FOLDER_CHARS)]);
    found.extend(names_str().filter(|n| n.starts_with(&start)));
    found.sort_unstable();
    found.dedup();
    found
}

/// Whether the folder `cwd` is in the repo at `repo`: the repo itself, a
/// folder inside it, or one of its `worktrees`, wherever they are.
pub fn belongs(cwd: &str, repo: &str, worktrees: &[String]) -> bool {
    within(cwd, repo) || worktrees.iter().any(|w| within(cwd, w))
}

/// `path` is `folder` or inside it. Compares whole names, so `/w/repo-old`
/// is not inside `/w/repo`.
pub fn within(path: &str, folder: &str) -> bool {
    let path = path.trim_end_matches('/');
    let folder = folder.trim_end_matches('/');
    path == folder
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Leave out the conversations that started in a repo of its own inside the
/// repo folder, like a vendored repo: they go with that repo, as its panes
/// do. `root_of` gives the repo root a folder groups under, None when git
/// cannot tell. For a folder that is gone, it should answer for the nearest
/// folder above it that still exists.
pub fn without_inner_repos(
    mut list: Vec<Conversation>,
    repo: &str,
    worktrees: &[String],
    mut root_of: impl FnMut(&str) -> Option<String>,
) -> Vec<Conversation> {
    let repo = repo.trim_end_matches('/');
    list.retain(|c| {
        let cwd = c.cwd.trim_end_matches('/');
        // A worktree is the repo's for sure. The main checkout is in the
        // list too, but a folder inside it can be another repo.
        let in_worktree = worktrees
            .iter()
            .map(|w| w.trim_end_matches('/'))
            .any(|w| w != repo && within(cwd, w));
        cwd == repo || in_worktree || root_of(cwd).is_none_or(|r| r.trim_end_matches('/') == repo)
    });
    list
}

/// Where a conversation started, short, to show beside its title. None for
/// the repo folder itself. A worktree shows by its folder name, a
/// sub-folder by its path in the repo.
pub fn place(cwd: &str, repo: &str, worktrees: &[String]) -> Option<String> {
    let cwd = cwd.trim_end_matches('/');
    let repo = repo.trim_end_matches('/');
    if cwd == repo {
        return None;
    }
    // The longest worktree first: a worktree can be inside the repo folder.
    let worktree = worktrees
        .iter()
        .map(|w| w.trim_end_matches('/'))
        .filter(|w| *w != repo && within(cwd, w))
        .max_by_key(|w| w.len());
    let short = match worktree {
        Some(w) => {
            let name = w.rsplit('/').next().unwrap_or(w);
            format!("{name}{}", &cwd[w.len()..])
        }
        None => match cwd.strip_prefix(repo).and_then(|r| r.strip_prefix('/')) {
            // Claude Code puts its own worktrees there: the name is enough.
            Some(inside) => inside
                .strip_prefix(".claude/worktrees/")
                .unwrap_or(inside)
                .to_owned(),
            None => cwd.rsplit('/').next().unwrap_or(cwd).to_owned(),
        },
    };
    Some(cut(&crate::preview::printable(&short), PLACE_CHARS))
}

/// Places are cut to this many characters.
pub const PLACE_CHARS: usize = 24;

/// The paths of the worktrees in the output of
/// `git worktree list --porcelain`. The first one is the main checkout.
pub fn worktree_paths(porcelain: &str) -> Vec<String> {
    porcelain
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The folder a conversation started in, from the start (`head`) and the
/// end (`tail`) of its file: the first `cwd` of its records. When Claude
/// Code moved the conversation to another folder, with `/cd`, it wrote a
/// `relocated` record, and the newest one wins.
pub fn started_in(head: &str, tail: &str) -> Option<String> {
    let mut first = None;
    let mut moved = None;
    for line in head.lines().chain(tail.lines()) {
        // Most lines hold neither: skip them without parsing.
        if !line.contains("\"cwd\"") && !line.contains("\"relocatedCwd\"") {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if record["type"].as_str() == Some("relocated")
            && let Some(cwd) = record["relocatedCwd"].as_str().filter(|c| !c.is_empty())
        {
            moved = Some(cwd.to_owned());
        } else if first.is_none()
            && let Some(cwd) = record["cwd"].as_str().filter(|c| !c.is_empty())
        {
            first = Some(cwd.to_owned());
        }
    }
    moved.or(first)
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

/// Leave out the conversations in `running`, and put the newest first. An
/// id found twice, in two folders, is kept once: the newest file.
pub fn newest_first(mut list: Vec<Conversation>, running: &HashSet<String>) -> Vec<Conversation> {
    list.retain(|c| !running.contains(&c.id));
    list.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms).then(a.id.cmp(&b.id)));
    let mut seen = HashSet::new();
    list.retain(|c| seen.insert(c.id.clone()));
    list
}

/// The past conversations of the repo at `repo`, newest first, without the
/// ones in `running`. `projects` is `~/.claude/projects`. `worktrees` are
/// the repo's live worktrees, from `git worktree list`. A conversation
/// counts when it started in the repo folder, in a folder inside it, or in
/// one of these worktrees. A worktree deleted since counts only when it was
/// inside the repo folder, like Claude Code's own `.claude/worktrees/`:
/// nothing else in the files tells which repo it was. A repo with no
/// conversation yet gives an empty list.
pub fn read(
    projects: &Path,
    repo: &str,
    worktrees: &[String],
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
    let own = find_folder(repo, names.iter().map(String::as_str));
    let mut list = Vec::new();
    for folder in candidates(repo, worktrees, &names) {
        let dir = projects.join(folder);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            // The repo's own folder must be readable. Another one, maybe
            // not even this repo's, is skipped.
            Err(e) if Some(folder) == own => {
                return Err(format!("cannot read {}: {e}", dir.display()));
            }
            Err(_) => continue,
        };
        // The repo or the worktree whose own folder this is, if any.
        let named = std::iter::once(repo)
            .chain(worktrees.iter().map(String::as_str))
            .find(|path| find_folder(path, [folder]).is_some());
        for entry in entries.flatten() {
            if let Some(found) = conversation(&entry, repo, worktrees, running, named) {
                list.push(found);
            }
        }
    }
    Ok(newest_first(list, running))
}

/// The conversation in the file `entry`, if it is one of the repo's.
/// `named`: the repo or the worktree whose own folder holds the file. A
/// file with no `cwd` at all started there.
fn conversation(
    entry: &std::fs::DirEntry,
    repo: &str,
    worktrees: &[String],
    running: &HashSet<String>,
    named: Option<&str>,
) -> Option<Conversation> {
    let path = entry.path();
    if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
        return None;
    }
    let id = path.file_stem().and_then(|s| s.to_str())?;
    // Only a file, not a link: a link could point anywhere.
    let meta = entry.metadata().ok().filter(|m| m.is_file())?;
    if running.contains(id) {
        return None;
    }
    let (head, tail) = head_and_tail(&path, meta.len()).ok()?;
    let cwd = match started_in(&head, &tail) {
        Some(cwd) if belongs(&cwd, repo, worktrees) => cwd,
        // Another folder with the same name, like `/w/repo_old` for
        // `/w/repo-old`, or one that only `cd`ed into the repo later.
        Some(_) => return None,
        None => named?.to_owned(),
    };
    let title = title(&head, &tail)?;
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64);
    Some(Conversation {
        id: id.to_owned(),
        title,
        modified_ms,
        place: place(&cwd, repo, worktrees),
        gone: !Path::new(&cwd).is_dir(),
        cwd,
    })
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
        let running = HashSet::from(["b".to_owned()]);
        let got = newest_first(vec![at("a", 1), at("b", 3), at("c", 2)], &running);
        assert_eq!(got, [at("c", 2), at("a", 1)]);
    }

    fn at(id: &str, ms: u64) -> Conversation {
        Conversation {
            id: id.into(),
            title: id.into(),
            modified_ms: ms,
            cwd: "/w/repo".into(),
            place: None,
            gone: false,
        }
    }

    #[test]
    fn newest_first_keeps_an_id_once() {
        let mut old = at("a", 1);
        old.cwd = "/w/repo/old".into();
        let got = newest_first(vec![old, at("b", 2), at("a", 3)], &HashSet::new());
        assert_eq!(got, [at("a", 3), at("b", 2)]);
    }

    #[test]
    fn within_compares_whole_names() {
        assert!(within("/w/repo", "/w/repo"));
        assert!(within("/w/repo/", "/w/repo"));
        assert!(within("/w/repo/src", "/w/repo/"));
        assert!(!within("/w/repo-old", "/w/repo"));
        assert!(!within("/w/repo_old/x", "/w/repo"));
        assert!(!within("/w", "/w/repo"));
    }

    #[test]
    fn belongs_takes_the_repo_and_its_worktrees() {
        let worktrees = ["/w/repo".to_owned(), "/w/repo-feat".to_owned()];
        assert!(belongs(
            "/w/repo/.claude/worktrees/gone",
            "/w/repo",
            &worktrees
        ));
        assert!(belongs("/w/repo-feat/src", "/w/repo", &worktrees));
        assert!(!belongs("/w/repo-old", "/w/repo", &worktrees));
        assert!(!belongs("/w", "/w/repo", &worktrees));
    }

    #[test]
    fn candidates_are_the_exact_folders_and_the_ones_that_start_alike() {
        let names: Vec<String> = [
            "-w-repo",
            "-w-repo-old",
            "-w-repo--claude-worktrees-gone",
            "-w-repo-feat",
            "-w-other-wt",
            "-w-other",
            "-w-rep",
            "-w",
        ]
        .map(String::from)
        .into();
        let worktrees = ["/w/repo".to_owned(), "/w/other-wt".to_owned()];
        assert_eq!(
            candidates("/w/repo", &worktrees, &names),
            [
                "-w-other-wt",
                "-w-repo",
                "-w-repo--claude-worktrees-gone",
                "-w-repo-feat",
                "-w-repo-old",
            ]
        );
    }

    #[test]
    fn a_folder_outside_git_takes_only_its_exact_folder() {
        let names: Vec<String> = ["-home-me", "-home-me-Work", "-home-me-Work-repo"]
            .map(String::from)
            .into();
        assert_eq!(candidates("/home/me", &[], &names), ["-home-me"]);
    }

    #[test]
    fn without_inner_repos_leaves_out_a_repo_inside_the_repo() {
        let c = |id: &str, cwd: &str| {
            let mut c = at(id, 1);
            c.cwd = cwd.into();
            c
        };
        let list = vec![
            c("main", "/w/repo"),
            c("src", "/w/repo/src"),
            c("vendored", "/w/repo/vendor/lib"),
            c("vendored-gone", "/w/repo/vendor/lib/.claude/worktrees/x"),
            c("gone", "/w/repo/.claude/worktrees/old"),
            c("side", "/w/repo-feat/src"),
            c("unknown", "/w/repo/odd"),
        ];
        let worktrees = ["/w/repo".to_owned(), "/w/repo-feat".to_owned()];
        let mut asked = Vec::new();
        let got = without_inner_repos(list, "/w/repo/", &worktrees, |cwd| {
            asked.push(cwd.to_owned());
            match cwd {
                "/w/repo/odd" => None,
                c if c.starts_with("/w/repo/vendor/lib") => Some("/w/repo/vendor/lib".into()),
                _ => Some("/w/repo".into()),
            }
        });
        let ids: Vec<&str> = got.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["main", "src", "gone", "side", "unknown"]);
        // The repo folder and a worktree other than the main one need no git.
        assert!(
            !asked
                .iter()
                .any(|a| a == "/w/repo" || a.starts_with("/w/repo-feat"))
        );
    }

    #[test]
    fn candidates_find_long_names_by_their_cut_start() {
        let repo = format!("/w/{}", "x".repeat(250));
        let start = &project_folder(&repo)[..FOLDER_CHARS];
        let own = format!("{start}-h1");
        let worktree = format!("{start}-h2");
        let names = vec![own.clone(), worktree.clone(), "-w-x".to_owned()];
        assert_eq!(
            candidates(&repo, std::slice::from_ref(&repo), &names),
            [own, worktree]
        );
    }

    #[test]
    fn place_is_short_and_says_where() {
        let worktrees = [
            "/w/repo".to_owned(),
            "/w/repo/.claude/worktrees/theme".to_owned(),
            "/w/repo-feat".to_owned(),
        ];
        let place = |cwd: &str| place(cwd, "/w/repo", &worktrees);
        assert_eq!(place("/w/repo"), None);
        assert_eq!(place("/w/repo/"), None);
        assert_eq!(
            place("/w/repo/.claude/worktrees/theme"),
            Some("theme".into())
        );
        assert_eq!(place("/w/repo/.claude/worktrees/gone"), Some("gone".into()));
        assert_eq!(place("/w/repo-feat"), Some("repo-feat".into()));
        assert_eq!(place("/w/repo-feat/src"), Some("repo-feat/src".into()));
        assert_eq!(place("/w/repo/src/ui"), Some("src/ui".into()));
        let long = place(&format!("/w/repo/{}", "a".repeat(40))).unwrap();
        assert_eq!(long.chars().count(), PLACE_CHARS);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn worktree_paths_reads_the_porcelain_list() {
        let out = "worktree /w/repo\nHEAD 56c4\nbranch refs/heads/main\n\n\
                   worktree /w/repo/.claude/worktrees/a b\nHEAD 56c4\nbranch refs/heads/x\nlocked\n\n\
                   worktree /w/gone\nHEAD 1234\ndetached\nprunable gitdir file points to non-existent location\n";
        assert_eq!(
            worktree_paths(out),
            ["/w/repo", "/w/repo/.claude/worktrees/a b", "/w/gone"]
        );
    }

    #[test]
    fn started_in_is_the_first_cwd_unless_it_moved() {
        let head = lines(&[
            json!({"type": "file-history-snapshot"}),
            json!({"type": "user", "cwd": "/w/repo", "message": {"content": "hi"}}),
            json!({"type": "user", "cwd": "/w/repo/.claude/worktrees/x"}),
        ]);
        assert_eq!(started_in(&head, ""), Some("/w/repo".into()));
        let tail = lines(&[
            json!({"type": "relocated", "relocatedCwd": "/w/a"}),
            json!({"type": "relocated", "relocatedCwd": "/w/b"}),
            json!({"type": "user", "cwd": "/w/c"}),
        ]);
        assert_eq!(started_in(&head, &tail), Some("/w/b".into()));
        assert_eq!(started_in("", ""), None);
    }

    #[test]
    fn read_finds_the_worktrees_and_leaves_out_other_repos() {
        let root = std::env::temp_dir().join(format!("cockpit-worktrees-{}", std::process::id()));
        let root_s = root.to_str().unwrap().to_owned();
        let repo = format!("{root_s}/w/repo");
        let live = format!("{root_s}/w/repo-feat");
        let gone = format!("{repo}/.claude/worktrees/old");
        std::fs::create_dir_all(format!("{repo}/a-b")).unwrap();
        std::fs::create_dir_all(format!("{repo}/a/b")).unwrap();
        std::fs::create_dir_all(&live).unwrap();
        let projects = root.join("projects");
        let mut ms = 0;
        let mut write = |cwd: &str, folder_of: &str, id: &str, extra: &[Value]| {
            let dir = projects.join(project_folder(folder_of));
            std::fs::create_dir_all(&dir).unwrap();
            let mut records = vec![json!({"type": "user", "cwd": cwd,
                                           "message": {"content": format!("in {id}")}})];
            records.extend_from_slice(extra);
            let file = dir.join(format!("{id}.jsonl"));
            std::fs::write(&file, lines(&records)).unwrap();
            ms += 1_000;
            File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(ms))
                .unwrap();
        };
        // It started in the repo, then went into worktrees: the repo's.
        let moved = json!({"type": "user", "cwd": live});
        write(&repo, &repo, "main", &[moved]);
        write(&live, &live, "feat", &[]);
        write(&gone, &gone, "deleted", &[]);
        write(&format!("{repo}/a-b"), &format!("{repo}/a-b"), "dash", &[]);
        write(&format!("{repo}/a/b"), &format!("{repo}/a-b"), "slash", &[]);
        // Another repo whose folder starts alike.
        let old = format!("{root_s}/w/repo-old");
        write(&old, &old, "other", &[]);
        // Another folder with the very same name.
        let twin = format!("{root_s}/w/repo_old");
        write(&twin, &old, "twin", &[]);
        // Started above the repo, then went into it: not the repo's.
        let into = json!({"type": "user", "cwd": repo});
        let above = format!("{root_s}/w");
        write(&above, &above, "above", &[into]);
        // The same id in two folders: the newest file wins.
        write(&repo, &repo, "twice", &[]);
        write(&live, &live, "twice", &[]);
        // No cwd at all: it started in the folder its file is in, when that
        // is the repo's or a worktree's. The newest file.
        let titled = lines(&[json!({"type": "ai-title", "aiTitle": "No cwd"})]);
        std::fs::write(
            projects.join(project_folder(&live)).join("nocwd.jsonl"),
            &titled,
        )
        .unwrap();
        std::fs::write(
            projects.join(project_folder(&old)).join("nocwd2.jsonl"),
            &titled,
        )
        .unwrap();
        // A subagent's transcript is not a conversation to resume.
        let subagents = projects.join(project_folder(&repo)).join("main/subagents");
        std::fs::create_dir_all(&subagents).unwrap();
        std::fs::write(
            subagents.join("agent-a1.jsonl"),
            lines(&[json!({"type": "user", "cwd": gone, "message": {"content": "sub"}})]),
        )
        .unwrap();
        let worktrees = [repo.clone(), live.clone()];
        let got = read(&projects, &repo, &worktrees, &HashSet::new());
        let _ = std::fs::remove_dir_all(&root);
        let got: Vec<(String, String, Option<String>, bool)> = got
            .unwrap()
            .into_iter()
            .map(|c| (c.id, c.cwd, c.place, c.gone))
            .collect();
        let row = |id: &str, cwd: &str, place: Option<&str>, gone: bool| {
            (id.to_owned(), cwd.to_owned(), place.map(String::from), gone)
        };
        assert_eq!(
            got,
            [
                row("nocwd", &live, Some("repo-feat"), false),
                row("twice", &live, Some("repo-feat"), false),
                row("slash", &format!("{repo}/a/b"), Some("a/b"), false),
                row("dash", &format!("{repo}/a-b"), Some("a-b"), false),
                row("deleted", &gone, Some("old"), true),
                row("feat", &live, Some("repo-feat"), false),
                row("main", &repo, None, false),
            ]
        );
    }

    #[test]
    fn resume_in_uses_the_repo_when_the_folder_is_gone() {
        let mut c = at("a", 1);
        c.cwd = "/w/repo-feat".into();
        assert_eq!(resume_in(&c, "/w/repo"), "/w/repo-feat");
        c.gone = true;
        assert_eq!(resume_in(&c, "/w/repo"), "/w/repo");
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
        let got = read(&projects, "/work/repo", &[], &running);
        let missing = read(&projects, "/work/other", &[], &running);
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
