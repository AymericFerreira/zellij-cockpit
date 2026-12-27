//! PR tags on pane names.
//!
//! When a Claude session opens a pull request, `cockpit-pr opened` renames its
//! pane to `#438 · <title>`. `cockpit-pr refresh` asks `gh` for each tagged PR
//! and gives the pane its old name back once every PR on it is merged or closed.
//!
//! When a badge changes in a way worth knowing about, such as CI failing,
//! `cockpit-pr` runs the user's notify hook, if there is one. See `Event`.
//!
//! This module holds the pure parts (parsing, naming, events) and the state file.
//! The zellij, gh and hook calls live in `src/bin/pr.rs`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
pub struct Pr {
    pub url: String,
    pub number: u64,
    /// State shown after the number, like `CI✓ 💬2`. Empty until the first check.
    #[serde(default)]
    pub badges: String,
    /// True once `gh` answered about this PR. The first answer sends no event,
    /// so a new tag does not fire a burst of notifications.
    #[serde(default)]
    pub checked: bool,
    /// The last known value of each GitHub field that can be UNKNOWN for a while.
    #[serde(default, skip_serializing_if = "Known::is_empty")]
    pub known: Known,
    /// When `gh` was asked for the answer behind `badges`, in Unix milliseconds.
    /// An answer asked for before this one is older, so `apply` drops it.
    #[serde(default)]
    pub asked_at: u64,
}

/// The last known value of the GitHub fields that can be unknown for a while.
///
/// GitHub computes the merge state in the background. While it works, which
/// happens after each push to the PR or to its base branch, `mergeable` and
/// `mergeStateStatus` say `UNKNOWN`. Without these values, `✓ready` or
/// `⚠conflict` would drop for one refresh and come back on the next, and the
/// notify hook would hear `ready` or `conflict` again.
///
/// `summarize` uses the value saved here while GitHub says `UNKNOWN`.
/// It never saves `UNKNOWN` itself.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
pub struct Known {
    /// `mergeable`: `MERGEABLE` or `CONFLICTING`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mergeable: Option<String>,
    /// `mergeStateStatus`, such as `CLEAN` or `BLOCKED`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_state: Option<String>,
    /// The `oid` of the last commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The CI state (`statusCheckRollup.state`) of that commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci: Option<String>,
    /// The last time the PR author answered the comments, as RFC 3339.
    /// See `waiting_comments`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<String>,
}

impl Known {
    pub fn is_empty(&self) -> bool {
        *self == Known::default()
    }
}

/// One tagged pane. Saved as JSON in `tags_dir()`, see `tag_path`.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
pub struct PaneTag {
    pub session: String,
    pub pane: u32,
    /// The pane title before we tagged it.
    pub base: String,
    /// True when `base` was the pane's name, set by hand or by the layout,
    /// and not the title its program set. Once the PRs are done, a name
    /// comes back with `rename-pane`. A program title comes back with
    /// `undo-rename-pane`, which takes our name away, so the program's
    /// title shows again and keeps changing. See `is_pane_name`.
    #[serde(default)]
    pub named: bool,
    pub prs: Vec<Pr>,
    /// The name we gave the pane. If the pane shows something else, someone
    /// renamed it (or the pane id was reused), so we leave it alone.
    pub applied: String,
    /// What the pane showed before cockpit-pr saved a new `applied`, until a
    /// refresh sees the new name on the pane. cockpit-pr saves the tag first
    /// and renames second, so in between the pane still shows this name, and
    /// the tag holds for both. If the rename never happens, the next refresh
    /// does it. None in tag files from before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// Unix seconds of the last `gh` check.
    #[serde(default)]
    pub checked_at: u64,
}

impl Pr {
    pub fn new(url: String, number: u64) -> Pr {
        Pr {
            url,
            number,
            ..Default::default()
        }
    }

    /// `(owner, repo)` for `https://github.com/owner/repo/pull/1`.
    pub fn repo(&self) -> Option<(&str, &str)> {
        let mut parts = self.url.strip_prefix("https://")?.split('/').skip(1);
        Some((parts.next()?, parts.next()?))
    }

    /// True once `gh` answered about this PR. A tag saved before `checked`
    /// existed has badges instead.
    fn seen(&self) -> bool {
        self.checked || !self.badges.is_empty()
    }

    /// `known`, with the gaps filled from the badges. A tag saved before
    /// `known` existed has only its badges: `✓ready` means GitHub last said
    /// `MERGEABLE` and `CLEAN`, and `⚠conflict` means `CONFLICTING`.
    fn known_values(&self) -> Known {
        let mut known = self.known.clone();
        let has = |badge| has_badge(&self.badges, badge);
        if known.mergeable.is_none() {
            if has("⚠conflict") {
                known.mergeable = Some("CONFLICTING".into());
            } else if has("✓ready") {
                known.mergeable = Some("MERGEABLE".into());
            }
        }
        if known.merge_state.is_none() && has("✓ready") {
            known.merge_state = Some("CLEAN".into());
        }
        known
    }

    /// True when the last check said `✓ready`: approved, and nothing blocks
    /// the merge.
    pub fn ready(&self) -> bool {
        has_badge(&self.badges, READY)
    }

    /// `github.com` for `https://github.com/o/r/pull/1`.
    pub fn host(&self) -> &str {
        self.url
            .strip_prefix("https://")
            .and_then(|rest| rest.split('/').next())
            .unwrap_or("")
    }
}

impl PaneTag {
    pub fn name(&self) -> String {
        pane_name(&self.base, &self.prs)
    }

    /// True when a pane that shows `title` still holds this tag: it shows the
    /// name we gave it, or the one it had just before, while we rename it.
    pub fn holds(&self, title: &str) -> bool {
        title == self.applied || self.previous.as_deref() == Some(title)
    }

    /// Add a PR. Returns false if it was already there.
    pub fn add(&mut self, pr: Pr) -> bool {
        if self.prs.iter().any(|p| p.url == pr.url) {
            return false;
        }
        self.prs.push(pr);
        true
    }

    /// Where this pane is, for the notify hook.
    /// `tab` is the name of the pane's tab, when zellij told us.
    pub fn place(&self, tab: Option<&str>) -> Place {
        let title = self.base.trim();
        Place {
            session: self.session.clone(),
            tab: tab.map(str::to_owned),
            pane_id: self.pane,
            pane_title: (!title.is_empty()).then(|| title.to_owned()),
        }
    }
}

/// One `gh` answer about a PR.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// When `gh` was asked, in Unix milliseconds.
    pub asked_at: u64,
    /// The `pullRequest` object of `STATUS_QUERY`.
    pub pr: serde_json::Value,
}

/// Take the `gh` answers, keyed by PR URL, into `tags`.
///
/// Several panes can hold the same PR. Pass every tag that holds a PR in
/// `answers`, not only the ones that are due: they all get the same state, and
/// each PR change comes back once, however many panes hold the PR. So the
/// notify hook hears each event once.
///
/// The state before is the copy with the newest answer. An answer asked for
/// before that one is dropped: two refreshes can ask about the same PR at
/// the same time, and the slow one must not bring the old state back.
///
/// A merged or closed PR leaves every tag. A PR with no answer (`gh` failed)
/// keeps its old badges. Returns what changed, one entry per PR, sorted by
/// URL, for the log and the notify hook.
///
/// When no PR is left on a tag, the pane gets its old name back: see
/// `update_pane` in `src/bin/pr.rs`.
pub fn apply(tags: &mut [PaneTag], answers: &HashMap<String, Answer>) -> Vec<Change> {
    let mut urls: Vec<&String> = answers.keys().collect();
    urls.sort();
    let mut changes = Vec::new();
    for url in urls {
        let answer = &answers[url];
        let Some(before) = tags
            .iter()
            .flat_map(|t| &t.prs)
            .filter(|p| &p.url == url)
            .max_by_key(|p| (p.seen(), p.asked_at))
            .cloned()
        else {
            continue;
        };
        if answer.asked_at <= before.asked_at {
            continue;
        }
        let Some(status) = summarize(&answer.pr, &before.known_values()) else {
            continue;
        };
        let end = match (status.finished, status.merged) {
            (false, _) => None,
            (true, true) => Some(End::Merged),
            (true, false) => Some(End::Closed),
        };
        for tag in tags.iter_mut() {
            if end.is_some() {
                tag.prs.retain(|p| &p.url != url);
                continue;
            }
            for p in tag.prs.iter_mut().filter(|p| &p.url == url) {
                p.badges = status.badges.clone();
                p.checked = true;
                p.known = status.known.clone();
                p.asked_at = answer.asked_at;
            }
        }
        if end.is_some() || status.badges != before.badges {
            changes.push(Change {
                pr: before,
                badges: status.badges,
                end,
            });
        }
    }
    changes
}

/// A pane that holds a PR.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub session: String,
    pub tab: Option<String>,
    pub pane_id: u32,
    /// The pane's own title, without the PR tag.
    pub pane_title: Option<String>,
}

/// How a PR left the tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Merged,
    Closed,
}

/// What one refresh saw change on one PR.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// The PR as it was before. Its badges are the old ones.
    pub pr: Pr,
    /// The badges now. Empty when the PR is merged or closed.
    pub badges: String,
    /// Set when the PR is merged or closed.
    pub end: Option<End>,
}

impl Change {
    /// One line for `pr.log`.
    pub fn log_line(&self) -> String {
        match self.end {
            Some(End::Merged) => format!("{} is merged", self.pr.url),
            Some(End::Closed) => format!("{} is closed", self.pr.url),
            None => format!("{}: {:?} -> {:?}", self.pr.url, self.pr.badges, self.badges),
        }
    }

    /// One `Notice` per event, for the notify hook. `places` are the panes
    /// that hold the PR. The notice names the first one, by session then
    /// pane id, and lists them all. No place, no notice.
    pub fn notices(&self, places: &[Place]) -> Vec<Notice> {
        let mut places = places.to_vec();
        places.sort_by(|a, b| (&a.session, a.pane_id).cmp(&(&b.session, b.pane_id)));
        places.dedup();
        let Some(first) = places.first() else {
            return Vec::new();
        };
        let pr = &self.pr;
        let repo = pr.repo();
        let name = match repo {
            Some((_, name)) => format!("PR #{} in {name}", pr.number),
            None => format!("PR #{}", pr.number),
        };
        self.events()
            .into_iter()
            .map(|event| Notice {
                event: event.name(),
                message: format!("{name}: {}", event.says(&self.badges)),
                number: pr.number,
                url: pr.url.clone(),
                repo: repo.map(|(owner, name)| format!("{owner}/{name}")),
                badges_before: pr.badges.clone(),
                badges_now: self.badges.clone(),
                session: first.session.clone(),
                tab: first.tab.clone(),
                pane_id: first.pane_id,
                pane_title: first.pane_title.clone(),
                panes: places.clone(),
            })
            .collect()
    }

    /// The events worth telling the user about. None on the first answer
    /// from `gh`: the old badges then say nothing about what changed.
    pub fn events(&self) -> Vec<Event> {
        if !self.pr.seen() {
            return Vec::new();
        }
        match self.end {
            Some(End::Merged) => return vec![Event::Merged],
            Some(End::Closed) => return vec![Event::Closed],
            None => {}
        }
        let had = |badge: &str| has_badge(&self.pr.badges, badge);
        let has = |badge: &str| has_badge(&self.badges, badge);
        let mut events = Vec::new();
        if has("CI✗") && !had("CI✗") {
            events.push(Event::CiFailed);
        }
        if has("CI✓") && (had("CI…") || had("CI✗")) {
            events.push(Event::CiPassed);
        }
        if has("✓ready") && !had("✓ready") {
            events.push(Event::Ready);
        }
        if has("✗changes") && !had("✗changes") {
            events.push(Event::ChangesRequested);
        }
        if comment_count(&self.badges) > comment_count(&self.pr.badges) {
            events.push(Event::NewComments);
        }
        if has("⚠conflict") && !had("⚠conflict") {
            events.push(Event::Conflict);
        }
        events
    }
}

/// A change on a PR that the notify hook hears about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// `CI✗` appeared.
    CiFailed,
    /// `CI✓` after `CI…` or `CI✗`.
    CiPassed,
    /// `✓ready` appeared.
    Ready,
    /// `✗changes` appeared.
    ChangesRequested,
    /// The `💬` count went up.
    NewComments,
    /// `⚠conflict` appeared.
    Conflict,
    Merged,
    Closed,
}

impl Event {
    /// The `event` field of the hook JSON. Hooks match on it: never rename
    /// one, add a new one instead.
    pub fn name(self) -> &'static str {
        match self {
            Event::CiFailed => "ci_failed",
            Event::CiPassed => "ci_passed",
            Event::Ready => "ready",
            Event::ChangesRequested => "changes_requested",
            Event::NewComments => "new_comments",
            Event::Conflict => "conflict",
            Event::Merged => "merged",
            Event::Closed => "closed",
        }
    }

    /// The end of the human sentence, after `PR #441 in Zenith: `.
    fn says(self, badges: &str) -> String {
        match self {
            Event::CiFailed => "CI failed".into(),
            Event::CiPassed => "CI passed".into(),
            Event::Ready => "ready to merge".into(),
            Event::ChangesRequested => "changes requested".into(),
            Event::NewComments => match comment_count(badges) {
                1 => "new comment, 1 waiting".into(),
                n => format!("new comments, {n} waiting"),
            },
            Event::Conflict => "merge conflict".into(),
            Event::Merged => "merged".into(),
            Event::Closed => "closed without merge".into(),
        }
    }
}

/// What the notify hook gets on its stdin, as one JSON object.
/// The README lists every field: keep both in step.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Notice {
    /// See `Event::name`.
    pub event: &'static str,
    /// A short sentence for a person: `PR #441 in Zenith: CI failed`.
    pub message: String,
    pub number: u64,
    pub url: String,
    /// `owner/name`.
    pub repo: Option<String>,
    pub badges_before: String,
    pub badges_now: String,
    /// `session`, `tab`, `pane_id` and `pane_title` name the first pane in
    /// `panes`.
    pub session: String,
    pub tab: Option<String>,
    pub pane_id: u32,
    /// The pane's own title, without the PR tag.
    pub pane_title: Option<String>,
    /// Every pane that holds the PR, sorted by session, then pane id.
    pub panes: Vec<Place>,
}

/// The badge of a PR that is ready to merge.
pub const READY: &str = "✓ready";

/// True if `badges` holds `badge` as a whole word.
fn has_badge(badges: &str, badge: &str) -> bool {
    badges.split_whitespace().any(|b| b == badge)
}

/// N in `💬N`, or 0.
fn comment_count(badges: &str) -> usize {
    badges
        .split_whitespace()
        .find_map(|b| b.strip_prefix("💬")?.parse().ok())
        .unwrap_or(0)
}

/// The notify hook: `$XDG_CONFIG_HOME/zellij-cockpit/notify`, else
/// `$HOME/.config/zellij-cockpit/notify`. None when neither is set.
pub fn notify_hook() -> Option<PathBuf> {
    notify_hook_in(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

/// `notify_hook` with the two variables passed in, so tests need not set them.
pub fn notify_hook_in(
    config_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    Some(config_dir_in(config_home, home)?.join("notify"))
}

/// cockpit's own config folder: `$XDG_CONFIG_HOME/zellij-cockpit`, else
/// `$HOME/.config/zellij-cockpit`. None when neither is set. A relative
/// `XDG_CONFIG_HOME` counts as unset, as the XDG spec says.
pub fn config_dir() -> Option<PathBuf> {
    config_dir_in(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

/// `config_dir` with the two variables passed in, so tests need not set them.
pub fn config_dir_in(
    config_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let base = config_home
        .map(PathBuf::from)
        .filter(|v| v.is_absolute())
        .or_else(|| {
            home.filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("zellij-cockpit"))
}

/// A notify hook that runs longer is killed, with all it started.
pub const NOTIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The notify hook to run. None when there is no hook file. An error when
/// the file is there but cannot run, for the log.
pub fn ready_notify_hook() -> Result<Option<PathBuf>, String> {
    let Some(hook) = notify_hook() else {
        return Ok(None);
    };
    let Ok(meta) = fs::metadata(&hook) else {
        return Ok(None);
    };
    if !is_executable(&meta) {
        return Err(format!(
            "{} is not an executable file, not running it",
            hook.display()
        ));
    }
    Ok(Some(hook))
}

/// Run `hook` once, with `json` on its stdin. It runs outside any pane: the
/// zellij variables of the caller would name the wrong pane, so they are
/// removed. After `NOTIFY_TIMEOUT` it is killed, with all it started.
/// `cockpit-pr` and `cockpit-helper` both send their events this way.
pub fn run_notify_hook(hook: &Path, json: String) -> Result<(), String> {
    let mut command = std::process::Command::new(hook);
    for var in ["ZELLIJ", "ZELLIJ_SESSION_NAME", "ZELLIJ_PANE_ID"] {
        command.env_remove(var);
    }
    crate::process::run_command(command, Some(json.into_bytes()), NOTIFY_TIMEOUT).map(|_| ())
}

fn is_executable(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

/// True if a shell command runs `gh pr create`.
///
/// The words must be at a command position: at the start of the command, or
/// after `;`, `&&`, `|`, `(`, `$(`, `{` or a new line. Leading `VAR=value`
/// assignments and wrappers such as `env` or `timeout 60` are skipped.
/// So `echo "gh pr create"`, `grep 'gh pr create'` or a sentence in a commit
/// message do not count.
pub fn is_pr_create(command: &str) -> bool {
    command_segments(command).iter().any(|words| {
        words
            .iter()
            .map(String::as_str)
            .take(3)
            .eq(["gh", "pr", "create"])
    })
}

/// The words of each simple command in `command`, from its command word on.
/// Splits at `;`, `&`, `|`, `(`, `)`, `{`, `}` and new lines, and skips
/// leading `VAR=value` assignments and wrappers such as `env` or `timeout 60`.
/// Words are split at white space: quotes are not read.
fn command_segments(command: &str) -> Vec<Vec<String>> {
    // A backslash before a new line continues the same command.
    let joined = command.replace("\\\n", " ");
    let split = joined.replace([';', '&', '|', '(', ')', '{', '}'], "\n");
    split
        .lines()
        .map(|segment| from_command_word(segment.split_whitespace().map(str::to_owned)))
        .collect()
}

/// A simple command of `quoted_segments`: its words, and how many `(` it
/// sits in. Words in `( )` or `$( )` run in a subshell.
struct Segment {
    words: Vec<String>,
    depth: usize,
}

/// Like `command_segments`, but a quote holds its text together: white
/// space, `;`, `(` and the other splitters inside quotes do not split.
/// Words keep their quotes and backslashes. `>&` and `&>` stay in their
/// redirect word, as in `2>&1`. A heredoc body, the lines after `<<WORD`
/// up to the line `WORD`, is text, not commands: it is left out. A `#` that
/// starts a word starts a comment, up to the end of the line.
///
/// A `$( )` inside double quotes stays in its word, read with the shell's
/// rules: its own quotes, heredocs and comments. Claude Code writes
/// `--body "$(cat <<'EOF' ... EOF\n)"`, and the body may hold quotes.
/// None when a quote or a `$(` is not closed.
fn quoted_segments(command: &str) -> Option<Vec<Segment>> {
    /// What the text inside a word is: in single quotes, in double quotes,
    /// or in a `$( )` (or a `( )` within it) inside double quotes.
    #[derive(Clone, Copy, PartialEq)]
    enum In {
        Single,
        Double,
        Command,
    }
    let chars: Vec<char> = command.chars().collect();
    let mut segments = Vec::new();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut nest: Vec<In> = Vec::new();
    let mut depth = 0usize;
    // Heredocs opened on this line: (end word, `<<-` allows leading tabs).
    let mut heredocs: Vec<(String, bool)> = Vec::new();
    let end_word = |word: &mut String, words: &mut Vec<String>| {
        if !word.is_empty() {
            words.push(std::mem::take(word));
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        let at = nest.last().copied();
        if c == '\\' && at != Some(In::Single) {
            match chars.get(i) {
                // A backslash before a new line continues the same command.
                Some('\n') => {}
                Some(&next) => {
                    word.push(c);
                    word.push(next);
                }
                None => word.push(c),
            }
            i += 1;
            continue;
        }
        match at {
            Some(In::Single) => {
                word.push(c);
                if c == '\'' {
                    nest.pop();
                }
                continue;
            }
            Some(In::Double) => {
                word.push(c);
                if c == '"' {
                    nest.pop();
                } else if c == '$' && chars.get(i) == Some(&'(') {
                    word.push('(');
                    i += 1;
                    nest.push(In::Command);
                }
                continue;
            }
            Some(In::Command) => {
                match c {
                    '\'' => nest.push(In::Single),
                    '"' => nest.push(In::Double),
                    '(' => nest.push(In::Command),
                    ')' => {
                        nest.pop();
                    }
                    '#' if word.ends_with(|w: char| w.is_whitespace() || w == '(') => {
                        skip_line(&chars, &mut i);
                        continue;
                    }
                    '<' if chars.get(i) == Some(&'<') && chars.get(i + 1) == Some(&'<') => {
                        word.push_str("<<");
                        i += 2;
                    }
                    '<' if chars.get(i) == Some(&'<') => {
                        i += 1;
                        heredocs.push(heredoc_end(&chars, &mut i));
                        continue;
                    }
                    '\n' => skip_heredocs(&chars, &mut i, &mut heredocs),
                    _ => {}
                }
                word.push(c);
                continue;
            }
            None => {}
        }
        match c {
            '\'' => {
                nest.push(In::Single);
                word.push(c);
            }
            '"' => {
                nest.push(In::Double);
                word.push(c);
            }
            '#' if word.is_empty() => skip_line(&chars, &mut i),
            // `<<<` is a here-string, not a heredoc.
            '<' if chars.get(i) == Some(&'<') && chars.get(i + 1) == Some(&'<') => {
                word.push_str("<<<");
                i += 2;
            }
            '<' if chars.get(i) == Some(&'<') => {
                end_word(&mut word, &mut words);
                i += 1;
                heredocs.push(heredoc_end(&chars, &mut i));
            }
            '&' if word.ends_with(['>', '<']) || chars.get(i) == Some(&'>') => word.push(c),
            '\n' | ';' | '&' | '|' | '(' | ')' | '{' | '}' => {
                end_word(&mut word, &mut words);
                segments.push(Segment {
                    words: from_command_word(std::mem::take(&mut words)),
                    depth,
                });
                match c {
                    '(' => depth += 1,
                    ')' => depth = depth.saturating_sub(1),
                    '\n' => skip_heredocs(&chars, &mut i, &mut heredocs),
                    _ => {}
                }
            }
            c if c.is_whitespace() => end_word(&mut word, &mut words),
            c => word.push(c),
        }
    }
    if !nest.is_empty() {
        return None;
    }
    end_word(&mut word, &mut words);
    segments.push(Segment {
        words: from_command_word(words),
        depth,
    });
    Some(segments)
}

/// Move `i` to the end of its line, before the new line.
fn skip_line(chars: &[char], i: &mut usize) {
    while *i < chars.len() && chars[*i] != '\n' {
        *i += 1;
    }
}

/// Read the end word of a heredoc, with `i` just after `<<`. Returns the
/// word without its quotes, and true for `<<-`, which allows leading tabs.
fn heredoc_end(chars: &[char], i: &mut usize) -> (String, bool) {
    let tabs = chars.get(*i) == Some(&'-');
    if tabs {
        *i += 1;
    }
    while matches!(chars.get(*i), Some(' ' | '\t')) {
        *i += 1;
    }
    let mut end = String::new();
    while let Some(&d) = chars.get(*i) {
        if d.is_whitespace() || ";&|()<>".contains(d) {
            break;
        }
        if !matches!(d, '\'' | '"' | '\\') {
            end.push(d);
        }
        *i += 1;
    }
    (end, tabs)
}

/// With `i` just after a new line, skip the body of each heredoc opened on
/// the line before, up to its end line.
fn skip_heredocs(chars: &[char], i: &mut usize, heredocs: &mut Vec<(String, bool)>) {
    for (end, tabs) in std::mem::take(heredocs) {
        while *i < chars.len() {
            let start = *i;
            skip_line(chars, i);
            let line: String = chars[start..*i].iter().collect();
            *i = (*i + 1).min(chars.len());
            let line = if tabs {
                line.trim_start_matches('\t')
            } else {
                &line
            };
            if line == end {
                break;
            }
        }
    }
}

/// A redirect word such as `2>/dev/null`, `>/dev/null`, `2>&1` or
/// `&>/dev/null`. Returns Some(true) when the target is the next word, as in
/// `2> /dev/null`.
fn redirect(word: &str) -> Option<bool> {
    let rest = word.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = rest.strip_prefix('&').unwrap_or(rest);
    if !rest.starts_with(['>', '<']) {
        return None;
    }
    Some(rest.chars().all(|c| matches!(c, '>' | '<' | '&')))
}

/// The words from the command word on: skips leading `VAR=value`
/// assignments and wrappers such as `env` or `timeout 60`.
fn from_command_word(words: impl IntoIterator<Item = String>) -> Vec<String> {
    const WRAPPERS: &[&str] = &[
        "env", "command", "exec", "nohup", "time", "timeout", "sudo", "if", "elif", "while",
        "until", "then", "do", "else", "!",
    ];
    words
        .into_iter()
        .skip_while(|w| {
            WRAPPERS.contains(&w.as_str())
                || w.starts_with(|c: char| c.is_ascii_digit())
                || is_assignment(w)
        })
        .collect()
}

/// `NAME=value`, where NAME is a shell variable name.
fn is_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit())
        }
        None => false,
    }
}

/// Where a `gh pr create` ran, and the head and repo it was given.
/// Read from the command by `pr_create_args`.
#[derive(Debug, PartialEq, Eq)]
pub struct PrCreateArgs {
    /// The folder `gh pr create` ran in.
    pub dir: PathBuf,
    /// The value of `--head`, without an `owner:` part. None: gh took the
    /// folder's current branch.
    pub head: Option<String>,
    /// The value of `--repo`: `owner/name` or `host/owner/name`. None: gh
    /// took the repo of the folder's git remote.
    pub repo: Option<String>,
}

/// Read where a shell command ran `gh pr create`, and with which head and
/// repo. `cwd` is the folder of the hook. `home` expands `~`.
///
/// The `gh pr create` segment follows the rules of `is_pr_create`, but a
/// quote holds its text together, so a title such as `"feat(pr): x"` does
/// not cut the flags after it. The folder
/// is the target of the last `cd` before it, each `cd` taken from the folder
/// before it. None, so the caller gives up, when there is no such segment or
/// more than one, when a quote is not closed, when the command uses `pushd`,
/// `popd` or `git -C`, when a `cd` before it runs in a subshell, or when the
/// folder, head or repo holds `$`, a backtick or a quote it cannot read.
/// A heredoc body is left out, so its lines count as text.
/// `URL="$(gh pr create --fill | tail -1)"` gives None too: the command
/// sits in a quoted `$( )`, which this does not read.
pub fn pr_create_args(command: &str, cwd: &Path, home: Option<&Path>) -> Option<PrCreateArgs> {
    let mut dir = cwd.to_path_buf();
    let mut found: Option<(Option<String>, Option<String>)> = None;
    for segment in quoted_segments(command)? {
        let words: Vec<&str> = segment.words.iter().map(String::as_str).collect();
        // A `cd` in a subshell, as in `(cd other && make)`, does not move
        // the shell that runs `gh pr create`. Give up rather than guess.
        if found.is_none() && segment.depth > 0 && words.first() == Some(&"cd") {
            return None;
        }
        match words.as_slice() {
            ["pushd" | "popd", ..] => return None,
            ["git", rest @ ..] if rest.contains(&"-C") => return None,
            ["gh", "pr", "create", flags @ ..] => {
                if found.is_some() {
                    return None;
                }
                found = Some(create_flags(flags)?);
            }
            ["cd", rest @ ..] if found.is_none() => {
                // Leave out redirects such as `2>/dev/null`, and their target.
                let mut kept = Vec::new();
                let mut rest = rest.iter();
                while let Some(word) = rest.next() {
                    match redirect(word) {
                        Some(true) => {
                            rest.next();
                        }
                        Some(false) => {}
                        None => kept.push(*word),
                    }
                }
                let [target] = kept.as_slice() else {
                    return None;
                };
                let target = plain_word(target)?;
                dir = if target == "~" {
                    home?.to_path_buf()
                } else if let Some(rest) = target.strip_prefix("~/") {
                    home?.join(rest)
                } else if target.starts_with(['-', '~']) {
                    return None;
                } else {
                    dir.join(target)
                };
            }
            _ => {}
        }
    }
    let (head, repo) = found?;
    Some(PrCreateArgs { dir, head, repo })
}

/// The `--head` and `--repo` values of `gh pr create`'s flags.
fn create_flags(words: &[&str]) -> Option<(Option<String>, Option<String>)> {
    let mut head = None;
    let mut repo = None;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let (key, inline) = match word.split_once('=') {
            Some((key, value)) if key.starts_with("--") => (key, Some(value)),
            // A value joined to a short flag: `-Hbranch`, `-Rowner/repo`.
            _ if (word.starts_with("-H") || word.starts_with("-R")) && word.len() > 2 => {
                let (key, value) = word.split_at(2);
                (key, Some(value))
            }
            _ => (*word, None),
        };
        let slot = match key {
            "--head" | "-H" => &mut head,
            "--repo" | "-R" => &mut repo,
            _ => continue,
        };
        let value = match inline {
            Some(value) => value,
            None => words.next()?,
        };
        *slot = Some(plain_word(value)?);
    }
    // `owner:branch` names a branch of a fork. The query wants the branch.
    let head = head.map(|h| match h.rsplit_once(':') {
        Some((_, branch)) => branch.to_owned(),
        None => h,
    });
    if head.as_deref() == Some("") {
        return None;
    }
    if let Some(repo) = &repo {
        let parts: Vec<&str> = repo.split('/').collect();
        if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.is_empty()) {
            return None;
        }
    }
    Some((head, repo))
}

/// A shell word without its quotes. None when it holds `$`, a backtick, a
/// backslash or a quote inside: what the shell does with it is not plain.
fn plain_word(word: &str) -> Option<String> {
    let inner = ["'", "\""]
        .iter()
        .find_map(|q| word.strip_prefix(q)?.strip_suffix(q))
        .unwrap_or(word);
    let plain = !inner.is_empty() && !inner.contains(['$', '`', '\\', '"', '\'']);
    plain.then(|| inner.to_owned())
}

/// How long before the hook a PR may have been made to count as the new one.
pub const NEW_PR_WINDOW_SECS: i64 = 120;
/// How far in the future a PR's `createdAt` may be, for clock skew.
pub const NEW_PR_SKEW_SECS: i64 = 10;

/// GraphQL query for the open PRs of one branch. Variables: `owner`, `name`,
/// `head`. `--jq .data.repository.pullRequests.nodes` gives what
/// `pick_new_pr` reads. It reads the repo directly: GitHub search, which
/// `gh pr list --author` uses, can lag behind a PR made a second ago.
pub const HEAD_PRS_QUERY: &str = "query($owner: String!, $name: String!, $head: String!) {
  repository(owner: $owner, name: $name) {
    pullRequests(headRefName: $head, states: OPEN, last: 5) {
      nodes { number url createdAt headRefName viewerDidAuthor }
    }
  }
}";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeadPr {
    number: u64,
    url: String,
    created_at: String,
    head_ref_name: String,
    viewer_did_author: bool,
}

/// The PR a `gh pr create` made, when its output had no URL. `answer` is
/// the `HEAD_PRS_QUERY` answer, `head` the `--head` value if there was one,
/// `now` Unix seconds. It keeps the open PRs you wrote on that head, made in
/// the last `NEW_PR_WINDOW_SECS`, and returns the PR only when exactly one is
/// left. Otherwise it says why.
pub fn pick_new_pr(answer: &str, head: Option<&str>, now: i64) -> Result<Pr, String> {
    let prs: Vec<HeadPr> = serde_json::from_str(answer)
        .map_err(|_| format!("cannot read gh's answer: {}", answer.trim()))?;
    let mine: Vec<&HeadPr> = prs
        .iter()
        .filter(|p| p.viewer_did_author && head.is_none_or(|h| p.head_ref_name == h))
        .collect();
    if mine.is_empty() {
        return Err("no open PR of yours on this branch".into());
    }
    let new: Vec<&HeadPr> = mine
        .iter()
        .copied()
        .filter(|p| {
            chrono::DateTime::parse_from_rfc3339(&p.created_at).is_ok_and(|t| {
                let age = now - t.timestamp();
                (-NEW_PR_SKEW_SECS..=NEW_PR_WINDOW_SECS).contains(&age)
            })
        })
        .collect();
    let numbers = |prs: &[&HeadPr]| {
        prs.iter()
            .map(|p| format!("#{} ({})", p.number, p.created_at))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match new.as_slice() {
        [] => Err(format!(
            "too old, not made in the last {NEW_PR_WINDOW_SECS}s: {}",
            numbers(&mine)
        )),
        [one] => parse_pr_url(&one.url)
            .filter(|p| p.number == one.number)
            .ok_or_else(|| format!("cannot read the URL {}", one.url)),
        several => Err(format!("several new PRs: {}", numbers(several))),
    }
}

/// The last pull request URL in `text`, if any.
/// `gh pr create` prints the new PR URL as its last line, so the last match is the one.
pub fn last_pr_url(text: &str) -> Option<Pr> {
    let mut found = None;
    let mut from = 0;
    while let Some(i) = text[from..].find("https://") {
        let start = from + i;
        let rest = &text[start..];
        let end = rest
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | ')' | ']' | '>' | ',' | '`')
            })
            .unwrap_or(rest.len());
        if let Some(pr) = parse_pr_url(&rest[..end]) {
            found = Some(pr);
        }
        from = start + "https://".len();
    }
    found
}

/// Parse `https://<host>/<owner>/<repo>/pull/<number>`, with an optional tail
/// such as `/files` or `#discussion`. Returns the clean URL.
pub fn parse_pr_url(url: &str) -> Option<Pr> {
    let path = url.strip_prefix("https://")?;
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 5 || parts[3] != "pull" || parts[..3].iter().any(|p| p.is_empty()) {
        return None;
    }
    let digits: String = parts[4]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let number: u64 = digits.parse().ok()?;
    Some(Pr::new(
        format!(
            "https://{}/{}/{}/pull/{}",
            parts[0], parts[1], parts[2], number
        ),
        number,
    ))
}

/// Whether `title`, what zellij shows for a pane of the tab `tab`, is the
/// pane's name: set by hand (`rename-pane`, or Ctrl+p then c) or by the
/// layout. Else it is the title the pane's program set, as Claude Code does.
/// `layout` is the output of `zellij action dump-layout`. None when it
/// cannot be read.
///
/// zellij 0.46 shows a pane's name when it has one, and the program's title
/// otherwise. `list-panes --json` does not say which. `dump-layout` writes
/// `name=` on a pane only when it has a name, but gives no pane ids. So this
/// looks for a pane with that name in a tab with that name. A program title
/// equal to a name another pane of such a tab has would count as a name.
pub fn is_pane_name(layout: &str, tab: &str, title: &str) -> Option<bool> {
    let doc: kdl::KdlDocument = layout.parse().ok()?;
    let text = |node: &kdl::KdlNode, key: &str| {
        node.get(key)
            .and_then(|e| e.value().as_string())
            .map(str::to_owned)
    };
    fn has_pane(doc: &kdl::KdlDocument, found: &dyn Fn(&kdl::KdlNode) -> bool) -> bool {
        doc.nodes().iter().any(|n| {
            (n.name().value() == "pane" && found(n))
                || n.children().is_some_and(|c| has_pane(c, found))
        })
    }
    let layout = doc
        .nodes()
        .iter()
        .find(|n| n.name().value() == "layout")?
        .children()?;
    let named = |n: &kdl::KdlNode| text(n, "name").as_deref() == Some(title);
    Some(
        layout
            .nodes()
            .iter()
            .filter(|n| n.name().value() == "tab" && text(n, "name").as_deref() == Some(tab))
            .filter_map(|t| t.children())
            .any(|panes| has_pane(panes, &named)),
    )
}

/// The pane's own text is cut to this many characters. The PR part matters
/// more, and zellij cuts long names in the middle, which could eat into it.
pub const BASE_MAX_CHARS: usize = 40;

/// `#438 CI✓ 💬2 · Fix camera timeout`. Several PRs: `#438 CI✓ | #441 CI… · ...`.
pub fn pane_name(base: &str, prs: &[Pr]) -> String {
    let tags = prs
        .iter()
        .map(|p| {
            if p.badges.is_empty() {
                format!("#{}", p.number)
            } else {
                format!("#{} {}", p.number, p.badges)
            }
        })
        .collect::<Vec<_>>()
        .join(" | ");
    let base = base.trim();
    if base.is_empty() {
        return tags;
    }
    let base: String = if base.chars().count() > BASE_MAX_CHARS {
        let cut: String = base.chars().take(BASE_MAX_CHARS - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        base.to_owned()
    };
    format!("{tags} · {base}")
}

/// The fields `summarize` reads, shared by `STATUS_QUERY` and `OPEN_PRS_QUERY`.
macro_rules! badge_fields {
    () => {
        "state isDraft mergeable mergeStateStatus reviewDecision
      author { login }
      commits(last: 1) { nodes { commit {
        oid committedDate author { user { login } } committer { user { login } }
        statusCheckRollup { state }
      } } }
      latestReviews(last: 20) { nodes { state } }
      reviews(last: 100) { nodes { submittedAt author { login } } }
      reviewThreads(first: 100) { nodes { isResolved } }
      comments(last: 100) { nodes { createdAt author { login __typename } } }
"
    };
}

/// GraphQL query for one PR. Variables: `owner`, `name`, `number`.
pub const STATUS_QUERY: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      ",
    badge_fields!(),
    "    }
  }
}"
);

/// How many open PRs `OPEN_PRS_QUERY` asks for: the ones that changed last.
pub const OPEN_PRS_MAX: usize = 50;

/// GraphQL query for every open PR you wrote, in every repo, the last
/// changed first. `--jq .data.viewer.pullRequests` gives what `open_prs`
/// reads. It costs 3 of the 5000 points GitHub gives per hour.
pub const OPEN_PRS_QUERY: &str = concat!(
    "query {
  viewer {
    pullRequests(first: 50, states: OPEN, orderBy: {field: UPDATED_AT, direction: DESC}) {
      totalCount
      nodes {
      url number title updatedAt repository { nameWithOwner }
      ",
    badge_fields!(),
    "      }
    }
  }
}"
);

/// Your open PRs on GitHub, as `cockpit-pr refresh` saves them in
/// `open_prs_path()`. The tree shows the ones no pane holds.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
pub struct OpenPrs {
    /// When `gh` was asked for this list, in Unix milliseconds. 0: never
    /// answered. An answer asked for before this one is older: it is dropped.
    #[serde(default)]
    pub checked_ms: u64,
    /// When a refresh last asked `gh`, answered or not, in Unix
    /// milliseconds. A refresh asks at most once a minute.
    #[serde(default)]
    pub asked_ms: u64,
    /// How many open PRs you have. More than `prs` holds when you have more
    /// than `OPEN_PRS_MAX`.
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub prs: Vec<OpenPr>,
    /// The PRs a tag refresh saw merged or closed since this list was
    /// asked for. Each lowers `total` once. See `drop_finished`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
    /// When the last of them was dropped, in Unix milliseconds. An answer
    /// asked for before it may still hold it as open.
    #[serde(default)]
    pub dropped_ms: u64,
}

impl OpenPrs {
    /// True when an answer asked for at `asked_ms` is newer than all this
    /// list knows: newer than its own answer, and than the last drop. An
    /// older answer could bring back a PR that was merged meanwhile.
    pub fn takes(&self, asked_ms: u64) -> bool {
        asked_ms >= self.checked_ms && asked_ms > self.dropped_ms
    }

    /// A tag refresh saw the PRs at `urls` merged or closed at `now_ms`:
    /// take them out, so they do not show as open until the next answer.
    /// A PR that is not in the list was likely among the ones the list
    /// could not hold, so it lowers `total` while some are left out. Each
    /// PR counts once. Returns true when the list changed.
    pub fn drop_finished(&mut self, urls: &[&str], now_ms: u64) -> bool {
        let mut changed = false;
        for url in urls {
            if self.dropped.iter().any(|d| d.eq_ignore_ascii_case(url)) {
                continue;
            }
            let before = self.prs.len();
            self.prs.retain(|p| !p.pr.url.eq_ignore_ascii_case(url));
            if self.prs.len() < before || self.total > self.prs.len() as u64 {
                self.total = self.total.saturating_sub(1);
            }
            self.total = self.total.max(self.prs.len() as u64);
            self.dropped.push((*url).to_owned());
            self.dropped_ms = self.dropped_ms.max(now_ms);
            changed = true;
        }
        changed
    }
}

/// One open PR of the list.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
pub struct OpenPr {
    /// The URL, number, badges and last known values, as a tag keeps them.
    pub pr: Pr,
    /// `owner/name`.
    pub repo: String,
    pub title: String,
    /// GitHub's "last updated" time, in Unix milliseconds. A new comment or
    /// commit moves it.
    pub updated_ms: u64,
}

/// Turn the answer to `OPEN_PRS_QUERY` (`{totalCount, nodes}`) into the
/// list, with the badges of `summarize`. `before` is the list saved so far:
/// each PR keeps its last known values from it, as a tag does. `asked_ms`
/// is when `gh` was asked. None when the answer has no list at all.
/// A node that is not an open PR with a plain GitHub URL is left out.
pub fn open_prs(answer: &serde_json::Value, before: &OpenPrs, asked_ms: u64) -> Option<OpenPrs> {
    let nodes = answer["nodes"].as_array()?;
    let prs = nodes
        .iter()
        .filter_map(|node| {
            let url = node["url"].as_str()?;
            let number = node["number"].as_u64()?;
            let parsed = parse_pr_url(url)?;
            if parsed.number != number {
                return None;
            }
            let known = before
                .prs
                .iter()
                .find(|p| p.pr.url.eq_ignore_ascii_case(url))
                .map(|p| p.pr.known_values())
                .unwrap_or_default();
            let status = summarize(node, &known)?;
            if status.finished {
                return None;
            }
            let updated_ms = time(&node["updatedAt"])
                .and_then(|t| u64::try_from(t.timestamp_millis()).ok())
                .unwrap_or(0);
            Some(OpenPr {
                pr: Pr {
                    url: parsed.url,
                    number,
                    badges: status.badges,
                    checked: true,
                    known: status.known,
                    asked_at: asked_ms,
                },
                repo: node["repository"]["nameWithOwner"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned(),
                title: node["title"].as_str().unwrap_or("").to_owned(),
                updated_ms,
            })
        })
        .collect::<Vec<_>>();
    Some(OpenPrs {
        checked_ms: asked_ms,
        asked_ms: before.asked_ms,
        total: answer["totalCount"]
            .as_u64()
            .unwrap_or(prs.len() as u64)
            .max(prs.len() as u64),
        prs,
        dropped: Vec::new(),
        dropped_ms: before.dropped_ms,
    })
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PrStatus {
    /// Merged or closed: the PR no longer waits for anything.
    pub finished: bool,
    /// Merged, not just closed. Only set when `finished` is.
    pub merged: bool,
    pub badges: String,
    /// What the badges were built from, to save for the next answer.
    pub known: Known,
}

/// Turn the `pullRequest` object of `STATUS_QUERY` into badges, with `before`
/// as the last known values (see `Known`):
///
/// - CI: `CI…` running, `CI✓` passed, `CI✗` failed.
/// - Review: `✓ready` approved and nothing blocks the merge, `✓approved`
///   approved but something still blocks it, `✗changes` changes requested.
///   See `ready_to_merge`.
/// - `💬N`: unresolved review threads, plus top-level comments still waiting for
///   the author. See `waiting_comments`.
/// - `⚠conflict` and `draft`.
pub fn summarize(pr: &serde_json::Value, before: &Known) -> Option<PrStatus> {
    let state = pr["state"].as_str()?;
    if matches!(state, "MERGED" | "CLOSED") {
        return Some(PrStatus {
            finished: true,
            merged: state == "MERGED",
            ..Default::default()
        });
    }
    let mut known = known_now(pr, before);
    let mut badges: Vec<String> = Vec::new();

    let ci = known.ci.as_deref();
    match ci {
        Some("SUCCESS") => badges.push("CI✓".into()),
        Some("FAILURE" | "ERROR") => badges.push("CI✗".into()),
        Some("PENDING" | "EXPECTED") => badges.push("CI…".into()),
        _ => {}
    }

    match review(pr) {
        Some(Review::ChangesRequested) => badges.push("✗changes".into()),
        Some(Review::Approved) if ready_to_merge(pr, &known) => badges.push("✓ready".into()),
        Some(Review::Approved) => badges.push("✓approved".into()),
        None => {}
    }

    let open_threads = nodes(&pr["reviewThreads"])
        .filter(|t| t["isResolved"].as_bool() == Some(false))
        .count();
    let (comments, answered) = waiting_comments(pr, known.answered.as_deref());
    known.answered = answered.map(|t| t.to_rfc3339());
    if open_threads + comments > 0 {
        badges.push(format!("💬{}", open_threads + comments));
    }

    if known.mergeable.as_deref() == Some("CONFLICTING") {
        badges.push("⚠conflict".into());
    }
    if pr["isDraft"].as_bool() == Some(true) {
        badges.push("draft".into());
    }
    Some(PrStatus {
        badges: badges.join(" "),
        known,
        ..Default::default()
    })
}

/// The values of `Known` in this answer. Where GitHub does not know yet,
/// the value from `before` stays.
///
/// - `mergeable` and `mergeStateStatus` say `UNKNOWN` while GitHub computes
///   them. A missing field counts as unknown too.
/// - `statusCheckRollup` is null when the commit has no check at all. That is
///   normal for a new commit, before its checks start. GitHub does not say
///   that a commit can lose its CI state for a moment. But if it ever does,
///   `CI✗` must not come back as a new failure, so for the same commit, a
///   null keeps the old state.
///
/// The other fields we read (`state`, `isDraft`, `reviewDecision`, reviews,
/// threads and comments) have no unknown value.
fn known_now(pr: &serde_json::Value, before: &Known) -> Known {
    let fresh = |field: &str, old: &Option<String>| {
        pr[field]
            .as_str()
            .filter(|v| *v != "UNKNOWN")
            .map(str::to_owned)
            .or_else(|| old.clone())
    };
    let commit = &pr["commits"]["nodes"][0]["commit"];
    let oid = commit["oid"].as_str().map(str::to_owned);
    let same_commit = oid.is_some() && oid == before.commit;
    let ci = commit["statusCheckRollup"]["state"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| before.ci.clone().filter(|_| same_commit));
    Known {
        mergeable: fresh("mergeable", &before.mergeable),
        merge_state: fresh("mergeStateStatus", &before.merge_state),
        commit: oid,
        ci,
        answered: before.answered.clone(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Review {
    Approved,
    ChangesRequested,
}

/// What the reviews decided, if anything.
///
/// `reviewDecision` is the answer when the repo requires reviews. It is null
/// when the repo requires none: then the latest reviews decide. When a review
/// is still required (`REVIEW_REQUIRED`), nothing is decided yet, even if one
/// reviewer already approved.
fn review(pr: &serde_json::Value) -> Option<Review> {
    match pr["reviewDecision"].as_str() {
        Some("CHANGES_REQUESTED") => Some(Review::ChangesRequested),
        Some("APPROVED") => Some(Review::Approved),
        Some("REVIEW_REQUIRED") => None,
        // Null, or a value GitHub may add later.
        _ => {
            let latest: Vec<&str> = nodes(&pr["latestReviews"])
                .filter_map(|r| r["state"].as_str())
                .collect();
            if latest.contains(&"CHANGES_REQUESTED") {
                Some(Review::ChangesRequested)
            } else if latest.contains(&"APPROVED") {
                Some(Review::Approved)
            } else {
                None
            }
        }
    }
}

/// True when an approved PR can be merged right now.
///
/// GitHub says so with `mergeStateStatus`: `CLEAN`, or `HAS_HOOKS` when the
/// server runs its own hooks on merge. Every other value blocks: `BLOCKED`
/// (a required review or check is missing), `BEHIND` (the branch must be
/// updated first), `UNSTABLE` (a check failed) and `DIRTY` (conflict).
/// While GitHub says `UNKNOWN`, the last known value decides: see `Known`.
/// With no known value at all, the PR is not ready.
///
/// CI must also be green or absent, so `✓ready` never shows next to `CI✗` or
/// `CI…`. A draft is never ready: GitHub reports drafts as `CLEAN` too.
fn ready_to_merge(pr: &serde_json::Value, known: &Known) -> bool {
    matches!(known.merge_state.as_deref(), Some("CLEAN" | "HAS_HOOKS"))
        && known.mergeable.as_deref() == Some("MERGEABLE")
        && matches!(known.ci.as_deref(), None | Some("SUCCESS"))
        && pr["isDraft"].as_bool() != Some(true)
}

/// Top-level comments still waiting for the PR author.
///
/// GitHub cannot resolve a top-level comment, so counting all of them would
/// only grow. A comment counts until the author answers it, after it: with a
/// commit they wrote or committed, a top-level comment, or a review (a reply in
/// a review thread is a review too). Comments by the author and by bots never
/// count: bots post a summary on every PR.
///
/// The commit time is its committer date: GitHub no longer reports when a
/// commit was pushed. A commit made before a comment but pushed after it does
/// not answer it, so the comment keeps counting. That errs on the safe side.
///
/// An answer stays an answer. `answered_before` is the last answer time we
/// saw, and the answer time never goes back. Without it, the count could go
/// up with no new comment: when someone else pushes on top of the author's
/// commit, or when the author's answer drops out of the last 100 comments.
/// Returns the count and the answer time to keep.
fn waiting_comments(
    pr: &serde_json::Value,
    answered_before: Option<&str>,
) -> (usize, Option<chrono::DateTime<chrono::FixedOffset>>) {
    let author = pr["author"]["login"].as_str().unwrap_or("");
    let is_author = |c: &serde_json::Value| c["author"]["login"].as_str() == Some(author);
    let commit = &pr["commits"]["nodes"][0]["commit"];
    let by_author = ["author", "committer"]
        .iter()
        .any(|who| commit[who]["user"]["login"].as_str() == Some(author));
    let last_commit = time(&commit["committedDate"]).filter(|_| by_author);
    let last_comment = nodes(&pr["comments"])
        .filter(|c| is_author(c))
        .filter_map(|c| time(&c["createdAt"]));
    let last_review = nodes(&pr["reviews"])
        .filter(|r| is_author(r))
        .filter_map(|r| time(&r["submittedAt"]));
    let before = answered_before.and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
    let answered = last_comment
        .chain(last_review)
        .chain(last_commit)
        .chain(before)
        .max();
    let count = nodes(&pr["comments"])
        .filter(|c| c["author"]["__typename"].as_str() != Some("Bot") && !is_author(c))
        // When unsure, the comment counts: better a stale 💬 than a missed one.
        // So does a comment from the same second as the answer.
        .filter(|c| match (time(&c["createdAt"]), answered) {
            (Some(at), Some(answered)) => at >= answered,
            _ => true,
        })
        .count();
    (count, answered)
}

/// A GitHub timestamp. `committedDate` keeps the committer's own offset, so
/// compare parsed times, never the strings.
fn time(v: &serde_json::Value) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok()
}

fn nodes(v: &serde_json::Value) -> impl Iterator<Item = &serde_json::Value> {
    v["nodes"].as_array().into_iter().flatten()
}

/// `$XDG_CACHE_HOME/zellij-cockpit`, else `$HOME/.cache/zellij-cockpit`.
/// None when neither is set: we never fall back to a shared folder like `/tmp`.
pub fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })?;
    Some(base.join("zellij-cockpit"))
}

/// The tag folder, created owner-only (0700): PR links can name private repos.
pub fn tags_dir() -> Option<PathBuf> {
    let dir = cache_dir()?.join("prs");
    create_private_dir(&dir).ok()?;
    Some(dir)
}

/// The list of your open PRs, `open-prs.json` in `cache_dir()`. It is not in
/// `tags_dir()`: `refresh` deletes any file there that is not a tag.
pub fn open_prs_path() -> Option<PathBuf> {
    Some(cache_dir()?.join("open-prs.json"))
}

pub fn load_open_prs(path: &Path) -> Option<OpenPrs> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        // `mode` only applies to new folders. Fix one made by an older version.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    builder.create(dir)
}

/// `<hex of the session name>__<pane>.json`. Hex keeps every session name
/// distinct: `a b` and `a_b` get different files.
pub fn tag_path(dir: &Path, session: &str, pane: u32) -> PathBuf {
    let hex: String = session.bytes().map(|b| format!("{b:02x}")).collect();
    dir.join(format!("{hex}__{pane}.json"))
}

pub fn load(path: &Path) -> Option<PaneTag> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Write through a new temp file, then rename it over `path`, so a reader
/// never sees half a file. The temp file is created owner-only and must not
/// exist yet, so a planted file or symlink makes the save fail instead of
/// writing through it.
pub fn save(path: &Path, tag: &PaneTag) -> std::io::Result<()> {
    save_json(path, tag)
}

/// Save any value as `save` saves a tag.
pub fn save_json(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);

    let tmp = path.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = private_file(fs::OpenOptions::new().write(true).create_new(true)).open(&tmp)?;
    let written = file
        .write_all(serde_json::to_string_pretty(value)?.as_bytes())
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Open options that create the file as 0600 on Unix.
pub fn private_file(options: &mut fs::OpenOptions) -> &mut fs::OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// An exclusive lock over all tag files, held until it is dropped.
/// Every read-modify-write of a tag file runs under it, so two hooks never
/// overwrite each other. The kernel releases it if the process dies.
pub struct Lock {
    _file: fs::File,
}

/// Call `tick` for as long as `has_tags` says a pane is tagged. The lock at
/// `path` makes sure only one watcher runs.
///
/// A hook that tags a pane starts a watcher only when this lock is free. So
/// after the watcher lets go of the lock, it looks for tags one more time.
/// A hook that tagged a pane while the watcher was stopping found the lock
/// held and started nobody. That tag is still this watcher's job.
pub fn watch_while(path: &Path, mut has_tags: impl FnMut() -> bool, mut tick: impl FnMut()) {
    while let Ok(Some(watching)) = Lock::try_acquire(path) {
        while has_tags() {
            tick();
        }
        drop(watching);
        if !has_tags() {
            return;
        }
    }
}

impl Lock {
    /// Wait for the tag lock in `dir`.
    pub fn acquire(dir: &Path) -> std::io::Result<Lock> {
        Self::open(&dir.join(".lock"), true)?.ok_or_else(|| std::io::Error::other("lock busy"))
    }

    /// Take the lock at `path` only if it is free right now.
    pub fn try_acquire(path: &Path) -> std::io::Result<Option<Lock>> {
        Self::open(path, false)
    }

    fn open(path: &Path, wait: bool) -> std::io::Result<Option<Lock>> {
        let file = private_file(
            fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true),
        )
        .open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let op = if wait {
                libc::LOCK_EX
            } else {
                libc::LOCK_EX | libc::LOCK_NB
            };
            // SAFETY: flock only reads the descriptor, which `file` keeps open.
            if unsafe { libc::flock(file.as_raw_fd(), op) } != 0 {
                let err = std::io::Error::last_os_error();
                if !wait && err.kind() == std::io::ErrorKind::WouldBlock {
                    return Ok(None);
                }
                return Err(err);
            }
        }
        #[cfg(not(unix))]
        let _ = wait;
        Ok(Some(Lock { _file: file }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(n: u64) -> Pr {
        Pr::new(format!("https://github.com/o/r/pull/{n}"), n)
    }

    fn open_list_answer() -> serde_json::Value {
        serde_json::from_str(include_str!("testdata/open-prs.json")).unwrap()
    }

    #[test]
    fn the_open_pr_list_reads_the_graphql_answer() {
        let list = open_prs(&open_list_answer(), &OpenPrs::default(), 1_000).unwrap();
        let rows: Vec<(u64, &str, &str, &str)> = list
            .prs
            .iter()
            .map(|p| {
                (
                    p.pr.number,
                    p.repo.as_str(),
                    p.title.as_str(),
                    p.pr.badges.as_str(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    481,
                    "fernlight-labs/copperfox-api",
                    "Change the clock only when idle",
                    "CI…"
                ),
                (
                    477,
                    "fernlight-labs/copperfox-api",
                    "A stop writes the saves",
                    "CI✓ ✓ready 💬1"
                ),
                (
                    12,
                    "fernlight-labs/mossgate-web",
                    "New config page",
                    "draft"
                ),
            ]
        );
        let first = &list.prs[0];
        assert_eq!(
            first.pr.url,
            "https://github.com/fernlight-labs/copperfox-api/pull/481"
        );
        assert!(first.pr.checked);
        assert_eq!(first.pr.asked_at, 1_000);
        // 2026-12-22T16:16:36Z
        assert_eq!(first.updated_ms, 1_797_956_196_000);
        assert_eq!(list.total, 3);
        assert_eq!(list.checked_ms, 1_000);
    }

    #[test]
    fn the_open_pr_list_keeps_the_last_known_values() {
        // GitHub still computes the merge state of #12: it says UNKNOWN.
        // The conflict it found before stays.
        let mut before = open_prs(&open_list_answer(), &OpenPrs::default(), 1_000).unwrap();
        before.prs[2].pr.known.mergeable = Some("CONFLICTING".into());
        before.asked_ms = 1_500;
        let list = open_prs(&open_list_answer(), &before, 2_000).unwrap();
        assert_eq!(list.prs[2].pr.badges, "⚠conflict draft");
        assert_eq!(list.asked_ms, 1_500);
        assert_eq!(list.checked_ms, 2_000);
        // Without what came before, nothing is known.
        let fresh = open_prs(&open_list_answer(), &OpenPrs::default(), 2_000).unwrap();
        assert_eq!(fresh.prs[2].pr.badges, "draft");
    }

    #[test]
    fn an_answer_asked_before_a_merge_never_brings_the_pr_back() {
        // The list was answered at 1_000. A refresh asks again at 2_000.
        let mut list = open_prs(&open_list_answer(), &OpenPrs::default(), 1_000).unwrap();
        assert!(list.takes(2_000));
        // Before its answer comes, a tag refresh sees #481 merged.
        let merged = "https://github.com/fernlight-labs/copperfox-api/pull/481";
        assert!(list.drop_finished(&[merged], 2_500));
        assert_eq!(list.prs.len(), 2);
        assert_eq!(list.total, 2);
        // The answer asked at 2_000 still holds #481 as open: it is dropped.
        assert!(!list.takes(2_000));
        // An answer asked after the merge is taken, and starts a new count.
        assert!(list.takes(3_000));
        let next = open_prs(&open_list_answer(), &list, 3_000).unwrap();
        assert!(next.dropped.is_empty());
        // An answer older than the saved one is dropped too.
        assert!(!next.takes(2_999));
    }

    #[test]
    fn a_merged_pr_outside_the_list_lowers_the_total_once() {
        let mut answer = open_list_answer();
        answer["totalCount"] = 60.into();
        let mut list = open_prs(&answer, &OpenPrs::default(), 1).unwrap();
        assert_eq!((list.prs.len(), list.total), (3, 60));
        // A tagged PR that is not among the 50 the list holds.
        let outside = "https://github.com/fernlight-labs/copperfox-api/pull/9";
        assert!(list.drop_finished(&[outside], 2));
        assert_eq!(list.total, 59);
        // Seen again, by another refresh: it counts once.
        assert!(!list.drop_finished(&[outside], 3));
        assert_eq!(list.total, 59);
        // In another case, it is the same PR.
        assert!(!list.drop_finished(&[&outside.to_uppercase()], 3));
        assert_eq!(list.total, 59);
        // With no PR left out, a PR outside the list was not counted.
        let mut full = open_prs(&open_list_answer(), &OpenPrs::default(), 1).unwrap();
        full.drop_finished(&["https://github.com/o/r/pull/1"], 2);
        assert_eq!((full.prs.len(), full.total), (3, 3));
    }

    #[test]
    fn the_open_pr_list_skips_what_is_not_an_open_pr() {
        let mut answer = open_list_answer();
        answer["nodes"][0]["state"] = "MERGED".into();
        answer["nodes"][1]["url"] = "javascript:alert(1)".into();
        answer["nodes"][2]["number"] = 13.into();
        answer["totalCount"] = 70.into();
        let list = open_prs(&answer, &OpenPrs::default(), 1).unwrap();
        assert!(list.prs.is_empty());
        // More PRs than the list holds: the total says so.
        assert_eq!(list.total, 70);
        assert_eq!(
            open_prs(&serde_json::json!({}), &OpenPrs::default(), 1),
            None
        );
    }

    #[test]
    fn the_open_pr_query_asks_for_the_badge_fields() {
        for query in [STATUS_QUERY, OPEN_PRS_QUERY] {
            for field in ["mergeStateStatus", "statusCheckRollup", "reviewThreads"] {
                assert!(query.contains(field), "{field} missing");
            }
        }
        assert!(OPEN_PRS_QUERY.contains(&format!("first: {OPEN_PRS_MAX}")));
        assert!(OPEN_PRS_QUERY.contains("nameWithOwner"));
    }

    #[test]
    fn detects_gh_pr_create() {
        assert!(is_pr_create("gh pr create --title x --assignee @me"));
        assert!(is_pr_create("cd repo && gh  pr \\\n  create --fill"));
        assert!(is_pr_create("url=$(gh pr create --fill)"));
        assert!(is_pr_create(
            "S=/tmp/x\ngit push -u origin fix\ngh pr create --body-file \"$S/body.md\""
        ));
        assert!(is_pr_create("GH_TOKEN=abc timeout 60 gh pr create --fill"));
        assert!(is_pr_create("git push && gh pr create --fill | tail -1"));
        assert!(is_pr_create("if gh pr create --fill; then echo ok; fi"));
        assert!(!is_pr_create("gh pr view 12"));
        assert!(!is_pr_create("gh pr list"));
    }

    #[test]
    fn ignores_gh_pr_create_as_text() {
        assert!(!is_pr_create("echo \"run gh pr create later\""));
        assert!(!is_pr_create("grep -rn 'gh pr create' ~/.claude"));
        assert!(!is_pr_create(
            "git commit -m \"docs: explain gh pr create hook\""
        ));
        assert!(!is_pr_create(
            "cat > README.md <<'EOF'\nIf the command ran `gh pr create`, it tags the pane.\nEOF"
        ));
        assert!(!is_pr_create(
            "python3 - <<'EOF'\nprint('gh pr create')\nEOF"
        ));
    }

    fn args(command: &str) -> Option<PrCreateArgs> {
        pr_create_args(
            command,
            Path::new("/work/repo"),
            Some(Path::new("/home/me")),
        )
    }

    fn want(dir: &str, head: Option<&str>, repo: Option<&str>) -> Option<PrCreateArgs> {
        Some(PrCreateArgs {
            dir: PathBuf::from(dir),
            head: head.map(str::to_owned),
            repo: repo.map(str::to_owned),
        })
    }

    #[test]
    fn pr_create_args_reads_each_flag_form() {
        let t = "gh pr create --title X --body-file f";
        assert_eq!(args(t), want("/work/repo", None, None));
        assert_eq!(
            args(&format!("{t} --head t21-fix")),
            want("/work/repo", Some("t21-fix"), None)
        );
        assert_eq!(
            args(&format!("{t} --head=t21-fix")),
            want("/work/repo", Some("t21-fix"), None)
        );
        assert_eq!(
            args(&format!("{t} -H t21-fix")),
            want("/work/repo", Some("t21-fix"), None)
        );
        assert_eq!(
            args(&format!("{t} --head fernlight:t21-fix")),
            want("/work/repo", Some("t21-fix"), None)
        );
        assert_eq!(
            args(&format!("{t} --head 't21-fix'")),
            want("/work/repo", Some("t21-fix"), None)
        );
        assert_eq!(
            args(&format!("{t} --repo o/r")),
            want("/work/repo", None, Some("o/r"))
        );
        assert_eq!(
            args(&format!("{t} --repo=o/r -H x")),
            want("/work/repo", Some("x"), Some("o/r"))
        );
        assert_eq!(
            args(&format!("{t} -R ghe.example.com/o/r")),
            want("/work/repo", None, Some("ghe.example.com/o/r"))
        );
        // Quotes hold a title or body together: what is in them does not
        // cut the flags after them.
        assert_eq!(
            args("gh pr create --title \"feat(pr): tag; the pane\" --body-file f --head t21-fix"),
            want("/work/repo", Some("t21-fix"), None)
        );
        assert_eq!(
            args("gh pr create --title 'fix(bar): a | b' --repo o/r 2>&1 | tail -1"),
            want("/work/repo", None, Some("o/r"))
        );
        assert_eq!(
            args(
                "cd /src/wt && gh pr create --title \"x\" --body \"$(cat <<'EOF'\n\
                 ## Summary (short)\nIt's done; see #12.\nEOF\n)\" --head t21-fix 2>&1 | tail -1"
            ),
            want("/src/wt", Some("t21-fix"), None)
        );
        assert_eq!(
            args("gh pr create --title \"a \\\"quoted\\\" (word)\" -H t21-fix"),
            want("/work/repo", Some("t21-fix"), None)
        );
        // A value joined to a short flag.
        assert_eq!(
            args(&format!("{t} -Ht21-fix -Ro/r")),
            want("/work/repo", Some("t21-fix"), Some("o/r"))
        );
        // A flag with no value, or a repo gh would not read as owner/name.
        assert_eq!(args(&format!("{t} --head")), None);
        assert_eq!(args(&format!("{t} -R https://github.com/o/r")), None);
    }

    #[test]
    fn pr_create_args_follows_cd() {
        let create = "gh pr create --fill 2>&1 | tail -1";
        assert_eq!(
            args(&format!("cd /src/wt && {create}")),
            want("/src/wt", None, None)
        );
        assert_eq!(
            args(&format!("cd ../wt && {create}")),
            want("/work/repo/../wt", None, None)
        );
        assert_eq!(
            args(&format!("cd ~/code/wt && {create}")),
            want("/home/me/code/wt", None, None)
        );
        assert_eq!(
            args(&format!("cd ~ && {create}")),
            want("/home/me", None, None)
        );
        assert_eq!(
            args(&format!("cd \"/src/wt\" && {create}")),
            want("/src/wt", None, None)
        );
        // Two cd: the second is relative to the first.
        assert_eq!(
            args(&format!("cd /src && cd wt && git push && {create}")),
            want("/src/wt", None, None)
        );
        // A cd after gh pr create does not count.
        assert_eq!(
            args(&format!("{create}; cd /elsewhere")),
            want("/work/repo", None, None)
        );
        // Redirects after the cd target do not count as a second word.
        for redirect in [
            "2>/dev/null",
            ">/dev/null",
            "2>&1",
            "&>/dev/null",
            "2> /dev/null",
        ] {
            assert_eq!(
                args(&format!("cd /src/wt {redirect} && {create}")),
                want("/src/wt", None, None),
                "{redirect}"
            );
        }
        // No HOME: a path with ~ cannot be read.
        assert_eq!(
            pr_create_args(&format!("cd ~/wt && {create}"), Path::new("/w"), None),
            None
        );
    }

    #[test]
    fn pr_create_args_skips_heredoc_bodies() {
        let body = |opener: &str, lines: &str, end: &str| {
            format!(
                "cd /src/wt && cat > /tmp/b.md {opener}\n{lines}\n{end}\n\
                 gh pr create --title x --body-file /tmp/b.md --head t21-fix | tail -1"
            )
        };
        let found = want("/src/wt", Some("t21-fix"), None);
        // An apostrophe, a cd line and a gh pr create line in the body.
        let lines = "It's done.\ncd /elsewhere\ngh pr create --head other\n(cd x)";
        assert_eq!(args(&body("<<'EOF'", lines, "EOF")), found);
        assert_eq!(args(&body("<<EOF", lines, "EOF")), found);
        assert_eq!(args(&body("<<\"EOF\"", lines, "EOF")), found);
        assert_eq!(args(&body("<< 'EOF'", lines, "EOF")), found);
        // With <<-, the end line may start with tabs.
        assert_eq!(args(&body("<<-EOF", lines, "\t\tEOF")), found);
        // Without -, a line with tabs is not the end: all that follows is body.
        assert_eq!(args(&body("<<EOF", lines, "\tEOF")), None);
        // <<< is a here-string: the next lines are commands.
        assert_eq!(
            args("cat <<< 'hi' >/dev/null\ncd /src/wt\ngh pr create --fill"),
            want("/src/wt", None, None)
        );
        assert_eq!(
            args("cat <<< \"It's\"\ngh pr create --fill -H t"),
            want("/work/repo", Some("t"), None)
        );
    }

    #[test]
    fn pr_create_args_skips_heredocs_in_a_quoted_body() {
        // The shape Claude Code writes, with --head after the body.
        let create = |lines: &str| {
            format!(
                "cd /src/wt && gh pr create --title \"feat(pr): x\" --body \"$(cat <<'EOF'\n\
                 ## Summary\n{lines}\nEOF\n)\" --head t21-fix 2>&1 | tail -1"
            )
        };
        let found = want("/src/wt", Some("t21-fix"), None);
        assert_eq!(args(&create("Show \"it's cut\" in the log")), found);
        assert_eq!(args(&create("Rename \"a (b)\" now; then (c")), found);
        assert_eq!(
            args(&create("cd /elsewhere\ngh pr create --head other")),
            found
        );
        // An unquoted heredoc end word, and a comment inside the $( ).
        assert_eq!(
            args("gh pr create --body \"$(cat <<EOF # it's the body\nIt's \"x\"\nEOF\n)\" -R o/r"),
            want("/work/repo", None, Some("o/r"))
        );
        // A $( ) that never closes.
        assert_eq!(
            args("gh pr create --body \"$(cat <<'EOF'\nx\nEOF\n\" --head b"),
            None
        );
    }

    #[test]
    fn pr_create_args_skips_comments() {
        assert_eq!(
            args("# Don't push again\ncd /src/wt && gh pr create --fill -H b # it's done"),
            want("/src/wt", Some("b"), None)
        );
        // A # inside a word is not a comment.
        assert_eq!(
            args("gh pr create --title fix#12 --head b"),
            want("/work/repo", Some("b"), None)
        );
    }

    #[test]
    fn pr_create_args_gives_up_on_what_it_cannot_read() {
        for command in [
            "gh pr create --fill --head $BRANCH",
            "gh pr create --fill --head \"$(git branch --show-current)\"",
            "gh pr create --fill --head `git branch --show-current`",
            "cd $WT && gh pr create --fill",
            "gh pr create --fill --repo $REPO",
            "gh pr create --fill; gh pr create --fill --head other",
            "pushd /src/wt && gh pr create --fill",
            "git -C /src/wt push && gh pr create --fill",
            "cd - && gh pr create --fill",
            "gh pr create --title \"not closed --head x",
            "(cd other && make) && gh pr create --fill",
            "X=$(cd other && pwd) && gh pr create --fill",
            "URL=\"$(gh pr create --fill | tail -1)\"",
            "echo \"gh pr create\"",
            "gh pr view 12",
        ] {
            assert_eq!(args(command), None, "{command}");
        }
    }

    const NOW: i64 = 1_766_500_000; // 2025-12-23T14:26:40Z

    fn node(number: u64, created: i64, head: &str, mine: bool) -> serde_json::Value {
        let created = chrono::DateTime::from_timestamp(created, 0)
            .unwrap()
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        serde_json::json!({
            "number": number,
            "url": format!("https://github.com/o/r/pull/{number}"),
            "createdAt": created,
            "headRefName": head,
            "viewerDidAuthor": mine,
        })
    }

    fn pick(nodes: &[serde_json::Value], head: Option<&str>) -> Result<u64, String> {
        let answer = serde_json::to_string(nodes).unwrap();
        pick_new_pr(&answer, head, NOW).map(|p| p.number)
    }

    #[test]
    fn pick_new_pr_takes_the_one_new_pr() {
        assert_eq!(
            pick(&[node(212, NOW - 3, "fix", true)], Some("fix")),
            Ok(212)
        );
        // No --head: the query already asked for the folder's branch.
        assert_eq!(pick(&[node(212, NOW - 3, "fix", true)], None), Ok(212));
        // Just inside the window, at both ends.
        assert_eq!(pick(&[node(212, NOW - 120, "fix", true)], None), Ok(212));
        assert_eq!(pick(&[node(212, NOW + 10, "fix", true)], None), Ok(212));
        // An old PR of the same branch does not count.
        assert_eq!(
            pick(
                &[
                    node(9, NOW - 900, "fix", true),
                    node(212, NOW - 3, "fix", true)
                ],
                None
            ),
            Ok(212)
        );
        let url = pick_new_pr(
            &serde_json::to_string(&[node(212, NOW, "fix", true)]).unwrap(),
            None,
            NOW,
        )
        .unwrap()
        .url;
        assert_eq!(url, "https://github.com/o/r/pull/212");
    }

    #[test]
    fn pick_new_pr_says_why_it_found_nothing() {
        let why = |nodes: &[serde_json::Value], head| pick(nodes, head).unwrap_err();
        assert!(why(&[], None).contains("no open PR of yours"));
        assert!(why(&[node(212, NOW, "fix", false)], None).contains("no open PR of yours"));
        assert!(why(&[node(212, NOW, "other", true)], Some("fix")).contains("no open PR of yours"));
        assert!(why(&[node(212, NOW - 600, "fix", true)], None).contains("too old"));
        assert!(why(&[node(212, NOW + 11, "fix", true)], None).contains("too old"));
        let several = why(
            &[node(212, NOW - 5, "fix", true), node(213, NOW, "fix", true)],
            None,
        );
        assert!(
            several.contains("several") && several.contains("#212") && several.contains("#213")
        );
        assert!(
            pick_new_pr("not json", None, NOW)
                .unwrap_err()
                .contains("cannot read")
        );
        assert!(
            pick_new_pr("null", None, NOW)
                .unwrap_err()
                .contains("cannot read")
        );
    }

    #[test]
    fn finds_last_pr_url_in_hook_json() {
        // tool_response as Claude Code sends it: JSON with escaped newlines.
        let resp = r#"{"stdout":"Warning: 2 uncommitted changes\nhttps://github.com/AymericFerreira/Zenith/pull/438\n","stderr":"\nCreating pull request for fix into main in AymericFerreira/Zenith\n\n"}"#;
        assert_eq!(
            last_pr_url(resp),
            Some(Pr::new(
                "https://github.com/AymericFerreira/Zenith/pull/438".into(),
                438
            ))
        );
    }

    #[test]
    fn existing_pr_message_still_tags() {
        let resp = "a pull request for branch \"fix\" into branch \"main\" already exists:\nhttps://github.com/o/r/pull/12";
        assert_eq!(last_pr_url(resp), Some(pr(12)));
    }

    #[test]
    fn ignores_urls_that_are_not_prs() {
        assert_eq!(
            last_pr_url("see https://github.com/o/r/issues/3 and https://github.com/o/r"),
            None
        );
        assert_eq!(last_pr_url("no url here"), None);
    }

    #[test]
    fn cleans_url_tail() {
        assert_eq!(
            parse_pr_url("https://github.com/o/r/pull/7/files"),
            Some(pr(7))
        );
        assert_eq!(
            parse_pr_url("https://github.com/o/r/pull/7#issuecomment-1"),
            Some(pr(7))
        );
        assert_eq!(parse_pr_url("https://github.com/o/r/pull/x"), None);
    }

    #[test]
    fn pr_host() {
        assert_eq!(pr(1).host(), "github.com");
    }

    #[test]
    fn names_the_pane() {
        assert_eq!(pane_name("Fix camera", &[pr(438)]), "#438 · Fix camera");
        let mut a = pr(438);
        a.badges = "CI✓ 💬2".into();
        let mut b = pr(441);
        b.badges = "CI…".into();
        assert_eq!(
            pane_name("Fix camera", &[a, b]),
            "#438 CI✓ 💬2 | #441 CI… · Fix camera"
        );
        assert_eq!(pane_name("  ", &[pr(5)]), "#5");
    }

    #[test]
    fn cuts_a_long_pane_text() {
        let name = pane_name("Zellij session rename on PR numbers and merges", &[pr(2)]);
        assert_eq!(name, "#2 · Zellij session rename on PR numbers and…");
        assert_eq!(
            name.split(" · ").nth(1).unwrap().chars().count(),
            BASE_MAX_CHARS
        );
    }

    fn status(json: &str) -> PrStatus {
        summarize(&serde_json::from_str(json).unwrap(), &Known::default()).unwrap()
    }

    #[test]
    fn summarizes_an_open_pr() {
        let s = status(
            r#"{"state":"OPEN","isDraft":false,"mergeable":"MERGEABLE","reviewDecision":null,
                "author":{"login":"me"},
                "commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":"SUCCESS"}}}]},
                "latestReviews":{"nodes":[{"state":"COMMENTED"}]},
                "reviewThreads":{"nodes":[{"isResolved":true},{"isResolved":false}]},
                "comments":{"nodes":[
                    {"author":{"login":"sourcery-ai","__typename":"Bot"}},
                    {"author":{"login":"me","__typename":"User"}},
                    {"author":{"login":"alice","__typename":"User"}}]}}"#,
        );
        assert_eq!(s.badges, "CI✓ 💬2");
        assert!(!s.finished);
    }

    #[test]
    fn counts_only_comments_the_author_has_not_answered() {
        let badges = |commit: &str, comments: &[String], reviews: &[String]| {
            status(&format!(
                r#"{{"state":"OPEN","author":{{"login":"me"}},
                    "commits":{{"nodes":[{{"commit":{commit}}}]}},
                    "comments":{{"nodes":[{}]}},
                    "reviews":{{"nodes":[{}]}}}}"#,
                comments.join(","),
                reviews.join(",")
            ))
            .badges
        };
        // A commit at `at`, written and committed by `by`.
        let commit = |at: &str, by: &str| {
            format!(
                r#"{{"committedDate":"{at}","author":{{"user":{{"login":"{by}"}}}},
                    "committer":{{"user":{{"login":"{by}"}}}}}}"#
            )
        };
        let comment = |at: &str, login: &str, kind: &str| {
            format!(
                r#"{{"createdAt":"{at}","author":{{"login":"{login}","__typename":"{kind}"}}}}"#
            )
        };
        let alice = |at: &str| comment(at, "alice", "User");
        let me = |at: &str| comment(at, "me", "User");
        let review = |at: &str, login: &str| {
            format!(r#"{{"submittedAt":"{at}","author":{{"login":"{login}"}}}}"#)
        };
        let early = commit("2026-12-01T09:00:00Z", "me");

        // Two comments after the last commit: both wait.
        let two = [alice("2026-12-01T10:00:00Z"), alice("2026-12-01T11:00:00Z")];
        assert_eq!(badges(&early, &two, &[]), "💬2");
        // A commit by the author after the first one answers it.
        assert_eq!(
            badges(&commit("2026-12-01T10:30:00Z", "me"), &two, &[]),
            "💬1"
        );
        // A commit by someone else answers nothing.
        assert_eq!(
            badges(&commit("2026-12-01T12:00:00Z", "bob"), &two, &[]),
            "💬2"
        );
        // So does a commit with no GitHub user behind it.
        let unknown = r#"{"committedDate":"2026-12-01T12:00:00Z"}"#;
        assert_eq!(badges(unknown, &two, &[]), "💬2");
        // A reply by the author after both answers both.
        let mut replied = two.to_vec();
        replied.push(me("2026-12-01T12:00:00Z"));
        assert_eq!(badges(&early, &replied, &[]), "");
        // So does a review by the author, such as a reply in a review thread,
        // but not a review by someone else.
        let late = |login| [review("2026-12-01T12:00:00Z", login)];
        assert_eq!(badges(&early, &two, &late("me")), "");
        assert_eq!(badges(&early, &two, &late("alice")), "💬2");
        // A comment after the reply waits again. Bots never count.
        let mut again = replied.clone();
        again.push(alice("2026-12-01T13:00:00Z"));
        again.push(comment("2026-12-01T13:00:00Z", "ci", "Bot"));
        assert_eq!(badges(&early, &again, &[]), "💬1");
        // A comment from the same second as the answer still counts.
        let same = [alice("2026-12-01T12:00:00Z")];
        assert_eq!(badges(&early, &same, &late("me")), "💬1");
        // committedDate keeps the committer's offset: 11:30-05:00 is 16:30Z,
        // after a comment at 12:00Z, even though "11:30" sorts before "12:00".
        let offset = commit("2026-12-01T11:30:00-05:00", "me");
        assert_eq!(badges(&offset, &[alice("2026-12-01T12:00:00Z")], &[]), "");
        // No date to compare with: the comment counts.
        assert_eq!(badges("null", &two, &[]), "💬2");
        let undated = [r#"{"author":{"login":"alice","__typename":"User"}}"#.to_owned()];
        assert_eq!(badges(&early, &undated, &[]), "💬1");
    }

    #[test]
    fn summarizes_ci_review_conflict_and_draft() {
        let s = status(
            r#"{"state":"OPEN","isDraft":true,"mergeable":"CONFLICTING","reviewDecision":"CHANGES_REQUESTED",
                "author":{"login":"me"},
                "commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":"FAILURE"}}}]}}"#,
        );
        assert_eq!(s.badges, "CI✗ ✗changes ⚠conflict draft");
        let s = status(
            r#"{"state":"OPEN","reviewDecision":null,
                "commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":"PENDING"}}}]},
                "latestReviews":{"nodes":[{"state":"APPROVED"}]}}"#,
        );
        assert_eq!(s.badges, "CI… ✓approved");
        // No checks at all, nothing else to say.
        let s = status(
            r#"{"state":"OPEN","commits":{"nodes":[{"commit":{"statusCheckRollup":null}}]}}"#,
        );
        assert_eq!(s.badges, "");
    }

    /// A `pullRequest` answer shaped like the real one, as `gh api graphql`
    /// gives it for an open PR with a passing CI and no comments.
    fn answer(
        merge_state: &str,
        decision: Option<&str>,
        ci: &str,
        latest: &[&str],
    ) -> serde_json::Value {
        serde_json::json!({
            "state": "OPEN",
            "isDraft": false,
            "mergeable": if merge_state == "DIRTY" { "CONFLICTING" } else { "MERGEABLE" },
            "mergeStateStatus": merge_state,
            "reviewDecision": decision,
            "author": {"login": "me"},
            "commits": {"nodes": [{"commit": {
                "committedDate": "2026-12-01T09:00:00Z",
                "author": {"user": {"login": "me"}},
                "committer": {"user": {"login": "me"}},
                "statusCheckRollup": {"state": ci}
            }}]},
            "latestReviews": {"nodes": latest.iter().map(|s| serde_json::json!({"state": s})).collect::<Vec<_>>()},
            "reviews": {"nodes": []},
            "reviewThreads": {"nodes": []},
            "comments": {"nodes": []}
        })
    }

    fn badges_of(v: serde_json::Value) -> String {
        summarize(&v, &Known::default()).unwrap().badges
    }

    #[test]
    fn approved_and_clean_is_ready_to_merge() {
        let ready = answer("CLEAN", Some("APPROVED"), "SUCCESS", &["APPROVED"]);
        assert_eq!(badges_of(ready.clone()), "CI✓ ✓ready");
        // GitHub runs its own hooks on merge: still ready.
        let hooks = answer("HAS_HOOKS", Some("APPROVED"), "SUCCESS", &["APPROVED"]);
        assert_eq!(badges_of(hooks), "CI✓ ✓ready");
        // No CI at all: nothing to wait for.
        let mut no_ci = ready.clone();
        no_ci["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = serde_json::Value::Null;
        assert_eq!(badges_of(no_ci), "✓ready");
        // A repo with no required review: an approving review is enough.
        let optional = answer("CLEAN", None, "SUCCESS", &["COMMENTED", "APPROVED"]);
        assert_eq!(badges_of(optional), "CI✓ ✓ready");
        // Open threads still show, next to the badge.
        let mut thread = ready;
        thread["reviewThreads"]["nodes"] = serde_json::json!([{"isResolved": false}]);
        assert_eq!(badges_of(thread), "CI✓ ✓ready 💬1");
    }

    #[test]
    fn approved_but_blocked_is_only_approved() {
        let approved =
            |merge_state, ci| badges_of(answer(merge_state, Some("APPROVED"), ci, &["APPROVED"]));
        // CI failed, or still runs.
        assert_eq!(approved("UNSTABLE", "FAILURE"), "CI✗ ✓approved");
        assert_eq!(approved("CLEAN", "FAILURE"), "CI✗ ✓approved");
        assert_eq!(approved("BLOCKED", "PENDING"), "CI… ✓approved");
        assert_eq!(approved("CLEAN", "PENDING"), "CI… ✓approved");
        // A required check or review is missing, or the branch is behind.
        assert_eq!(approved("BLOCKED", "SUCCESS"), "CI✓ ✓approved");
        assert_eq!(approved("BEHIND", "SUCCESS"), "CI✓ ✓approved");
        // A merge conflict.
        assert_eq!(approved("DIRTY", "SUCCESS"), "CI✓ ✓approved ⚠conflict");
        // GitHub has not computed it yet, or an old answer has no such field.
        assert_eq!(approved("UNKNOWN", "SUCCESS"), "CI✓ ✓approved");
        let mut old = answer("CLEAN", Some("APPROVED"), "SUCCESS", &["APPROVED"]);
        old.as_object_mut().unwrap().remove("mergeStateStatus");
        assert_eq!(badges_of(old), "CI✓ ✓approved");
        // A draft: GitHub calls it CLEAN, but it cannot be merged.
        let mut draft = answer("CLEAN", Some("APPROVED"), "SUCCESS", &["APPROVED"]);
        draft["isDraft"] = serde_json::json!(true);
        assert_eq!(badges_of(draft), "CI✓ ✓approved draft");
    }

    #[test]
    fn changes_requested_shows_changes() {
        let changes = answer(
            "BLOCKED",
            Some("CHANGES_REQUESTED"),
            "SUCCESS",
            &["COMMENTED", "CHANGES_REQUESTED"],
        );
        assert_eq!(badges_of(changes), "CI✓ ✗changes");
        // Even when GitHub would let it merge: the request wins.
        let clean = answer("CLEAN", Some("CHANGES_REQUESTED"), "SUCCESS", &[]);
        assert_eq!(badges_of(clean), "CI✓ ✗changes");
        // No required review: the latest reviews decide, and a request wins
        // over an approval.
        let optional = answer("CLEAN", None, "SUCCESS", &["APPROVED", "CHANGES_REQUESTED"]);
        assert_eq!(badges_of(optional), "CI✓ ✗changes");
    }

    #[test]
    fn review_required_shows_no_review_badge() {
        // Waiting for its first review.
        let waiting = answer("BLOCKED", Some("REVIEW_REQUIRED"), "SUCCESS", &[]);
        assert_eq!(badges_of(waiting), "CI✓");
        // One approval out of two required: not approved yet.
        let half = answer("BLOCKED", Some("REVIEW_REQUIRED"), "SUCCESS", &["APPROVED"]);
        assert_eq!(badges_of(half), "CI✓");
        // No review needed and none given: clean, but nobody approved it.
        let unreviewed = answer("CLEAN", None, "SUCCESS", &["COMMENTED"]);
        assert_eq!(badges_of(unreviewed), "CI✓");
        // A decision we do not know: the latest reviews decide.
        let unknown = answer("CLEAN", Some("SOMETHING_NEW"), "SUCCESS", &["APPROVED"]);
        assert_eq!(badges_of(unknown), "CI✓ ✓ready");
    }

    #[test]
    fn merged_and_closed_answers_are_finished() {
        // As GitHub answers for a merged or closed PR: everything else is
        // still filled in, and must not matter.
        for state in ["MERGED", "CLOSED"] {
            let mut v = answer("UNKNOWN", Some("APPROVED"), "SUCCESS", &["APPROVED"]);
            v["state"] = serde_json::json!(state);
            v["mergeable"] = serde_json::json!("UNKNOWN");
            v["reviewThreads"]["nodes"] = serde_json::json!([{"isResolved": false}]);
            assert_eq!(
                summarize(&v, &Known::default()),
                Some(PrStatus {
                    finished: true,
                    merged: state == "MERGED",
                    ..Default::default()
                }),
                "{state}"
            );
        }
    }

    /// A `gh` answer for an open PR that gives exactly `badges`. Each badge
    /// sets the fields GitHub would send for it.
    fn open_answer(badges: &str) -> serde_json::Value {
        let has = |b: &str| has_badge(badges, b);
        let ci = if has("CI✓") {
            serde_json::json!({"state": "SUCCESS"})
        } else if has("CI✗") {
            serde_json::json!({"state": "FAILURE"})
        } else if has("CI…") {
            serde_json::json!({"state": "PENDING"})
        } else {
            serde_json::Value::Null
        };
        let (decision, merge_state) = if has("✓ready") {
            ("APPROVED", "CLEAN")
        } else if has("✓approved") {
            ("APPROVED", "BLOCKED")
        } else if has("✗changes") {
            ("CHANGES_REQUESTED", "BLOCKED")
        } else {
            ("REVIEW_REQUIRED", "BLOCKED")
        };
        let conflict = has("⚠conflict");
        let threads: Vec<_> = (0..comment_count(badges))
            .map(|_| serde_json::json!({"isResolved": false}))
            .collect();
        let v = serde_json::json!({
            "state": "OPEN",
            "isDraft": has("draft"),
            "mergeable": if conflict { "CONFLICTING" } else { "MERGEABLE" },
            "mergeStateStatus": if conflict { "DIRTY" } else { merge_state },
            "reviewDecision": decision,
            "author": {"login": "me"},
            "commits": {"nodes": [{"commit": {"oid": "c1", "statusCheckRollup": ci}}]},
            "reviewThreads": {"nodes": threads},
        });
        assert_eq!(summarize(&v, &Known::default()).unwrap().badges, badges);
        v
    }

    /// The answer asked for at `asked_at` (Unix ms) says the PR shows `badges`.
    fn open_at(asked_at: u64, badges: &str) -> Answer {
        Answer {
            asked_at,
            pr: open_answer(badges),
        }
    }

    /// The answer asked for at `asked_at` says the PR is merged or closed.
    fn ended_at(asked_at: u64, state: &str) -> Answer {
        Answer {
            asked_at,
            pr: serde_json::json!({"state": state}),
        }
    }

    fn answers(list: &[(&Pr, Answer)]) -> HashMap<String, Answer> {
        list.iter()
            .map(|(p, a)| (p.url.clone(), a.clone()))
            .collect()
    }

    /// A tag on pane `pane` of session `s` that holds `prs`.
    fn tag_with(pane: u32, prs: impl IntoIterator<Item = Pr>) -> PaneTag {
        PaneTag {
            session: "s".into(),
            pane,
            base: format!("pane {pane}"),
            prs: prs.into_iter().collect(),
            ..Default::default()
        }
    }

    /// The events of `changes`, as seen from `tags`.
    fn sent(tags: &[PaneTag], changes: &[Change]) -> Vec<&'static str> {
        let places: Vec<Place> = tags.iter().map(|t| t.place(None)).collect();
        changes
            .iter()
            .flat_map(|c| c.notices(&places))
            .map(|n| n.event)
            .collect()
    }

    #[test]
    fn a_finished_pr_leaves_the_tag() {
        let (a, b) = (pr(438), pr(441));
        let mut tags = [tag_with(3, [])];
        tags[0].base = "Fix camera".into();
        tags[0].add(a.clone());
        tags[0].add(b.clone());

        // Both open: new badges, and the name shows them.
        let log = apply(
            &mut tags,
            &answers(&[(&a, open_at(1, "CI✓ ✓ready")), (&b, open_at(1, "CI…"))]),
        );
        assert_eq!(log.len(), 2);
        assert_eq!(tags[0].name(), "#438 CI✓ ✓ready | #441 CI… · Fix camera");

        // `gh` failed for both: no entry, nothing changes.
        assert!(apply(&mut tags, &HashMap::new()).is_empty());
        assert_eq!(tags[0].prs.len(), 2);

        // #438 is merged: only #441 is left in the name.
        let log = apply(
            &mut tags,
            &answers(&[
                (&a, ended_at(2, "MERGED")),
                (&b, open_at(2, "CI✓ ✗changes")),
            ]),
        );
        assert_eq!(
            log.iter().map(Change::log_line).collect::<Vec<_>>(),
            vec![
                "https://github.com/o/r/pull/438 is merged".to_owned(),
                "https://github.com/o/r/pull/441: \"CI…\" -> \"CI✓ ✗changes\"".to_owned(),
            ]
        );
        assert_eq!(tags[0].name(), "#441 CI✓ ✗changes · Fix camera");

        // #441 is closed without a merge: no PR left, so the pane gets its
        // old name back.
        let log = apply(&mut tags, &answers(&[(&b, ended_at(3, "CLOSED"))]));
        assert_eq!(
            log[0].log_line(),
            "https://github.com/o/r/pull/441 is closed"
        );
        assert!(tags[0].prs.is_empty());
    }

    #[test]
    fn the_first_answer_sends_no_event() {
        let a = pr(438);
        let mut tags = [tag_with(3, [a.clone()])];

        // First answer: no event, even for a failed CI.
        let log = apply(&mut tags, &answers(&[(&a, open_at(1, "CI✗ 💬2"))]));
        assert_eq!(log.len(), 1);
        assert!(sent(&tags, &log).is_empty());

        // The next change does send one.
        let log = apply(&mut tags, &answers(&[(&a, open_at(2, "CI✓ 💬2"))]));
        assert_eq!(sent(&tags, &log), vec!["ci_passed"]);
    }

    #[test]
    fn a_first_answer_with_no_badge_still_counts_as_checked() {
        let a = pr(438);
        let mut tags = [tag_with(3, [a.clone()])];
        // No CI, no review: nothing to show, and nothing changes in the name.
        assert!(apply(&mut tags, &answers(&[(&a, open_at(1, ""))])).is_empty());
        assert!(tags[0].prs[0].checked);
        // The merge still sends its event.
        let log = apply(&mut tags, &answers(&[(&a, ended_at(2, "MERGED"))]));
        assert_eq!(sent(&tags, &log), vec!["merged"]);
    }

    #[test]
    fn a_tag_saved_before_checked_existed_counts_badges_as_seen() {
        let mut tags: [PaneTag; 1] = [serde_json::from_str(
            r##"{"session":"s","pane":3,"base":"","applied":"#438 CI…",
                "prs":[{"url":"https://github.com/o/r/pull/438","number":438,"badges":"CI…"}]}"##,
        )
        .unwrap()];
        assert!(!tags[0].prs[0].checked);
        let log = apply(&mut tags, &answers(&[(&pr(438), open_at(1, "CI✗"))]));
        assert_eq!(sent(&tags, &log), vec!["ci_failed"]);
    }

    #[test]
    fn merged_and_closed_send_their_own_event() {
        let a = pr(438);
        for (state, event, says) in [
            ("MERGED", "merged", "merged"),
            ("CLOSED", "closed", "closed without merge"),
        ] {
            let mut tags = [tag_with(3, [a.clone()])];
            tags[0].prs[0].checked = true;
            tags[0].prs[0].badges = "CI✓ ✓ready".into();
            let log = apply(&mut tags, &answers(&[(&a, ended_at(1, state))]));
            let notices = log[0].notices(&[tags[0].place(None)]);
            assert_eq!(notices.len(), 1);
            assert_eq!(notices[0].event, event);
            assert_eq!(notices[0].message, format!("PR #438 in r: {says}"));
            assert_eq!(notices[0].badges_before, "CI✓ ✓ready");
            assert_eq!(notices[0].badges_now, "");
        }
    }

    /// PR 441, checked, with these badges.
    fn checked(badges: &str) -> Pr {
        let mut p = pr(441);
        p.badges = badges.into();
        p.checked = true;
        p
    }

    #[test]
    fn a_pr_in_two_panes_sends_each_event_once() {
        let p = checked("CI… ✓approved");
        let mut tags = [tag_with(1, [p.clone()]), tag_with(2, [p.clone()])];
        let log = apply(&mut tags, &answers(&[(&p, open_at(1, "CI✓ ✓ready"))]));
        assert_eq!(sent(&tags, &log), vec!["ci_passed", "ready"]);
        // Both panes show the new state.
        for tag in &tags {
            assert_eq!(tag.prs[0].badges, "CI✓ ✓ready");
        }
        // The same answer again changes nothing, in either pane.
        assert!(apply(&mut tags, &answers(&[(&p, open_at(2, "CI✓ ✓ready"))])).is_empty());
        // A merge leaves both tags, and says so once.
        let log = apply(&mut tags, &answers(&[(&p, ended_at(3, "MERGED"))]));
        assert_eq!(sent(&tags, &log), vec!["merged"]);
        assert!(tags.iter().all(|t| t.prs.is_empty()));
    }

    #[test]
    fn a_pane_behind_the_others_does_not_send_the_event_again() {
        // Pane 2 still has an old copy of the PR, for example because its
        // tag was saved by an older version. The newest copy decides.
        let mut new = checked("CI✓ ✓ready");
        new.asked_at = 5;
        let mut old = checked("CI… ✓approved");
        old.asked_at = 2;
        let mut tags = [tag_with(1, [new.clone()]), tag_with(2, [old])];
        let log = apply(&mut tags, &answers(&[(&new, open_at(6, "CI✓ ✓ready"))]));
        assert!(log.is_empty());
        assert_eq!(tags[1].prs[0].badges, "CI✓ ✓ready");
    }

    #[test]
    fn a_new_pane_with_a_known_pr_neither_mutes_nor_doubles_an_event() {
        // Pane 1 has watched the PR for a while. Pane 2 just got tagged.
        let known = checked("CI✓ ✓approved");
        let fresh = pr(441);
        let mut tags = [tag_with(1, [known.clone()]), tag_with(2, [fresh])];
        let log = apply(&mut tags, &answers(&[(&known, open_at(1, "CI✓ ✓ready"))]));
        assert_eq!(sent(&tags, &log), vec!["ready"]);
        assert!(tags[1].prs[0].checked);
        assert_eq!(tags[1].prs[0].badges, "CI✓ ✓ready");
    }

    #[test]
    fn an_older_answer_is_dropped() {
        // Two refreshes asked about the PR. The one that asked last answered
        // first. The slow one then comes in with the older state.
        let p = checked("CI… ✓approved");
        let mut tags = [tag_with(1, [p.clone()])];
        let log = apply(&mut tags, &answers(&[(&p, open_at(20, "CI✓ ✓ready"))]));
        assert_eq!(sent(&tags, &log), vec!["ci_passed", "ready"]);
        let log = apply(&mut tags, &answers(&[(&p, open_at(10, "CI✗ ✓approved"))]));
        assert!(log.is_empty());
        assert_eq!(tags[0].prs[0].badges, "CI✓ ✓ready");
        // So the next answer, the same as the newest, sends nothing again.
        assert!(apply(&mut tags, &answers(&[(&p, open_at(30, "CI✓ ✓ready"))])).is_empty());
    }

    /// `open_answer(badges)` with `mergeable` and `mergeStateStatus` replaced.
    fn computing(badges: &str, mergeable: Option<&str>, merge_state: Option<&str>) -> Answer {
        let mut v = open_answer(badges);
        for (field, value) in [("mergeable", mergeable), ("mergeStateStatus", merge_state)] {
            match value {
                Some(value) => v[field] = serde_json::json!(value),
                None => {
                    v.as_object_mut().unwrap().remove(field);
                }
            }
        }
        Answer { asked_at: 0, pr: v }
    }

    #[test]
    fn an_unknown_merge_state_keeps_the_last_known_one() {
        for (badges, mergeable, merge_state) in [
            ("CI✓ ✓ready", Some("UNKNOWN"), Some("UNKNOWN")),
            ("CI✓ ✓ready", Some("MERGEABLE"), Some("UNKNOWN")),
            ("CI✓ ✓ready", Some("UNKNOWN"), Some("CLEAN")),
            ("CI✓ ✓ready", None, None),
            ("CI✓ ✓approved ⚠conflict", Some("UNKNOWN"), Some("UNKNOWN")),
            ("CI✓ ✓approved ⚠conflict", Some("UNKNOWN"), Some("DIRTY")),
        ] {
            let p = checked("CI✓ ✓approved");
            let mut tags = [tag_with(1, [p.clone()])];
            let log = apply(&mut tags, &answers(&[(&p, open_at(1, badges))]));
            assert_eq!(log.len(), 1, "{badges}");
            // GitHub computes the merge state again: the badges stay.
            let mut unknown = computing(badges, mergeable, merge_state);
            unknown.asked_at = 2;
            let log = apply(&mut tags, &answers(&[(&p, unknown)]));
            assert!(log.is_empty(), "{badges} {mergeable:?} {merge_state:?}");
            assert_eq!(tags[0].prs[0].badges, badges);
            // And when it knows again, the same state sends nothing.
            let log = apply(&mut tags, &answers(&[(&p, open_at(3, badges))]));
            assert!(sent(&tags, &log).is_empty(), "{badges}");
        }
    }

    #[test]
    fn unknown_is_never_saved_as_known() {
        let p = checked("CI✓ ✓ready");
        let mut tags = [tag_with(1, [p.clone()])];
        apply(&mut tags, &answers(&[(&p, open_at(1, "CI✓ ✓ready"))]));
        let mut unknown = computing("CI✓ ✓ready", Some("UNKNOWN"), Some("UNKNOWN"));
        for at in 2..5 {
            unknown.asked_at = at;
            apply(&mut tags, &answers(&[(&p, unknown.clone())]));
        }
        let known = &tags[0].prs[0].known;
        assert_eq!(known.mergeable.as_deref(), Some("MERGEABLE"));
        assert_eq!(known.merge_state.as_deref(), Some("CLEAN"));
    }

    #[test]
    fn with_nothing_known_an_unknown_merge_state_is_not_ready() {
        let v = computing("CI✓ ✓ready", Some("UNKNOWN"), Some("UNKNOWN")).pr;
        assert_eq!(
            summarize(&v, &Known::default()).unwrap().badges,
            "CI✓ ✓approved"
        );
    }

    #[test]
    fn an_event_fires_again_once_the_state_really_went_away() {
        let p = checked("CI✓ ✓approved");
        let mut tags = [tag_with(1, [p.clone()])];
        let mut events = Vec::new();
        for (at, badges) in [
            (1, "CI✓ ✓ready"),
            // A push: CI runs again, so the PR is no longer ready.
            (2, "CI… ✓approved"),
            (3, "CI✓ ✓ready"),
            // The base branch moved and now conflicts.
            (4, "CI✓ ✓approved ⚠conflict"),
            (5, "CI✓ ✓ready"),
            (6, "CI✓ ✓approved ⚠conflict"),
        ] {
            let log = apply(&mut tags, &answers(&[(&p, open_at(at, badges))]));
            events.extend(sent(&tags, &log));
        }
        assert_eq!(
            events,
            vec![
                "ready",
                "ci_passed",
                "ready",
                "conflict",
                "ready",
                "conflict"
            ]
        );
    }

    #[test]
    fn a_tag_saved_before_known_existed_holds_its_badges() {
        // An old tag: badges, but no `known` and no `asked_at`.
        for badges in ["CI✓ ✓ready", "CI✓ ✓approved ⚠conflict"] {
            let p = checked(badges);
            assert!(p.known.is_empty());
            let mut tags = [tag_with(1, [p.clone()])];
            let mut unknown = computing(badges, Some("UNKNOWN"), Some("UNKNOWN"));
            unknown.asked_at = 1;
            assert!(apply(&mut tags, &answers(&[(&p, unknown)])).is_empty());
            assert_eq!(tags[0].prs[0].badges, badges);
        }
    }

    #[test]
    fn a_missing_ci_on_the_same_commit_keeps_the_last_one() {
        let p = checked("CI✗");
        let mut tags = [tag_with(1, [p.clone()])];
        apply(&mut tags, &answers(&[(&p, open_at(1, "CI✗"))]));
        // The same commit, but no CI state this time.
        let mut gap = open_at(2, "");
        assert_eq!(gap.pr["commits"]["nodes"][0]["commit"]["oid"], "c1");
        assert!(apply(&mut tags, &answers(&[(&p, gap.clone())])).is_empty());
        assert_eq!(tags[0].prs[0].badges, "CI✗");
        // A new commit with no check yet really has no CI.
        gap.asked_at = 3;
        gap.pr["commits"]["nodes"][0]["commit"]["oid"] = serde_json::json!("c2");
        let log = apply(&mut tags, &answers(&[(&p, gap)]));
        assert_eq!(log[0].badges, "");
        // Its CI fails too: that is new, so it is sent.
        let mut failed = open_at(4, "CI✗");
        failed.pr["commits"]["nodes"][0]["commit"]["oid"] = serde_json::json!("c2");
        let log = apply(&mut tags, &answers(&[(&p, failed)]));
        assert_eq!(sent(&tags, &log), vec!["ci_failed"]);
    }

    #[test]
    fn a_comment_once_answered_stays_answered() {
        // Alice comments at 10:00. The author answers with a commit at 10:30.
        let answer = |at: u64, commit_by: &str, commit_at: &str| Answer {
            asked_at: at,
            pr: serde_json::json!({
                "state": "OPEN",
                "author": {"login": "me"},
                "commits": {"nodes": [{"commit": {
                    "oid": format!("{commit_by}-{commit_at}"),
                    "committedDate": commit_at,
                    "author": {"user": {"login": commit_by}},
                    "committer": {"user": {"login": commit_by}},
                }}]},
                "comments": {"nodes": [{
                    "createdAt": "2026-12-01T10:00:00Z",
                    "author": {"login": "alice", "__typename": "User"},
                }]},
            }),
        };
        let p = checked("💬1");
        let mut tags = [tag_with(1, [p.clone()])];
        let log = apply(
            &mut tags,
            &answers(&[(&p, answer(1, "me", "2026-12-01T10:30:00Z"))]),
        );
        assert_eq!(log[0].badges, "");
        // Bob pushes a commit on top. The last commit is no longer the
        // author's, but alice's comment was still answered at 10:30.
        let log = apply(
            &mut tags,
            &answers(&[(&p, answer(2, "bob", "2026-12-01T11:00:00Z"))]),
        );
        assert!(log.is_empty(), "{log:?}");
        assert_eq!(tags[0].prs[0].badges, "");
    }

    #[test]
    fn known_values_round_trip_and_old_tags_load() {
        let mut p = checked("CI✓ ✓ready");
        p.asked_at = 7;
        p.known = Known {
            mergeable: Some("MERGEABLE".into()),
            merge_state: Some("CLEAN".into()),
            commit: Some("c1".into()),
            ci: Some("SUCCESS".into()),
            answered: Some("2026-12-01T10:30:00+00:00".into()),
        };
        let back: Pr = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        // Nothing known: no `known` key at all.
        let plain = serde_json::to_value(checked("")).unwrap();
        assert!(plain.get("known").is_none());
    }

    fn zenith_pr(badges: &str) -> Pr {
        let mut p = Pr::new("https://github.com/you/Zenith/pull/441".into(), 441);
        p.badges = badges.into();
        p.checked = true;
        p
    }

    #[test]
    fn the_notice_json_has_every_field() {
        let change = Change {
            pr: zenith_pr("CI… 💬1"),
            badges: "CI✗ 💬3".into(),
            end: None,
        };
        let tag = |session: &str, pane, base: &str| PaneTag {
            session: session.into(),
            pane,
            base: base.into(),
            ..Default::default()
        };
        // Given out of order: the notice sorts them by session, then pane id.
        let places = [
            tag("work", 9, "Review camera").place(None),
            tag("work", 7, "  Fix camera timeout ").place(Some("Zenith")),
        ];
        let json: Vec<serde_json::Value> = change
            .notices(&places)
            .iter()
            .map(|n| serde_json::to_value(n).unwrap())
            .collect();
        let expected = |event: &str, message: &str| {
            serde_json::json!({
                "event": event,
                "message": message,
                "number": 441,
                "url": "https://github.com/you/Zenith/pull/441",
                "repo": "you/Zenith",
                "badges_before": "CI… 💬1",
                "badges_now": "CI✗ 💬3",
                "session": "work",
                "tab": "Zenith",
                "pane_id": 7,
                "pane_title": "Fix camera timeout",
                "panes": [
                    {"session": "work", "tab": "Zenith", "pane_id": 7, "pane_title": "Fix camera timeout"},
                    {"session": "work", "tab": null, "pane_id": 9, "pane_title": "Review camera"},
                ],
            })
        };
        assert_eq!(
            json,
            vec![
                expected("ci_failed", "PR #441 in Zenith: CI failed"),
                expected("new_comments", "PR #441 in Zenith: new comments, 3 waiting"),
            ]
        );
        // No pane: nobody to tell.
        assert!(change.notices(&[]).is_empty());
    }

    #[test]
    fn an_unknown_tab_and_an_empty_title_are_null() {
        let tag = PaneTag {
            session: "work".into(),
            pane: 7,
            ..Default::default()
        };
        let change = Change {
            pr: zenith_pr(""),
            badges: "💬1".into(),
            end: None,
        };
        let json = serde_json::to_value(&change.notices(&[tag.place(None)])[0]).unwrap();
        assert_eq!(json["tab"], serde_json::Value::Null);
        assert_eq!(json["pane_title"], serde_json::Value::Null);
        assert_eq!(json["message"], "PR #441 in Zenith: new comment, 1 waiting");
    }

    /// The events of one change from `before` to `now` on a PR already checked.
    fn events(before: &str, now: &str) -> Vec<Event> {
        let mut p = pr(441);
        p.badges = before.into();
        p.checked = true;
        Change {
            pr: p,
            badges: now.into(),
            end: None,
        }
        .events()
    }

    #[test]
    fn badge_changes_become_events() {
        use Event::*;
        assert_eq!(events("CI…", "CI✗"), vec![CiFailed]);
        assert_eq!(events("CI✓", "CI✗"), vec![CiFailed]);
        assert_eq!(events("CI…", "CI✓"), vec![CiPassed]);
        assert_eq!(events("CI✗", "CI✓"), vec![CiPassed]);
        assert_eq!(events("CI✓ ✓approved", "CI✓ ✓ready"), vec![Ready]);
        assert_eq!(events("CI…", "CI✓ ✓ready"), vec![CiPassed, Ready]);
        assert_eq!(
            events("CI✓", "CI✓ ✗changes 💬2"),
            vec![ChangesRequested, NewComments]
        );
        assert_eq!(events("CI✓ 💬1", "CI✓ 💬3"), vec![NewComments]);
        assert_eq!(events("CI✓", "CI✓ ⚠conflict"), vec![Conflict]);
        // A PR with no badge yet, but already checked, still sends events.
        assert_eq!(events("", "💬1"), vec![NewComments]);
    }

    #[test]
    fn quiet_changes_send_nothing() {
        // CI starts again after a push.
        assert!(events("CI✓", "CI…").is_empty());
        // CI passes, but it was never seen running or failing.
        assert!(events("", "CI✓").is_empty());
        // Fewer comments, or a badge that goes away.
        assert!(events("CI✓ 💬3", "CI✓ 💬1").is_empty());
        assert!(events("CI✓ ⚠conflict", "CI✓").is_empty());
        assert!(events("CI✓ ✓ready", "CI✓ ✓approved").is_empty());
        // A badge that stays is not new.
        assert!(events("CI✗ ✗changes ⚠conflict", "CI✗ ✗changes ⚠conflict draft").is_empty());
    }

    #[test]
    fn finds_the_notify_hook() {
        let os = |s: &str| Some(std::ffi::OsString::from(s));
        assert_eq!(
            notify_hook_in(os("/cfg"), os("/home/me")),
            Some(PathBuf::from("/cfg/zellij-cockpit/notify"))
        );
        // An empty XDG_CONFIG_HOME counts as unset.
        assert_eq!(
            notify_hook_in(os(""), os("/home/me")),
            Some(PathBuf::from("/home/me/.config/zellij-cockpit/notify"))
        );
        assert_eq!(notify_hook_in(None, None), None);
    }

    #[test]
    fn a_relative_xdg_config_home_counts_as_unset() {
        // The XDG spec: a relative path in XDG_CONFIG_HOME is ignored.
        let os = |s: &str| Some(std::ffi::OsString::from(s));
        assert_eq!(
            config_dir_in(os("cfg"), os("/home/me")),
            Some(PathBuf::from("/home/me/.config/zellij-cockpit"))
        );
        assert_eq!(
            notify_hook_in(os("./cfg"), os("/home/me")),
            Some(PathBuf::from("/home/me/.config/zellij-cockpit/notify"))
        );
    }

    #[test]
    fn merged_and_closed_are_finished() {
        assert!(status(r#"{"state":"MERGED"}"#).finished);
        assert!(status(r#"{"state":"CLOSED"}"#).finished);
        assert!(!status(r#"{"state":"OPEN"}"#).finished);
        assert_eq!(summarize(&serde_json::json!(null), &Known::default()), None);
    }

    /// Is the lock at `path` free, at most 2 seconds after it was dropped?
    /// Other tests start processes, and a new process holds a copy of every
    /// open file, locks included, until it starts its own program. So a lock
    /// can stay held for a moment after this process lets go of it.
    fn frees_up(path: &Path) -> bool {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if Lock::try_acquire(path).unwrap().is_some() {
                return true;
            }
            if std::time::Instant::now() > until {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn a_tag_added_while_the_watcher_stops_is_still_watched() {
        use std::cell::Cell;
        let dir = std::env::temp_dir().join(format!("cockpit-watch-test-{}", std::process::id()));
        create_private_dir(&dir).unwrap();
        let path = dir.join(".watch");
        let tagged = Cell::new(false);
        let ticks = Cell::new(0);
        watch_while(
            &path,
            || {
                if !tagged.get() {
                    // The watcher found no tag and is about to stop. Right
                    // now a hook tags a pane, then tries to start a watcher.
                    // The lock is still held, so it starts none.
                    tagged.set(true);
                    assert!(Lock::try_acquire(&path).unwrap().is_none());
                    return false;
                }
                // The tag goes away after one refresh, like a merged PR.
                ticks.get() == 0
            },
            || {
                // Only the watcher holding the lock may refresh.
                assert!(Lock::try_acquire(&path).unwrap().is_none());
                ticks.set(ticks.get() + 1);
            },
        );
        assert_eq!(ticks.get(), 1, "the new tag was never refreshed");
        // And the watcher let go of the lock when it stopped.
        assert!(frees_up(&path));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn pr_repo() {
        assert_eq!(pr(1).repo(), Some(("o", "r")));
    }

    #[test]
    fn add_skips_duplicates() {
        let mut tag = PaneTag::default();
        assert!(tag.add(pr(1)));
        assert!(!tag.add(pr(1)));
        assert!(tag.add(pr(2)));
        assert_eq!(tag.prs.len(), 2);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("cockpit-pr-test-{}", std::process::id()));
        let path = tag_path(&dir, "a b", 64);
        assert!(path.ends_with("612062__64.json"));
        assert_ne!(path, tag_path(&dir, "a_b", 64));
        create_private_dir(&dir).unwrap();
        let mut tag = PaneTag {
            session: "a b".into(),
            pane: 64,
            base: "t".into(),
            ..Default::default()
        };
        tag.add(pr(3));
        tag.applied = tag.name();
        save(&path, &tag).unwrap();
        assert_eq!(load(&path), Some(tag));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&path), 0o600);
        }
        // Two locks in a row work: the first is released when dropped.
        drop(Lock::acquire(&dir).unwrap());
        drop(Lock::acquire(&dir).unwrap());
        // A held lock cannot be taken again without waiting.
        let watch = dir.join(".watch");
        let held = Lock::try_acquire(&watch).unwrap();
        assert!(held.is_some());
        assert!(Lock::try_acquire(&watch).unwrap().is_none());
        drop(held);
        assert!(frees_up(&watch));
        let _ = fs::remove_dir_all(dir);
    }

    /// What `zellij action dump-layout` printed in the E2E world, cut down.
    const DUMPED: &str = r#"layout {
    cwd "/home/me"
    tab name="cockpit" focus=true hide_floating_panes=true {
        pane size=1 borderless=true {
            plugin location="zellij:tab-bar"
        }
        pane command="/bin/cockpit-tree" name="cockpit-tree" focus=true
    }
    tab name="mossgate-web" hide_floating_panes=true {
        pane split_direction="vertical" {
            pane command="/bin/claude" name="Fix \"camera\"" cwd="code/mossgate-web" {
                args "--resume" "c-1"
                start_suspended true
            }
            pane command="/bin/claude" cwd="code/mossgate-web" {
                start_suspended true
            }
        }
        floating_panes {
            pane command="htop" name="Watch it" x=10 y=5
        }
    }
    new_tab_template {
        pane name="Rewrite the guide"
    }
}
"#;

    #[test]
    fn a_name_set_by_hand_or_by_the_layout_is_a_pane_name() {
        assert_eq!(
            is_pane_name(DUMPED, "mossgate-web", "Fix \"camera\""),
            Some(true)
        );
        assert_eq!(is_pane_name(DUMPED, "cockpit", "cockpit-tree"), Some(true));
        // Floating panes count too.
        assert_eq!(is_pane_name(DUMPED, "mossgate-web", "Watch it"), Some(true));
    }

    #[test]
    fn a_program_title_is_not_a_pane_name() {
        // A pane without `name=` shows its program's title.
        assert_eq!(
            is_pane_name(DUMPED, "mossgate-web", "Rewrite the guide"),
            Some(false)
        );
        // A name in another tab, or in a template, is not this pane's.
        assert_eq!(
            is_pane_name(DUMPED, "mossgate-web", "cockpit-tree"),
            Some(false)
        );
        assert_eq!(is_pane_name(DUMPED, "gone", "Fix \"camera\""), Some(false));
    }

    #[test]
    fn a_layout_that_cannot_be_read_says_so() {
        assert_eq!(is_pane_name("layout {", "t", "x"), None);
        assert_eq!(is_pane_name("", "t", "x"), None);
    }

    #[test]
    fn a_tag_saved_before_named_existed_restores_as_before() {
        let tag: PaneTag = serde_json::from_str(
            r#"{"session":"s","pane":3,"base":"Fix camera","prs":[],"applied":"x"}"#,
        )
        .unwrap();
        assert!(!tag.named);
    }
}
