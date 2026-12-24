//! The session tree: every coding-agent pane, grouped by repo.
//!
//! zellij 0.46 tracks what each pane is doing (`attention` and
//! `program_status` in `zellij action list-panes --json`), and Claude Code
//! reports into it. This module turns that JSON, plus the PR tags of
//! `cockpit-pr`, into a tree. The zellij and git calls live in
//! `src/bin/tree.rs`.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{Datelike, NaiveDate, TimeZone, Weekday};
use serde_json::Value;

use crate::pr::{OpenPr, OpenPrs, PaneTag, Pr};

/// A background task or subagent not updated for this long is stale: its
/// "Working" state outlived the work. Such tasks are left out.
pub const STALE_TASK_MS: u64 = 60 * 60 * 1000;

/// What a pane's program is doing, most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    NeedsYou,
    Failed,
    Done,
    Working,
    /// A state this version does not know, from a newer zellij. It might
    /// need you, so it never folds.
    Unknown,
    Idle,
}

impl Status {
    fn parse(s: &str) -> Status {
        match s {
            "NeedsYou" => Status::NeedsYou,
            "Failed" => Status::Failed,
            "Done" => Status::Done,
            "Working" => Status::Working,
            // No state at all: zellij has nothing to say about the pane.
            "Idle" | "" => Status::Idle,
            _ => Status::Unknown,
        }
    }
}

/// A subagent or background task the pane's program reported.
#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub title: String,
    pub updated_ms: u64,
}

/// One coding-agent pane.
#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub session: String,
    pub id: u32,
    pub tab: String,
    /// The tab's place in its session, from 0. None when zellij does not say.
    pub tab_position: Option<u32>,
    /// The pane's own title, without the PR tag `cockpit-pr` puts in front.
    pub title: String,
    pub cwd: String,
    /// `claude`, `codex`, or the app zellij names.
    pub app: String,
    pub status: Status,
    /// Why: "needs approval: permission prompt", "1 shell still running".
    pub text: String,
    /// When the status last changed, in ms since the epoch. 0 when unknown.
    pub since_ms: u64,
    /// You have not looked at the pane since its status changed.
    pub unseen: bool,
    pub tasks: Vec<Task>,
    pub prs: Vec<Pr>,
    /// What else goes when this pane closes.
    pub closes: Closes,
}

/// What else goes when a pane closes. zellij closes a tab once no tiled pane
/// you can select is left in it, and ends the session with its last tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closes {
    /// Only the pane.
    Pane,
    /// Its tab too, with this many floating panes in it.
    Tab { floating: usize },
    /// Its whole session: it is the last pane of the last tab.
    Session,
}

/// Agent panes of one session, from `list-panes --json`. Other panes (plain
/// shells, plugins) are left out. `tags` are the PR tags of that session.
pub fn panes(session: &str, json: &Value, tags: &[PaneTag], now_ms: u64) -> Vec<Pane> {
    let Some(list) = json.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter(|p| p["is_plugin"].as_bool() != Some(true) && p["exited"].as_bool() != Some(true))
        .filter_map(|p| {
            let id = p["id"].as_u64()? as u32;
            let tag = tags.iter().find(|t| t.session == session && t.pane == id);
            let app = app(p)?;
            let attention = &p["attention"];
            let tasks = p["program_status"]
                .as_array()
                .into_iter()
                .flatten()
                // Entries with an id are subagents and background tasks.
                .filter(|s| s["id"].is_string() && s["state"].as_str() == Some("Working"))
                .filter_map(|s| {
                    let updated_ms = s["updated_ms"].as_u64()?;
                    let title = s["title"].as_str()?.trim();
                    (now_ms.saturating_sub(updated_ms) < STALE_TASK_MS && !title.is_empty()).then(
                        || Task {
                            title: one_line(title),
                            updated_ms,
                        },
                    )
                })
                .collect();
            // The tag still holds while the pane has the name cockpit-pr gave
            // it, or the one before, while cockpit-pr renames it. Renamed by
            // hand, the pane drops the tag, like cockpit-pr does.
            let tag = tag.filter(|t| p["title"].as_str().is_some_and(|title| t.holds(title)));
            let title = match tag {
                Some(t) => t.base.clone(),
                None => p["title"].as_str().unwrap_or("").to_owned(),
            };
            let status = Status::parse(attention["status"].as_str().unwrap_or(""));
            let since_ms = match attention["changed_ms"].as_u64() {
                Some(changed) if changed > 0 => changed,
                // After a session restart, zellij has no time for a pane that
                // has not changed since. An idle agent's own report still
                // says when it went idle.
                _ if status == Status::Idle => idle_since(p).unwrap_or(0),
                _ => 0,
            };
            Some(Pane {
                session: session.to_owned(),
                id,
                tab: p["tab_name"].as_str().unwrap_or("").to_owned(),
                tab_position: p["tab_position"].as_u64().map(|t| t as u32),
                title: one_line(&title),
                cwd: live_cwd(p["pane_cwd"].as_str().unwrap_or(""), |d| {
                    Path::new(d).is_dir()
                }),
                app,
                status,
                text: one_line(attention["text"].as_str().unwrap_or("")),
                since_ms,
                unseen: attention["seen"].as_bool() == Some(false),
                tasks,
                prs: tag.map(|t| t.prs.clone()).unwrap_or_default(),
                closes: closes(list, p),
            })
        })
        .collect()
}

/// The folder of a pane, without the " (deleted)" that Linux adds in
/// `/proc/<pid>/cwd` once the folder of the process is removed. With it, a
/// folder made again at the same path groups under its repo. A folder that
/// exists with that name is kept as is. Only one suffix goes, so a removed
/// folder named "x (deleted)" stays "x (deleted)".
pub fn live_cwd(raw: &str, is_dir: impl Fn(&str) -> bool) -> String {
    match raw.strip_suffix(" (deleted)") {
        Some(live) if !is_dir(raw) => live.to_owned(),
        _ => raw.to_owned(),
    }
}

/// What else goes when the pane `p` of `list` closes. See `Closes`.
fn closes(list: &[Value], p: &Value) -> Closes {
    // Without a tab id, nothing tells the tabs apart: assume the tab stays.
    let Some(tab) = p["tab_id"].as_u64() else {
        return Closes::Pane;
    };
    let is_p = |q: &Value| q["id"] == p["id"] && q["is_plugin"] == p["is_plugin"];
    let others: Vec<&Value> = list
        .iter()
        .filter(|q| q["tab_id"].as_u64() == Some(tab) && !is_p(q))
        .collect();
    // What keeps a tab open, as zellij counts it. A suppressed pane is hidden
    // and not tiled, like the background `zellij:bars` plugin.
    let keeps_tab = |q: &Value| {
        q["is_selectable"].as_bool() != Some(false)
            && q["is_floating"].as_bool() != Some(true)
            && q["is_suppressed"].as_bool() != Some(true)
    };
    if !keeps_tab(p) || others.iter().any(|q| keeps_tab(q)) {
        return Closes::Pane;
    }
    let tabs: std::collections::BTreeSet<u64> =
        list.iter().filter_map(|q| q["tab_id"].as_u64()).collect();
    if tabs.len() == 1 {
        return Closes::Session;
    }
    Closes::Tab {
        floating: others
            .iter()
            .filter(|q| q["is_floating"].as_bool() == Some(true))
            .count(),
    }
}

/// The coding agent in a pane, or None for any other pane. A pane counts when
/// zellij knows its app, or when it runs `claude` or `codex`.
fn app(p: &Value) -> Option<String> {
    let reported = p["program_status"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|s| s["app"].as_str());
    if let Some(app) = reported {
        return Some(app.trim_end_matches("-code").to_owned());
    }
    let program = p["pane_command"].as_str()?.split_whitespace().next()?;
    let name = program.rsplit('/').next()?;
    matches!(name, "claude" | "codex").then(|| name.to_owned())
}

/// When the pane's agent reported that it went idle, from its own entry in
/// `program_status`: the one without an id.
fn idle_since(p: &Value) -> Option<u64> {
    p["program_status"]
        .as_array()?
        .iter()
        .find(|s| !s["id"].is_string())
        .filter(|s| s["state"].as_str() == Some("Idle"))?["updated_ms"]
        .as_u64()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The root a pane's folder groups under, from `git rev-parse` in it:
/// - `common_dir`: `--path-format=absolute --git-common-dir`,
/// - `bare`: `--is-bare-repository`,
/// - `toplevel`: `--show-toplevel`, asked only when needed.
///
/// A checkout and its worktrees share `<checkout>/.git`, so they group under
/// the checkout. A bare repo groups under itself. A submodule or a checkout
/// with its git folder elsewhere keeps its own top level.
pub fn repo_root(
    common_dir: &str,
    bare: bool,
    toplevel: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let common = std::path::Path::new(common_dir.trim());
    if common_dir.trim().is_empty() {
        return None;
    }
    if bare {
        return Some(common.to_string_lossy().into_owned());
    }
    if common.file_name().is_some_and(|n| n == ".git") {
        return common.parent().map(|p| p.to_string_lossy().into_owned());
    }
    toplevel()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
}

/// Panes of one repo.
#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    pub name: String,
    pub path: String,
    pub panes: Vec<Pane>,
    /// What the status file says about this repo, shown on its row.
    pub board: Option<crate::status::Note>,
}

impl Repo {
    /// The most urgent status of its panes.
    pub fn status(&self) -> Status {
        self.panes
            .iter()
            .map(|p| p.status)
            .min()
            .unwrap_or(Status::Idle)
    }
}

/// Group panes by repo. `repo_of` maps a pane's folder to its repo root (the
/// main checkout for a worktree), or None outside a git repo: then the folder
/// itself is the group. Repos that need you come first, then by name; inside
/// a repo, panes that need you come first, then by tab.
pub fn group(panes: Vec<Pane>, mut repo_of: impl FnMut(&str) -> Option<String>) -> Vec<Repo> {
    let mut by_path: BTreeMap<String, Vec<Pane>> = BTreeMap::new();
    for pane in panes {
        let path = repo_of(&pane.cwd).unwrap_or_else(|| pane.cwd.clone());
        by_path.entry(path).or_default().push(pane);
    }
    let mut repos: Vec<Repo> = by_path
        .into_iter()
        .map(|(path, mut panes)| {
            panes.sort_by(|a, b| (a.status, &a.tab, a.id).cmp(&(b.status, &b.tab, b.id)));
            let name = path
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|n| !n.is_empty())
                .unwrap_or(&path)
                .to_owned();
            Repo {
                name,
                path,
                panes,
                board: None,
            }
        })
        .collect();
    repos.sort_by(|a, b| {
        (a.status(), a.name.to_lowercase()).cmp(&(b.status(), b.name.to_lowercase()))
    });
    repos
}

/// An idle pane folds once it has been idle for more than this, weekend
/// time not counted.
pub const FOLD_AFTER_MS: u64 = 24 * 60 * 60 * 1000;

/// The tree: the repos on top, the panes folded away under them, and the
/// open PRs without a pane at the bottom.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tree {
    pub repos: Vec<Repo>,
    /// Panes idle for more than a day, grouped by repo too.
    pub folded: Vec<Repo>,
    /// Your open PRs that no pane in the tree shows.
    pub paneless: Paneless,
}

/// A PR with no change for more than this folds in the group of open PRs
/// without a pane. Real time: weekends count.
pub const PR_FOLD_AFTER_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// When the list of open PRs is older than this, the group row says when it
/// was checked.
pub const OPEN_PRS_OLD_MS: u64 = 5 * 60 * 1000;

/// Your open PRs that no pane in the tree shows, from the list
/// `cockpit-pr refresh` saves. See `add_open_prs`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Paneless {
    /// Changed in the last 30 days, in the order the tree shows them.
    pub prs: Vec<OpenPr>,
    /// No change for more than 30 days: they fold behind one row.
    pub folded: Vec<OpenPr>,
    /// When the list was asked for, in ms since the epoch.
    pub checked_ms: u64,
    /// How many open PRs GitHub could not fit in the list.
    pub left_out: u64,
}

impl Paneless {
    pub fn is_empty(&self) -> bool {
        self.prs.is_empty() && self.folded.is_empty()
    }

    /// Every PR of the group, folded or not.
    pub fn all(&self) -> impl Iterator<Item = &OpenPr> {
        self.prs.iter().chain(&self.folded)
    }
}

/// Put the open PRs of `list` that no pane shows into the tree's group of
/// open PRs without a pane. A PR shows under its pane only. A PR with no
/// change for more than 30 days folds. A list never answered adds nothing.
/// The PRs go by repo name, ignoring case, and in a repo the last changed
/// first: the order the tree shows them in.
pub fn add_open_prs(tree: &mut Tree, list: &OpenPrs, now_ms: u64) {
    if list.checked_ms == 0 {
        return;
    }
    let shown: Vec<String> = tree
        .panes()
        .flat_map(|(_, p)| p.prs.iter().map(|pr| pr.url.to_lowercase()))
        .collect();
    let (folded, prs): (Vec<OpenPr>, Vec<OpenPr>) = list
        .prs
        .iter()
        .filter(|p| !shown.contains(&p.pr.url.to_lowercase()))
        .cloned()
        .partition(|p| now_ms.saturating_sub(p.updated_ms) > PR_FOLD_AFTER_MS);
    // The order the tree shows them in, so `O` and `--json` follow it too.
    let order = |a: &OpenPr, b: &OpenPr| {
        (a.repo.to_lowercase(), std::cmp::Reverse(a.updated_ms))
            .cmp(&(b.repo.to_lowercase(), std::cmp::Reverse(b.updated_ms)))
    };
    let (mut prs, mut folded) = (prs, folded);
    prs.sort_by(order);
    folded.sort_by(order);
    // The PRs the list could not hold, less the ones a pane shows: those
    // are open too, and they are not without a pane.
    let tagged_outside = shown
        .iter()
        .filter(|url| !list.prs.iter().any(|p| p.pr.url.eq_ignore_ascii_case(url)))
        .collect::<std::collections::HashSet<_>>()
        .len() as u64;
    tree.paneless = Paneless {
        prs,
        folded,
        checked_ms: list.checked_ms,
        left_out: list
            .total
            .saturating_sub(list.prs.len() as u64)
            .saturating_sub(tagged_outside),
    };
}

impl Tree {
    /// Every pane, folded or not.
    pub fn panes(&self) -> impl Iterator<Item = (&Repo, &Pane)> {
        self.repos
            .iter()
            .chain(&self.folded)
            .flat_map(|r| r.panes.iter().map(move |p| (r, p)))
    }
}

/// Move the panes that `folds` away from their repos. A repo left with no
/// pane goes away. The repos keep their order: only idle panes leave, so no
/// repo changes its status.
pub fn fold<Tz: TimeZone>(repos: Vec<Repo>, now_ms: u64, tz: &Tz) -> Tree {
    let mut tree = Tree::default();
    for mut repo in repos {
        let (folded, kept): (Vec<Pane>, Vec<Pane>) = std::mem::take(&mut repo.panes)
            .into_iter()
            .partition(|p| folds(p, now_ms, tz));
        if !folded.is_empty() {
            tree.folded.push(Repo {
                panes: folded,
                ..repo.clone()
            });
        }
        if !kept.is_empty() {
            tree.repos.push(Repo {
                panes: kept,
                ..repo
            });
        }
    }
    tree.folded.sort_by_key(|r| r.name.to_lowercase());
    tree
}

/// A pane folds when it is idle, and has been for more than a day of
/// weekdays. Any other state stays in view, however old. So does a pane
/// with a running subagent or background task.
pub fn folds<Tz: TimeZone>(pane: &Pane, now_ms: u64, tz: &Tz) -> bool {
    pane.status == Status::Idle
        && pane.tasks.is_empty()
        && pane.since_ms > 0
        && weekday_ms(tz, pane.since_ms, now_ms) > FOLD_AFTER_MS
}

/// The time between `from_ms` and `to_ms` that falls on a Monday to Friday
/// in `tz`. Saturday and Sunday do not count. It counts real elapsed time:
/// a weekday with a DST change counts 23 or 25 hours.
pub fn weekday_ms<Tz: TimeZone>(tz: &Tz, from_ms: u64, to_ms: u64) -> u64 {
    let mut at = from_ms;
    let mut total = 0;
    while at < to_ms {
        let Some(day) = tz
            .timestamp_millis_opt(at as i64)
            .single()
            .map(|t| t.date_naive())
        else {
            break;
        };
        // The next local midnight. Never step by a fixed 24 hours: a DST day
        // is shorter or longer. Always move forward, whatever the zone says.
        let next = day
            .succ_opt()
            .and_then(|d| day_start(tz, d))
            .filter(|&n| n > at)
            .map_or(to_ms, |n| n.min(to_ms));
        if !matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
            total += next - at;
        }
        at = next;
    }
    total
}

/// When `day` starts in `tz`, in ms since the epoch.
fn day_start<Tz: TimeZone>(tz: &Tz, day: NaiveDate) -> Option<u64> {
    let midnight = day.and_hms_opt(0, 0, 0)?;
    if let Some(start) = tz.from_local_datetime(&midnight).earliest() {
        return u64::try_from(start.timestamp_millis()).ok();
    }
    // The clocks jump over midnight, or over the whole day. Then the day
    // starts at the first instant whose local time is past midnight. A UTC
    // offset is less than a day, so that instant lies within two days of
    // midnight read as UTC. Search for it, to the ms.
    const TWO_DAYS: i64 = 2 * 24 * 60 * 60 * 1000;
    let wall = midnight.and_utc().timestamp_millis();
    let past = |ms: i64| {
        tz.timestamp_millis_opt(ms)
            .single()
            .is_some_and(|t| t.naive_local() >= midnight)
    };
    let (mut low, mut high) = (wall - TWO_DAYS, wall + TWO_DAYS);
    while low < high {
        let mid = low + (high - low) / 2;
        if past(mid) {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    u64::try_from(low).ok()
}

/// "12s", "4m", "3h", "2d".
pub fn ago(now_ms: u64, then_ms: u64) -> String {
    let s = now_ms.saturating_sub(then_ms) / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

/// `path` as the tree shows it: a folder under your home starts with `~`.
/// The JSON keeps the full path.
pub fn shown_path(path: &str) -> String {
    tilde(path, std::env::var("HOME").ok().as_deref())
}

/// `path` with the folder `home` written `~`. Only a whole folder counts:
/// `/home/me2` is not under `/home/me`.
pub fn tilde(path: &str, home: Option<&str>) -> String {
    let Some(home) = home.map(|h| h.trim_end_matches('/')) else {
        return path.to_string();
    };
    if home.is_empty() {
        return path.to_string();
    }
    match path.strip_prefix(home) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// How a piece of text is drawn. The print mode and the TUI map these to
/// their own colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Bold,
    Dim,
    Red,
    RedBold,
    Green,
    Yellow,
    Cyan,
    Magenta,
    MagentaBold,
}

/// A piece of text in one tone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub tone: Tone,
    /// The URL a click on the text opens. Only ever a `link::safe_url`.
    pub link: Option<String>,
}

/// A span of `text`, without control characters. Titles and status texts
/// come from the programs in the panes: an escape sequence in them must not
/// reach the terminal, where it could redraw the tree or change the terminal.
fn span(text: impl Into<String>, tone: Tone) -> Span {
    let text: String = text.into();
    Span {
        text: crate::preview::printable(&text),
        tone,
        link: None,
    }
}

/// What a row leads to when you pick it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The pane, as its session and pane id. None on the row of an open
    /// PR without a pane.
    pub pane: Option<(String, u32)>,
    /// A PR row: the PR's page.
    pub url: Option<String>,
}

/// One line of the tree. Only rows with a target can be selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub spans: Vec<Span>,
    pub target: Option<Target>,
}

impl Row {
    /// The text without tones, as a user reads it.
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

/// The whole tree as rows. `show_folded` lists the folded panes and the
/// folded PRs under their rows. `many_sessions` adds the session name to
/// each pane, which only matters when there is more than one.
pub fn rows(tree: &Tree, show_folded: bool, many_sessions: bool, now_ms: u64) -> Vec<Row> {
    rows_of(tree, show_folded, many_sessions, now_ms, true)
}

/// `rows`. `say_empty`: with no pane at all, say that no agent runs.
fn rows_of(
    tree: &Tree,
    show_folded: bool,
    many_sessions: bool,
    now_ms: u64,
    say_empty: bool,
) -> Vec<Row> {
    let mut out = vec![head(tree)];
    let group_row = !tree.paneless.is_empty();
    if say_empty && tree.panes().next().is_none() {
        out.push(Row {
            spans: vec![
                span(guides(!group_row).0, Tone::Plain),
                span(" ", Tone::Plain),
                span("no coding agent is running in zellij", Tone::Dim),
            ],
            target: None,
        });
    }

    let fold_row = !tree.folded.is_empty();
    for (r, repo) in tree.repos.iter().enumerate() {
        let last = r + 1 == tree.repos.len() && !fold_row && !group_row;
        repo_rows(&mut out, repo, "", last, many_sessions, now_ms);
    }
    if fold_row {
        let count: usize = tree.folded.iter().map(|r| r.panes.len()).sum();
        let arrow = if show_folded { "▾" } else { "▸" };
        let (branch, stem) = guides(!group_row);
        out.push(Row {
            spans: vec![
                span(format!("{branch} "), Tone::Plain),
                span(
                    format!("{arrow} {count} idle for more than a day"),
                    Tone::Dim,
                ),
            ],
            target: None,
        });
        if show_folded {
            for (r, repo) in tree.folded.iter().enumerate() {
                let last = r + 1 == tree.folded.len();
                repo_rows(&mut out, repo, stem, last, many_sessions, now_ms);
            }
        }
    }
    if group_row {
        paneless_rows(&mut out, &tree.paneless, show_folded, now_ms);
    }
    out
}

/// The group of open PRs without a pane, the last item of the tree:
///
/// ```text
/// └─ 3 open PRs without a pane · checked 12m ago
///    ├─ owner/api
///    │  └─ PR #481 CI…  Change the clock only when idle
///    └─ ▸ 2 with no change for 30 days
/// ```
fn paneless_rows(out: &mut Vec<Row>, group: &Paneless, show_folded: bool, now_ms: u64) {
    let count = (group.prs.len() + group.folded.len()) as u64;
    let all = count + group.left_out;
    // The noun goes with the number just before it.
    let prs = if all == 1 { "PR" } else { "PRs" };
    let says = if group.left_out > 0 {
        format!("{count} of {all} open {prs} without a pane")
    } else {
        format!("{count} open {prs} without a pane")
    };
    let mut spans = vec![span("└─ ", Tone::Plain), span(says, Tone::Bold)];
    if now_ms.saturating_sub(group.checked_ms) > OPEN_PRS_OLD_MS {
        spans.push(span(
            format!(" · checked {} ago", ago(now_ms, group.checked_ms)),
            Tone::Dim,
        ));
    }
    out.push(Row {
        spans,
        target: None,
    });
    let fold_row = !group.folded.is_empty();
    pr_repo_rows(out, &group.prs, "   ", !fold_row);
    if fold_row {
        let arrow = if show_folded { "▾" } else { "▸" };
        out.push(Row {
            spans: vec![
                span("   └─ ", Tone::Plain),
                span(
                    format!("{arrow} {} with no change for 30 days", group.folded.len()),
                    Tone::Dim,
                ),
            ],
            target: None,
        });
        if show_folded {
            pr_repo_rows(out, &group.folded, "      ", true);
        }
    }
}

/// Open PRs grouped by their GitHub repo, the repos by name. Each repo
/// keeps the PRs in the order of `prs`, the last changed first. `last`: nothing
/// comes after them under the same row.
fn pr_repo_rows(out: &mut Vec<Row>, prs: &[OpenPr], lead: &str, last: bool) {
    let mut repos: Vec<&str> = Vec::new();
    for p in prs {
        if !repos.contains(&p.repo.as_str()) {
            repos.push(&p.repo);
        }
    }
    repos.sort_by_key(|r| r.to_lowercase());
    for (r, repo) in repos.iter().enumerate() {
        let (branch, stem) = guides(last && r + 1 == repos.len());
        out.push(Row {
            spans: vec![
                span(format!("{lead}{branch} "), Tone::Plain),
                span(*repo, Tone::Bold),
            ],
            target: None,
        });
        let mine: Vec<&OpenPr> = prs.iter().filter(|p| p.repo == *repo).collect();
        for (i, open) in mine.iter().enumerate() {
            let (branch, _) = guides(i + 1 == mine.len());
            out.push(Row {
                spans: open_pr_spans(&format!("{lead}{stem}{branch} "), open),
                target: Some(Target {
                    pane: None,
                    url: Some(open.pr.url.clone()),
                }),
            });
        }
    }
}

/// "PR #481 CI…  Change the clock only when idle". Like `pr_spans`, with
/// the title in place of the URL.
fn open_pr_spans(indent: &str, open: &OpenPr) -> Vec<Span> {
    let mut spans = pr_spans(indent, &open.pr);
    spans.truncate(spans.len() - 1);
    spans.push(span(shorten(&open.title, TASK_TITLE_CHARS), Tone::Plain));
    spans
}

/// "work  9 agents · 1 needs you".
fn head(tree: &Tree) -> Row {
    let (count, needs) = tree.panes().fold((0, 0), |(count, needs), (_, p)| {
        (count + 1, needs + usize::from(p.status == Status::NeedsYou))
    });
    let agents = if count == 1 { "agent" } else { "agents" };
    let mut spans = vec![
        span("work", Tone::Bold),
        span(format!("  {count} {agents}"), Tone::Plain),
    ];
    if needs > 0 {
        let verb = if needs == 1 { "needs" } else { "need" };
        spans.push(span(" · ", Tone::Plain));
        spans.push(span(format!("{needs} {verb} you"), Tone::RedBold));
    }
    Row {
        spans,
        target: None,
    }
}

/// The pane holds `query`, ignoring case, in its repo name or folder, its
/// session, tab, title or agent, or one of its PRs: `#441`, `441` or the
/// PR's URL. `session/tab` matches too, as the tree shows it with many
/// sessions. The query is trimmed. An empty one matches every pane.
pub fn matches(repo: &Repo, pane: &Pane, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    let mut fields = [
        &repo.name,
        &repo.path,
        &pane.cwd,
        &pane.session,
        &pane.tab,
        &pane.title,
        &pane.app,
    ]
    .into_iter()
    .cloned()
    .chain([format!("{}/{}", pane.session, pane.tab)])
    .chain(
        pane.prs
            .iter()
            .flat_map(|pr| [format!("#{}", pr.number), pr.url.clone()]),
    );
    fields.any(|field| field.to_lowercase().contains(&query))
}

/// The tree with only the panes and the open PRs without a pane that match
/// `query`, folded or not. A repo left with no pane goes away.
pub fn filter(tree: &Tree, query: &str) -> Tree {
    let keep = |repos: &[Repo]| -> Vec<Repo> {
        repos
            .iter()
            .map(|repo| Repo {
                panes: repo
                    .panes
                    .iter()
                    .filter(|p| matches(repo, p, query))
                    .cloned()
                    .collect(),
                ..repo.clone()
            })
            .filter(|repo| !repo.panes.is_empty())
            .collect()
    };
    let keep_prs = |prs: &[OpenPr]| -> Vec<OpenPr> {
        prs.iter()
            .filter(|p| matches_open(p, query))
            .cloned()
            .collect()
    };
    Tree {
        repos: keep(&tree.repos),
        folded: keep(&tree.folded),
        paneless: Paneless {
            prs: keep_prs(&tree.paneless.prs),
            folded: keep_prs(&tree.paneless.folded),
            checked_ms: tree.paneless.checked_ms,
            // "1 of 14" would count PRs the filter hides.
            left_out: if query.trim().is_empty() {
                tree.paneless.left_out
            } else {
                0
            },
        },
    }
}

/// The open PR holds `query`, ignoring case, in its number (`#481` or
/// `481`), repo, title or URL. An empty query matches every PR.
pub fn matches_open(open: &OpenPr, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    [
        format!("#{}", open.pr.number),
        open.repo.clone(),
        open.title.clone(),
        open.pr.url.clone(),
    ]
    .iter()
    .any(|field| field.to_lowercase().contains(&query))
}

/// Like `rows`, with only the panes that match `query`. Matching folded panes
/// show under their row. The head still counts every pane, so a filter never
/// hides that a pane needs you. An empty query filters nothing.
pub fn rows_matching(
    tree: &Tree,
    query: &str,
    show_folded: bool,
    many_sessions: bool,
    now_ms: u64,
) -> Vec<Row> {
    if query.trim().is_empty() {
        return rows(tree, show_folded, many_sessions, now_ms);
    }
    let found = filter(tree, query);
    if found.panes().next().is_none() && found.paneless.is_empty() {
        return vec![
            head(tree),
            Row {
                spans: vec![
                    span("└─ ", Tone::Plain),
                    span(format!("no pane matches \"{}\"", query.trim()), Tone::Dim),
                ],
                target: None,
            },
        ];
    }
    let mut out = rows_of(&found, true, many_sessions, now_ms, false);
    out[0] = head(tree);
    out
}

/// The rows of one repo and its panes. `lead` goes in front of each row: it
/// is the stem of what the repo hangs from.
fn repo_rows(
    out: &mut Vec<Row>,
    repo: &Repo,
    lead: &str,
    last: bool,
    many_sessions: bool,
    now_ms: u64,
) {
    let (branch, stem) = guides(last);
    let stem = format!("{lead}{stem}");
    out.push(Row {
        spans: vec![
            span(format!("{lead}{branch} "), Tone::Plain),
            span(&repo.name, Tone::Bold),
            span("  ", Tone::Plain),
            span(shown_path(&repo.path), Tone::Dim),
        ],
        target: None,
    });
    if let Some(note) = &repo.board {
        let row = out.last_mut().expect("the repo row was just pushed");
        row.spans.extend(board_spans(note));
    }
    for (i, pane) in repo.panes.iter().enumerate() {
        let (branch, inner) = guides(i + 1 == repo.panes.len());
        let place = if many_sessions {
            format!("{}/{}", pane.session, pane.tab)
        } else {
            pane.tab.clone()
        };
        let (icon, icon_tone) = icon(pane.status);
        let target = |url: Option<String>| {
            Some(Target {
                pane: Some((pane.session.clone(), pane.id)),
                url,
            })
        };
        out.push(Row {
            spans: vec![
                span(format!("{stem}{branch} "), Tone::Plain),
                span(icon, icon_tone),
                span(" ", Tone::Plain),
                span(place, Tone::Cyan),
                span("  ", Tone::Plain),
                span(&pane.title, Tone::Plain),
            ],
            target: target(None),
        });
        let indent = format!("{stem}{inner}   ");
        let mut state = vec![span(&indent, Tone::Plain)];
        state.extend(state_spans(pane, now_ms));
        out.push(Row {
            spans: state,
            target: None,
        });
        // The task on the state line does not show again below.
        let on_state = shell_task(pane).map(|(task, _)| task);
        for (i, task) in pane.tasks.iter().enumerate() {
            if Some(i) == on_state {
                continue;
            }
            out.push(Row {
                spans: vec![
                    span(&indent, Tone::Plain),
                    span("↳ ", Tone::Dim),
                    span(shorten(&task.title, TASK_TITLE_CHARS), Tone::Plain),
                    span("  ", Tone::Plain),
                    span(ago(now_ms, task.updated_ms), Tone::Dim),
                ],
                target: None,
            });
        }
        for pr in &pane.prs {
            out.push(Row {
                spans: pr_spans(&indent, pr),
                target: target(Some(pr.url.clone())),
            });
        }
    }
}

/// "PR #453 CI✓ ✓ready  https://...". `PR #453` and the URL both open the
/// PR when clicked. `✓ready` is green, so a PR you can merge stands out.
fn pr_spans(indent: &str, pr: &Pr) -> Vec<Span> {
    let link = crate::link::safe_url(&pr.url).map(str::to_owned);
    let linked = |text: String, tone| Span {
        link: link.clone(),
        ..span(text, tone)
    };
    let mut spans = vec![
        span(indent, Tone::Plain),
        linked("PR ".to_owned(), Tone::Magenta),
        linked(format!("#{}", pr.number), Tone::MagentaBold),
    ];
    for badge in pr.badges.split_whitespace() {
        spans.push(span(" ", Tone::Plain));
        let tone = if badge == crate::pr::READY {
            Tone::Green
        } else {
            Tone::Plain
        };
        spans.push(span(badge, tone));
    }
    spans.push(span("  ", Tone::Plain));
    spans.push(linked(pr.url.clone(), Tone::Dim));
    spans
}

/// A PR that is ready to merge, as `O` and `--open-ready` open it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyPr {
    pub number: u64,
    pub url: String,
    /// The repo of the pane the PR belongs to. For a PR without a pane, the
    /// name of its GitHub repo.
    pub repo: String,
    /// The PR's row.
    pub target: Target,
}

/// Every PR ready to merge, in the order the tree shows them, the folded
/// panes after the others, and the open PRs without a pane last, folded or
/// not. A PR tagged on two panes counts once.
pub fn ready_prs(tree: &Tree) -> Vec<ReadyPr> {
    let mut out: Vec<ReadyPr> = Vec::new();
    for (repo, pane) in tree.panes() {
        for pr in pane.prs.iter().filter(|pr| pr.ready()) {
            if out.iter().any(|r| r.url == pr.url) {
                continue;
            }
            out.push(ReadyPr {
                number: pr.number,
                url: pr.url.clone(),
                repo: repo.name.clone(),
                target: Target {
                    pane: Some((pane.session.clone(), pane.id)),
                    url: Some(pr.url.clone()),
                },
            });
        }
    }
    for open in tree.paneless.all().filter(|p| p.pr.ready()) {
        if out.iter().any(|r| r.url.eq_ignore_ascii_case(&open.pr.url)) {
            continue;
        }
        out.push(ReadyPr {
            number: open.pr.number,
            url: open.pr.url.clone(),
            repo: short_repo(&open.repo).to_owned(),
            target: Target {
                pane: None,
                url: Some(open.pr.url.clone()),
            },
        });
    }
    out
}

/// `name` for `owner/name`.
fn short_repo(repo: &str) -> &str {
    repo.rsplit('/').next().unwrap_or(repo)
}

/// Which of `ready` to open after the one at `last`: the next one, and the
/// first again after the last one. The first one when `last` is gone from
/// the list, or None. The list can change between two calls, so `last` is
/// a URL, not a place in the list.
pub fn next_ready(ready: &[ReadyPr], last: Option<&str>) -> Option<usize> {
    if ready.is_empty() {
        return None;
    }
    let after = last.and_then(|url| ready.iter().position(|r| r.url == url));
    Some(after.map_or(0, |at| (at + 1) % ready.len()))
}

/// The tree with only the panes that have a PR ready to merge, and only
/// those PRs on them, and the ready PRs without a pane. Folded panes and
/// folded PRs come back in view: a ready PR is worth seeing, however old.
pub fn only_ready(tree: &Tree) -> Tree {
    let mut repos: Vec<Repo> = Vec::new();
    for (repo, pane) in tree.panes() {
        let prs: Vec<Pr> = pane.prs.iter().filter(|pr| pr.ready()).cloned().collect();
        if prs.is_empty() {
            continue;
        }
        let pane = Pane {
            prs,
            ..pane.clone()
        };
        match repos.iter_mut().find(|r| r.path == repo.path) {
            Some(r) => r.panes.push(pane),
            None => repos.push(Repo {
                panes: vec![pane],
                ..repo.clone()
            }),
        }
    }
    Tree {
        repos,
        folded: Vec::new(),
        paneless: Paneless {
            prs: tree
                .paneless
                .all()
                .filter(|p| p.pr.ready())
                .cloned()
                .collect(),
            folded: Vec::new(),
            checked_ms: tree.paneless.checked_ms,
            // Only ready PRs show, so "1 of 63" would count other PRs.
            left_out: 0,
        },
    }
}

/// Like `rows_matching`, with only the panes that have a PR ready to merge.
/// The head still counts every pane.
pub fn rows_ready(tree: &Tree, query: &str, many_sessions: bool, now_ms: u64) -> Vec<Row> {
    let ready = filter(&only_ready(tree), query);
    if ready.panes().next().is_none() && ready.paneless.is_empty() {
        let says = if query.trim().is_empty() {
            "no PR is ready to merge".to_owned()
        } else {
            format!("no ready PR matches \"{}\"", query.trim())
        };
        return vec![
            head(tree),
            Row {
                spans: vec![span("└─ ", Tone::Plain), span(says, Tone::Dim)],
                target: None,
            },
        ];
    }
    let mut out = rows_of(&ready, true, many_sessions, now_ms, false);
    out[0] = head(tree);
    out
}

/// Task titles can be whole shell commands. Past this, they are cut.
const TASK_TITLE_CHARS: usize = 72;

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// The status file's text on a repo row: yellow, or dim with its age when
/// the data is old. The text links to the repo's board page, like a PR
/// number links to the PR.
fn board_spans(note: &crate::status::Note) -> Vec<Span> {
    if note.text.is_empty() {
        return Vec::new();
    }
    let tone = if note.old.is_some() {
        Tone::Dim
    } else {
        Tone::Yellow
    };
    let mut spans = vec![
        span("  ", Tone::Plain),
        Span {
            link: note.url.clone(),
            ..span(&note.text, tone)
        },
    ];
    if let Some(old) = &note.old {
        spans.push(span(format!("  {old}"), Tone::Dim));
    }
    spans
}

/// Put the status file's text on each repo, folded or not.
pub fn add_board(tree: &mut Tree, note: impl Fn(&str) -> Option<crate::status::Note>) {
    for repo in tree.repos.iter_mut().chain(tree.folded.iter_mut()) {
        repo.board = note(&repo.path);
    }
}

/// The branch for an item, and the stem its children hang from.
fn guides(last: bool) -> (&'static str, &'static str) {
    if last {
        ("└─", "   ")
    } else {
        ("├─", "│  ")
    }
}

fn icon(status: Status) -> (&'static str, Tone) {
    match status {
        Status::NeedsYou => ("●", Tone::RedBold),
        Status::Failed => ("✗", Tone::Red),
        Status::Done => ("✓", Tone::Green),
        Status::Working => ("◐", Tone::Yellow),
        Status::Unknown => ("?", Tone::Dim),
        Status::Idle => ("·", Tone::Dim),
    }
}

/// While Claude waits on background shells, zellij's text is only "1 shell
/// still running" or "N shells still running". The task that then goes on
/// the state line: the newest live one, and how many more shells run.
/// None when the pane is not working, the text says something else, or no
/// live task is known. A done pane keeps its text: a title there would read
/// as if the task had finished.
fn shell_task(pane: &Pane) -> Option<(usize, usize)> {
    if pane.status != Status::Working {
        return None;
    }
    let count = pane
        .text
        .strip_suffix(" shell still running")
        .or_else(|| pane.text.strip_suffix(" shells still running"))?;
    let count: usize = count.parse().ok()?;
    let newest = (0..pane.tasks.len()).max_by_key(|&i| pane.tasks[i].updated_ms)?;
    Some((newest, count.saturating_sub(1)))
}

/// "needs you: permission prompt · 12m  claude".
fn state_spans(pane: &Pane, now_ms: u64) -> Vec<Span> {
    let (word, tone) = match pane.status {
        Status::NeedsYou => ("needs you", Tone::RedBold),
        Status::Failed => ("failed", Tone::Red),
        Status::Done if pane.unseen => ("done, not seen yet", Tone::Green),
        Status::Done => ("done", Tone::Green),
        Status::Working => ("working", Tone::Yellow),
        Status::Unknown => ("unknown state", Tone::Dim),
        Status::Idle => ("idle", Tone::Dim),
    };
    let mut spans = vec![span(word, tone)];
    // zellij puts a label in front of the agent's message. Drop the labels
    // that only repeat the state. "has a question" and "needs login" say
    // more, so they stay.
    let text = ["needs approval: ", "needs you: ", "done: ", "failed: "]
        .iter()
        .find_map(|label| pane.text.strip_prefix(label))
        .unwrap_or(&pane.text);
    // zellij's text is often just the state again: "working", "done".
    let says_more = !text.is_empty() && !["working", "done", "failed", "idle"].contains(&text);
    if let Some((task, more)) = shell_task(pane) {
        let title = shorten(&pane.tasks[task].title, TASK_TITLE_CHARS);
        let more = if more > 0 {
            format!(" (+{more})")
        } else {
            String::new()
        };
        spans.push(span(format!(": {title}{more}"), Tone::Plain));
    } else if says_more {
        spans.push(span(format!(": {text}"), Tone::Plain));
    }
    if pane.since_ms > 0 {
        spans.push(span(" · ", Tone::Plain));
        spans.push(span(ago(now_ms, pane.since_ms), Tone::Dim));
    }
    spans.push(span("  ", Tone::Plain));
    spans.push(span(&pane.app, Tone::Dim));
    spans
}

/// The selectable row after (`forward`) or before `from`, or the first or
/// last one when nothing is selected. Stays put at either end.
pub fn step(rows: &[Row], from: Option<usize>, forward: bool) -> Option<usize> {
    let selectable = |i: &usize| rows[*i].target.is_some();
    match (from, forward) {
        (None, true) => (0..rows.len()).find(selectable),
        (None, false) => (0..rows.len()).rev().find(selectable),
        (Some(at), true) => (at + 1..rows.len()).find(selectable).or(Some(at)),
        (Some(at), false) => (0..at).rev().find(selectable).or(Some(at)),
    }
}

/// The first row to show in a window `height` rows tall, from the one shown
/// now. The selected row stays in view, with the lines under it up to the
/// next selectable row: its state line, its tasks. Under the last
/// selectable row, that is every row left, so the fold row shows too.
pub fn offset(rows: &[Row], selected: Option<usize>, offset: usize, height: usize) -> usize {
    // No empty space at the bottom while rows hide above.
    let mut offset = offset.min(rows.len().saturating_sub(height));
    let Some(at) = selected.filter(|&at| at < rows.len()) else {
        return offset;
    };
    let end = (at + 1..rows.len())
        .find(|&i| rows[i].target.is_some())
        .unwrap_or(rows.len());
    if end > offset + height {
        offset = end - height;
    }
    // On the first selectable row, show the top of the tree above it too.
    let first = if rows[..at].iter().any(|r| r.target.is_some()) {
        at
    } else {
        0
    };
    // The selected row itself wins over the lines around it.
    offset.min(first).max((at + 1).saturating_sub(height))
}

/// After the rows change, keep the same target selected if it is still
/// there. Otherwise select the first row that needs you, then the first
/// selectable row.
pub fn reselect(rows: &[Row], previous: Option<&Target>) -> Option<usize> {
    if let Some(previous) = previous
        && let Some(at) = rows
            .iter()
            .position(|r| r.target.as_ref() == Some(previous))
    {
        return Some(at);
    }
    rows.iter()
        .position(|r| r.target.is_some() && r.spans.iter().any(|s| s.text == "●"))
        .or_else(|| step(rows, None, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_796_166_433_558;

    #[test]
    fn tilde_writes_the_home_folder_as_a_tilde() {
        let home = Some("/home/me");
        assert_eq!(tilde("/home/me/code/shop", home), "~/code/shop");
        assert_eq!(tilde("/home/me", home), "~");
        assert_eq!(tilde("/home/me/code", Some("/home/me/")), "~/code");
        // Only a whole folder counts.
        assert_eq!(tilde("/home/me2/code", home), "/home/me2/code");
        assert_eq!(tilde("/srv/code", home), "/srv/code");
        assert_eq!(tilde("/home/me/code", None), "/home/me/code");
        assert_eq!(tilde("/home/me/code", Some("")), "/home/me/code");
        assert_eq!(tilde("/home/me/code", Some("/")), "/home/me/code");
    }

    #[test]
    fn live_cwd_drops_the_deleted_suffix() {
        assert_eq!(
            live_cwd("/w/plan-board (deleted)", |_| false),
            "/w/plan-board"
        );
        assert_eq!(live_cwd("/w/plan-board", |_| false), "/w/plan-board");
        // A real folder with that name is kept.
        assert_eq!(
            live_cwd("/w/x (deleted)", |p| p == "/w/x (deleted)"),
            "/w/x (deleted)"
        );
        // That folder, removed: only one suffix goes.
        assert_eq!(
            live_cwd("/w/x (deleted) (deleted)", |_| false),
            "/w/x (deleted)"
        );
    }

    #[test]
    fn a_removed_folder_groups_with_its_repo() {
        let list = json!([
            pane_json(3, "/w/plan-board", "Idle", ""),
            pane_json(4, "/w/plan-board (deleted)", "Idle", ""),
        ]);
        let repos = group(panes("s", &list, &[], NOW), |cwd| Some(cwd.to_owned()));
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].name, "plan-board");
        let ids: Vec<u32> = repos[0].panes.iter().map(|p| p.id).collect();
        assert_eq!(ids, [3, 4]);
    }

    fn pane_json(id: u32, cwd: &str, status: &str, text: &str) -> Value {
        json!({
            "id": id, "is_plugin": false, "exited": false,
            "title": format!("title {id}"), "tab_name": format!("tab {id}"),
            "pane_cwd": cwd, "pane_command": "/home/me/.local/bin/claude --resume",
            "attention": {"status": status, "text": text, "changed_ms": NOW - 120_000, "seen": false},
            "program_status": [{"state": status, "app": "claude-code", "updated_ms": NOW}]
        })
    }

    #[test]
    fn keeps_only_agent_panes() {
        let shell = json!({"id": 9, "is_plugin": false, "pane_command": "/bin/zsh",
                           "attention": {"status": "Idle"}, "program_status": []});
        let plugin = json!({"id": 1, "is_plugin": true});
        let codex = json!({"id": 5, "is_plugin": false, "pane_command": "codex",
                           "attention": {"status": "Idle"}, "program_status": []});
        let list = json!([
            pane_json(3, "/w/a", "NeedsYou", "needs approval"),
            shell,
            plugin,
            codex
        ]);
        let got = panes("s", &list, &[], NOW);
        assert_eq!(
            got.iter()
                .map(|p| (p.id, p.app.as_str()))
                .collect::<Vec<_>>(),
            vec![(3, "claude"), (5, "codex")]
        );
        let p = &got[0];
        assert_eq!(
            (p.status, p.text.as_str(), p.unseen),
            (Status::NeedsYou, "needs approval", true)
        );
        assert_eq!(ago(NOW, p.since_ms), "2m");
    }

    #[test]
    fn an_idle_agent_without_a_zellij_time_uses_its_own() {
        let mut idle = pane_json(1, "/w/a", "Idle", "");
        idle["attention"]["changed_ms"] = json!(0);
        idle["program_status"][0]["updated_ms"] = json!(NOW - 5_000);
        // The same, but its agent does not say it is idle.
        let mut working = idle.clone();
        working["id"] = json!(2);
        working["program_status"][0]["state"] = json!("Working");
        let mut needs = pane_json(3, "/w/a", "NeedsYou", "");
        needs["attention"]["changed_ms"] = json!(0);
        let got = panes("s", &json!([idle, working, needs]), &[], NOW);
        let since: Vec<u64> = got.iter().map(|p| p.since_ms).collect();
        assert_eq!(since, vec![NOW - 5_000, 0, 0]);
    }

    #[test]
    fn drops_stale_and_finished_tasks() {
        let mut p = pane_json(3, "/w/a", "Working", "");
        p["program_status"] = json!([
            {"state": "Working", "app": "claude-code", "updated_ms": NOW},
            {"id": "a1", "state": "Working", "title": "Fresh  subagent\nwork", "updated_ms": NOW - 60_000},
            {"id": "b2", "state": "Working", "title": "Old task", "updated_ms": NOW - STALE_TASK_MS - 1},
            {"id": "b3", "state": "Done", "title": "Finished", "updated_ms": NOW}
        ]);
        let got = panes("s", &json!([p]), &[], NOW);
        assert_eq!(
            got[0].tasks,
            vec![Task {
                title: "Fresh subagent work".into(),
                updated_ms: NOW - 60_000
            }]
        );
    }

    #[test]
    fn a_tagged_pane_shows_its_own_title_and_prs() {
        let mut p = pane_json(3, "/w/a", "Idle", "");
        p["title"] = json!("#438 CI✓ · Fix camera");
        let mut tag = PaneTag {
            session: "s".into(),
            pane: 3,
            base: "Fix camera timeout".into(),
            ..Default::default()
        };
        tag.add(Pr::new("https://github.com/o/r/pull/438".into(), 438));
        tag.applied = "#438 CI✓ · Fix camera".into();
        let other = PaneTag {
            session: "other".into(),
            pane: 3,
            ..Default::default()
        };
        let got = panes("s", &json!([p.clone()]), &[other, tag.clone()], NOW);
        assert_eq!(got[0].title, "Fix camera timeout");
        assert_eq!(got[0].prs.len(), 1);
        // Renamed by hand since: the hand-made title wins, and the PRs go
        // with the tag.
        p["title"] = json!("my own name");
        let renamed = &panes("s", &json!([p]), &[tag], NOW)[0];
        assert_eq!(renamed.title, "my own name");
        assert!(renamed.prs.is_empty());
    }

    #[test]
    fn a_tag_holds_on_its_name_and_the_one_before() {
        let mut tag = PaneTag {
            session: "s".into(),
            pane: 3,
            base: "Fix camera".into(),
            applied: "#438 | #441 · Fix camera".into(),
            previous: Some("#438 · Fix camera".into()),
            ..Default::default()
        };
        tag.add(Pr::new("https://github.com/o/r/pull/438".into(), 438));
        tag.add(Pr::new("https://github.com/o/r/pull/441".into(), 441));
        let prs_on = |title: Value, tag: &PaneTag| {
            let mut p = pane_json(3, "/w/a", "Idle", "");
            p["title"] = title;
            panes("s", &json!([p]), std::slice::from_ref(tag), NOW)[0]
                .prs
                .len()
        };
        // The new name, or the old one while cockpit-pr renames the pane.
        assert_eq!(prs_on(json!("#438 | #441 · Fix camera"), &tag), 2);
        assert_eq!(prs_on(json!("#438 · Fix camera"), &tag), 2);
        // Neither: renamed by hand.
        assert_eq!(prs_on(json!("my own name"), &tag), 0);
        // No `previous`: an empty title, or none at all, is not a match.
        tag.previous = None;
        assert_eq!(prs_on(json!(""), &tag), 0);
        assert_eq!(prs_on(Value::Null, &tag), 0);
        assert_eq!(prs_on(json!("#438 · Fix camera"), &tag), 0);
    }

    #[test]
    fn a_merged_pr_leaves_the_tree() {
        use crate::pr::{Answer, apply};
        use std::collections::HashMap;
        let mut p = pane_json(3, "/w/a", "Idle", "");
        p["title"] = json!("#438 | #441 · Fix camera");
        let mut tag = PaneTag {
            session: "s".into(),
            pane: 3,
            base: "Fix camera".into(),
            applied: "#438 | #441 · Fix camera".into(),
            ..Default::default()
        };
        tag.add(Pr::new("https://github.com/o/r/pull/438".into(), 438));
        tag.add(Pr::new("https://github.com/o/r/pull/441".into(), 441));
        let pr_rows = |tag: &PaneTag| -> Vec<String> {
            let repos = group(
                panes("s", &json!([p.clone()]), std::slice::from_ref(tag), NOW),
                |c| Some(c.to_owned()),
            );
            rows(&unfolded(repos), false, false, NOW)
                .iter()
                .map(Row::text)
                .filter(|t| t.contains("PR #"))
                .collect()
        };
        assert_eq!(pr_rows(&tag).len(), 2);
        // #438 is merged. The refresh drops it, but has not renamed the pane yet.
        let ended = |state: &str| Answer {
            asked_at: 1,
            pr: json!({"state": state}),
        };
        let merged = HashMap::from([(tag.prs[0].url.clone(), ended("MERGED"))]);
        apply(std::slice::from_mut(&mut tag), &merged);
        let left = pr_rows(&tag);
        assert_eq!(left.len(), 1);
        assert!(left[0].contains("PR #441"));
        // #441 is closed: no PR row is left.
        let closed = HashMap::from([(tag.prs[0].url.clone(), ended("CLOSED"))]);
        apply(std::slice::from_mut(&mut tag), &closed);
        assert!(pr_rows(&tag).is_empty());
    }

    #[test]
    fn groups_by_repo_most_urgent_first() {
        let list = json!([
            pane_json(1, "/w/zenith", "Idle", ""),
            pane_json(2, "/w/probe-core", "Working", ""),
            pane_json(3, "/w/zenith/src", "NeedsYou", "permission"),
            pane_json(4, "/w/game-wt/branch", "Done", ""),
            pane_json(5, "/tmp/scratch", "Idle", ""),
        ]);
        let repo_of = |cwd: &str| match cwd {
            c if c.starts_with("/w/zenith") => Some("/w/zenith".to_owned()),
            c if c.starts_with("/w/probe-core") => Some("/w/probe-core".to_owned()),
            c if c.starts_with("/w/game") => Some("/w/game".to_owned()),
            _ => None,
        };
        let repos = group(panes("s", &list, &[], NOW), repo_of);
        let shape: Vec<(&str, Vec<u32>)> = repos
            .iter()
            .map(|r| (r.name.as_str(), r.panes.iter().map(|p| p.id).collect()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("zenith", vec![3, 1]),
                ("game", vec![4]),
                ("probe-core", vec![2]),
                ("scratch", vec![5]),
            ]
        );
    }

    #[test]
    fn ago_rounds_down() {
        assert_eq!(ago(NOW, NOW), "0s");
        assert_eq!(ago(NOW, NOW - 59_999), "59s");
        assert_eq!(ago(NOW, NOW - 3_600_000), "1h");
        assert_eq!(ago(NOW, NOW - 3 * 86_400_000), "3d");
        assert_eq!(ago(NOW, NOW + 5), "0s");
    }

    fn unfolded(repos: Vec<Repo>) -> Tree {
        Tree {
            repos,
            ..Tree::default()
        }
    }

    fn sample() -> Vec<Repo> {
        let list = json!([
            pane_json(1, "/w/zenith", "Idle", ""),
            pane_json(
                3,
                "/w/zenith",
                "NeedsYou",
                "needs approval: permission prompt"
            ),
            pane_json(2, "/w/probe", "Failed", "failed"),
        ]);
        let mut tag = PaneTag {
            session: "s".into(),
            pane: 2,
            base: "title 2".into(),
            ..Default::default()
        };
        tag.add(Pr::new("https://github.com/o/r/pull/9".into(), 9));
        tag.prs[0].badges = "CI✓".into();
        tag.applied = "title 2".into();
        let repo_of = |cwd: &str| Some(cwd.to_owned());
        group(panes("s", &list, &[tag], NOW), repo_of)
    }

    #[test]
    fn a_repo_row_shows_its_board_text() {
        use crate::status::Note;
        let mut tree = unfolded(sample());
        add_board(&mut tree, |path| {
            (path == "/w/zenith").then(|| Note {
                text: "2 need you · 1 plan waits".to_owned(),
                url: Some("https://board.example.com/?show=zenith".to_owned()),
                old: None,
            })
        });
        let rows = rows(&tree, false, false, NOW);
        assert_eq!(
            rows[1].text(),
            "├─ zenith  /w/zenith  2 need you · 1 plan waits"
        );
        let text = rows[1].spans.last().unwrap();
        assert_eq!(text.tone, Tone::Yellow);
        assert_eq!(
            text.link.as_deref(),
            Some("https://board.example.com/?show=zenith")
        );
        // No other row gets it.
        assert_eq!(rows[6].text(), "└─ probe  /w/probe");

        // Old data shows dim, with its age.
        add_board(&mut tree, |path| {
            (path == "/w/zenith").then(|| Note {
                text: "2 need you".to_owned(),
                url: None,
                old: Some("25m old".to_owned()),
            })
        });
        let rows = super::rows(&tree, false, false, NOW);
        assert_eq!(rows[1].text(), "├─ zenith  /w/zenith  2 need you  25m old");
        let tones: Vec<Tone> = rows[1].spans[4..].iter().map(|s| s.tone).collect();
        assert_eq!(tones, vec![Tone::Plain, Tone::Dim, Tone::Dim]);
        // The filter keeps it.
        let rows = rows_matching(&tree, "title 3", false, false, NOW);
        assert!(
            rows[1].text().ends_with("2 need you  25m old"),
            "{:?}",
            rows[1]
        );
    }

    #[test]
    fn rows_read_like_the_tree() {
        let text: Vec<String> = rows(&unfolded(sample()), false, false, NOW)
            .iter()
            .map(Row::text)
            .collect();
        assert_eq!(
            text,
            vec![
                "work  3 agents · 1 needs you",
                "├─ zenith  /w/zenith",
                "│  ├─ ● tab 3  title 3",
                "│  │     needs you: permission prompt · 2m  claude",
                "│  └─ · tab 1  title 1",
                "│        idle · 2m  claude",
                "└─ probe  /w/probe",
                "   └─ ✗ tab 2  title 2",
                "         failed · 2m  claude",
                "         PR #9 CI✓  https://github.com/o/r/pull/9",
            ]
        );
    }

    #[test]
    fn only_a_safe_pr_url_is_a_link() {
        let links = |repos: &[Repo]| -> Vec<(String, Option<String>)> {
            rows(&unfolded(repos.to_vec()), false, false, NOW)
                .iter()
                .flat_map(|r| r.spans.iter())
                .filter(|s| s.link.is_some() || s.text.contains("://"))
                .map(|s| (s.text.clone(), s.link.clone()))
                .collect()
        };
        let url = "https://github.com/o/r/pull/9".to_owned();
        // The label `PR #9` opens the PR too.
        assert_eq!(
            links(&sample()),
            vec![
                ("PR ".into(), Some(url.clone())),
                ("#9".into(), Some(url.clone())),
                (url.clone(), Some(url))
            ]
        );
        let mut repos = sample();
        repos[1].panes[0].prs[0].url = "javascript:alert(1)//https://x.io".into();
        assert_eq!(
            links(&repos),
            vec![("javascript:alert(1)//https://x.io".into(), None)]
        );
    }

    /// The sample with PR #9 ready, and pane 1 tagged with ready PR #12.
    fn two_ready() -> Vec<Repo> {
        let mut repos = sample();
        repos[1].panes[0].prs[0].badges = "CI✓ ✓ready 💬1".into();
        let mut pr = Pr::new("https://github.com/o/r/pull/12".into(), 12);
        pr.badges = "✓ready".into();
        repos[0].panes[1].prs.push(pr);
        repos
    }

    #[test]
    fn the_ready_badge_is_green_and_the_text_stays_the_same() {
        let rows = rows(&unfolded(two_ready()), false, false, NOW);
        let pr = rows.iter().find(|r| r.text().contains("PR #9")).unwrap();
        assert_eq!(
            pr.text(),
            "         PR #9 CI✓ ✓ready 💬1  https://github.com/o/r/pull/9"
        );
        let tones: Vec<(&str, Tone)> = pr
            .spans
            .iter()
            .filter(|s| ["CI✓", "✓ready", "💬1"].contains(&s.text.as_str()))
            .map(|s| (s.text.as_str(), s.tone))
            .collect();
        assert_eq!(
            tones,
            vec![
                ("CI✓", Tone::Plain),
                ("✓ready", Tone::Green),
                ("💬1", Tone::Plain)
            ]
        );
    }

    #[test]
    fn ready_prs_come_in_tree_order_and_cycle() {
        let mut tree = unfolded(two_ready());
        // A PR that is only approved is not ready.
        tree.repos[0].panes[0]
            .prs
            .push(Pr::new("https://github.com/o/r/pull/5".into(), 5));
        tree.repos[0].panes[0].prs[0].badges = "CI✓ ✓approved".into();
        let ready = ready_prs(&tree);
        let numbers: Vec<u64> = ready.iter().map(|r| r.number).collect();
        // zenith comes first in the tree, then probe.
        assert_eq!(numbers, vec![12, 9]);
        assert_eq!(ready[1].repo, "probe");
        assert_eq!(ready[1].target.pane, Some(("s".into(), 2)));
        assert_eq!(
            ready[1].target.url.as_deref(),
            Some("https://github.com/o/r/pull/9")
        );

        assert_eq!(next_ready(&ready, None), Some(0));
        assert_eq!(next_ready(&ready, Some(&ready[0].url)), Some(1));
        assert_eq!(next_ready(&ready, Some(&ready[1].url)), Some(0));
        // The last one opened is no longer ready: start again.
        assert_eq!(next_ready(&ready, Some("https://gone")), Some(0));
        assert_eq!(next_ready(&[], None), None);
    }

    #[test]
    fn a_folded_pane_and_a_pr_on_two_panes_count_once() {
        let mut tree = unfolded(two_ready());
        // Pane 1 folds away, and pane 3 holds PR #12 too.
        let pane1 = tree.repos[0].panes.remove(1);
        let shared = pane1.prs[0].clone();
        tree.repos[0].panes[0].prs.push(shared);
        tree.folded.push(Repo {
            panes: vec![pane1],
            ..tree.repos[0].clone()
        });
        let numbers: Vec<u64> = ready_prs(&tree).iter().map(|r| r.number).collect();
        assert_eq!(numbers, vec![12, 9]);
    }

    #[test]
    fn the_ready_view_shows_only_the_ready_prs() {
        let mut tree = unfolded(two_ready());
        // A second PR on pane 2 that is not ready stays out of the view.
        let mut not_yet = Pr::new("https://github.com/o/r/pull/10".into(), 10);
        not_yet.badges = "CI…".into();
        tree.repos[1].panes[0].prs.push(not_yet);
        let text: Vec<String> = rows_ready(&tree, "", false, NOW)
            .iter()
            .map(Row::text)
            .collect();
        assert_eq!(
            text,
            vec![
                "work  3 agents · 1 needs you",
                "├─ zenith  /w/zenith",
                "│  └─ · tab 1  title 1",
                "│        idle · 2m  claude",
                "│        PR #12 ✓ready  https://github.com/o/r/pull/12",
                "└─ probe  /w/probe",
                "   └─ ✗ tab 2  title 2",
                "         failed · 2m  claude",
                "         PR #9 CI✓ ✓ready 💬1  https://github.com/o/r/pull/9",
            ]
        );
        let text: Vec<String> = rows_ready(&tree, "probe", false, NOW)
            .iter()
            .map(Row::text)
            .collect();
        assert_eq!(text.len(), 5);
        assert!(text[4].contains("PR #9 "), "{text:?}");
        assert_eq!(
            rows_ready(&tree, "nothing", false, NOW)[1].text(),
            "└─ no ready PR matches \"nothing\""
        );
        assert_eq!(
            rows_ready(&unfolded(sample()), "", false, NOW)[1].text(),
            "└─ no PR is ready to merge"
        );
    }

    #[test]
    fn pr_ready_needs_the_whole_badge() {
        let mut pr = Pr::new("https://github.com/o/r/pull/1".into(), 1);
        for (badges, ready) in [
            ("", false),
            ("CI✓ ✓approved", false),
            ("✓ready", true),
            ("CI✓ ✓ready 💬2", true),
            ("x✓ready", false),
        ] {
            pr.badges = badges.into();
            assert_eq!(pr.ready(), ready, "{badges:?}");
        }
    }

    #[test]
    fn only_panes_and_prs_can_be_selected() {
        let rows = rows(&unfolded(sample()), false, true, NOW);
        let pick = |at: Option<usize>| at.map(|i| rows[i].text());
        // Starts on the pane that needs you.
        let first = reselect(&rows, None);
        assert_eq!(pick(first), Some("│  ├─ ● s/tab 3  title 3".into()));
        let next = step(&rows, first, true);
        assert_eq!(pick(next), Some("│  └─ · s/tab 1  title 1".into()));
        let pr = step(&rows, step(&rows, next, true), true);
        assert!(pick(pr).unwrap().contains("PR #9"));
        assert_eq!(
            rows[pr.unwrap()].target.as_ref().unwrap().url.as_deref(),
            Some("https://github.com/o/r/pull/9")
        );
        // Stays put at the ends.
        assert_eq!(step(&rows, pr, true), pr);
        assert_eq!(step(&rows, first, false), first);
        assert_eq!(step(&rows, None, false), pr);
    }

    #[test]
    fn the_selection_follows_its_pane() {
        let before = rows(&unfolded(sample()), false, false, NOW);
        let picked = before[step(&before, reselect(&before, None), true).unwrap()]
            .target
            .clone();
        // The pane that needed you is answered and moves down the list.
        let mut repos = sample();
        repos[0].panes.reverse();
        let after = rows(&unfolded(repos.clone()), false, false, NOW);
        let at = reselect(&after, picked.as_ref()).unwrap();
        assert_eq!(after[at].target, picked);
        // A target that is gone falls back to the first selectable row.
        let gone = Target {
            pane: Some(("s".into(), 99)),
            url: None,
        };
        assert_eq!(
            reselect(&rows(&Tree::default(), false, false, NOW), Some(&gone)),
            None
        );
    }

    #[test]
    fn state_text_that_repeats_the_state_is_dropped() {
        let list = json!([pane_json(1, "/w/a", "Working", "working")]);
        let mut repos = group(panes("s", &list, &[], NOW), |c| Some(c.to_owned()));
        repos[0].panes[0].tasks.push(Task {
            title: "x".repeat(100),
            updated_ms: NOW,
        });
        let text: Vec<String> = rows(&unfolded(repos.clone()), false, false, NOW)
            .iter()
            .map(Row::text)
            .collect();
        assert_eq!(text[3], "         working · 2m  claude");
        assert_eq!(text[4], format!("         ↳ {}…  0s", "x".repeat(71)));
    }

    /// The rows from the state line down, for one pane with this text and
    /// these background tasks: (title, ms ago).
    fn shell_rows(status: &str, text: &str, tasks: &[(&str, u64)]) -> Vec<String> {
        let mut p = pane_json(1, "/w/a", status, text);
        for (i, (title, ago)) in tasks.iter().enumerate() {
            p["program_status"].as_array_mut().unwrap().push(json!({
                "id": format!("b{i}"), "state": "Working", "title": title,
                "updated_ms": NOW - ago
            }));
        }
        let repos = group(panes("s", &json!([p]), &[], NOW), |c| Some(c.to_owned()));
        rows(&unfolded(repos), false, false, NOW)[3..]
            .iter()
            .map(Row::text)
            .collect()
    }

    #[test]
    fn a_running_shell_shows_its_title_on_the_state_line() {
        let suite = "Run the full test suite once";
        assert_eq!(
            shell_rows("Working", "1 shell still running", &[(suite, 60_000)]),
            vec![format!("         working: {suite} · 2m  claude")]
        );
        // A long title is cut like a ↳ row.
        let long = "x".repeat(100);
        assert_eq!(
            shell_rows("Working", "1 shell still running", &[(&long, 0)]),
            vec![format!(
                "         working: {}… · 2m  claude",
                "x".repeat(71)
            )]
        );
    }

    #[test]
    fn more_shells_show_the_newest_title_and_a_count() {
        let got = shell_rows(
            "Working",
            "2 shells still running",
            &[
                ("Build the plugin", 60_000),
                ("Run the full test suite once", 30_000),
            ],
        );
        assert_eq!(
            got,
            vec![
                "         working: Run the full test suite once (+1) · 2m  claude".to_owned(),
                "         ↳ Build the plugin  1m".to_owned(),
            ]
        );
    }

    #[test]
    fn a_running_shell_without_a_live_task_keeps_the_text() {
        let line = "         working: 1 shell still running · 2m  claude".to_owned();
        assert_eq!(
            shell_rows("Working", "1 shell still running", &[]),
            vec![line.clone()]
        );
        // A stale task is no live task.
        let old = ("Old task", STALE_TASK_MS + 1);
        assert_eq!(
            shell_rows("Working", "1 shell still running", &[old]),
            vec![line]
        );
    }

    #[test]
    fn a_pane_that_is_not_working_keeps_its_shell_text() {
        let suite = ("Run the full test suite once", 60_000);
        assert_eq!(
            shell_rows("Done", "1 shell still running", &[suite]),
            vec![
                "         done, not seen yet: 1 shell still running · 2m  claude".to_owned(),
                "         ↳ Run the full test suite once  1m".to_owned(),
            ]
        );
        assert_eq!(
            shell_rows("Idle", "1 shell still running", &[suite]),
            vec![
                "         idle: 1 shell still running · 2m  claude".to_owned(),
                "         ↳ Run the full test suite once  1m".to_owned(),
            ]
        );
    }

    #[test]
    fn other_text_keeps_its_place_next_to_tasks() {
        assert_eq!(
            shell_rows(
                "NeedsYou",
                "needs approval: Allow cargo test?",
                &[("Run the full test suite once", 60_000)]
            ),
            vec![
                "         needs you: Allow cargo test? · 2m  claude".to_owned(),
                "         ↳ Run the full test suite once  1m".to_owned(),
            ]
        );
        // Not the exact words Claude Code uses: the text stays.
        assert_eq!(
            shell_rows("Working", "1 shell running", &[("Run tests", 0)]),
            vec![
                "         working: 1 shell running · 2m  claude".to_owned(),
                "         ↳ Run tests  0s".to_owned(),
            ]
        );
    }

    #[test]
    fn a_label_that_repeats_the_state_is_dropped() {
        let state = |status: &str, text: &str| {
            let list = json!([pane_json(1, "/w/a", status, text)]);
            let repos = group(panes("s", &list, &[], NOW), |c| Some(c.to_owned()));
            rows(&unfolded(repos), false, false, NOW)[3].text()
        };
        let line = |s: &str| format!("         {s} · 2m  claude");
        assert_eq!(
            state("NeedsYou", "needs you: Allow npm run check?"),
            line("needs you: Allow npm run check?")
        );
        assert_eq!(
            state("NeedsYou", "has a question: Which database?"),
            line("needs you: has a question: Which database?")
        );
        assert_eq!(
            state("Failed", "failed: Build broke"),
            line("failed: Build broke")
        );
        assert_eq!(
            state("Done", "done: Shipped"),
            line("done, not seen yet: Shipped")
        );
    }

    #[test]
    fn control_characters_never_reach_the_terminal() {
        let mut p = pane_json(1, "/w/a", "NeedsYou", "needs approval: \u{1b}[2Jgone");
        p["title"] = json!("evil\u{1b}]0;new title\u{7}");
        let repos = group(panes("s", &json!([p]), &[], NOW), |c| Some(c.to_owned()));
        for row in rows(&unfolded(repos.clone()), false, false, NOW) {
            assert!(
                !row.text().chars().any(char::is_control),
                "{:?}",
                row.text()
            );
        }
    }

    #[test]
    fn finds_the_repo_root() {
        let no_toplevel = || -> Option<String> { panic!("not needed") };
        // A checkout, and a worktree of it.
        assert_eq!(
            repo_root("/w/app/.git\n", false, no_toplevel).as_deref(),
            Some("/w/app")
        );
        // A bare repo keeps its full name.
        assert_eq!(
            repo_root("/w/app.git", true, no_toplevel).as_deref(),
            Some("/w/app.git")
        );
        // A submodule: its git folder sits in the parent's.
        let sub = repo_root("/w/app/.git/modules/lib", false, || {
            Some("/w/app/lib\n".into())
        });
        assert_eq!(sub.as_deref(), Some("/w/app/lib"));
        assert_eq!(repo_root("", false, no_toplevel), None);
        assert_eq!(repo_root("/w/x/gitdir", false, || None), None);
    }

    /// A zone with one DST switch at `at_ms`, from `before` to `after`
    /// seconds east of UTC. The tests do not depend on the machine's zone.
    #[derive(Debug, Clone, Copy)]
    struct OneSwitch {
        at_ms: i64,
        before: i32,
        after: i32,
    }

    #[derive(Debug, Clone, Copy)]
    struct SwitchOffset {
        zone: OneSwitch,
        fixed: chrono::FixedOffset,
    }

    impl chrono::Offset for SwitchOffset {
        fn fix(&self) -> chrono::FixedOffset {
            self.fixed
        }
    }

    impl OneSwitch {
        fn offset(&self, secs: i32) -> SwitchOffset {
            SwitchOffset {
                zone: *self,
                fixed: chrono::FixedOffset::east_opt(secs).unwrap(),
            }
        }
    }

    impl TimeZone for OneSwitch {
        type Offset = SwitchOffset;

        fn from_offset(offset: &SwitchOffset) -> Self {
            offset.zone
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> chrono::LocalResult<SwitchOffset> {
            self.offset_from_local_datetime(&local.and_hms_opt(0, 0, 0).unwrap())
        }

        fn offset_from_local_datetime(
            &self,
            local: &chrono::NaiveDateTime,
        ) -> chrono::LocalResult<SwitchOffset> {
            let wall = local.and_utc().timestamp_millis();
            let utc = |secs: i32| wall - i64::from(secs) * 1000;
            let early = (utc(self.before) < self.at_ms).then(|| self.offset(self.before));
            let late = (utc(self.after) >= self.at_ms).then(|| self.offset(self.after));
            match (early, late) {
                (Some(a), Some(b)) => chrono::LocalResult::Ambiguous(a, b),
                (Some(a), None) | (None, Some(a)) => chrono::LocalResult::Single(a),
                (None, None) => chrono::LocalResult::None,
            }
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> SwitchOffset {
            self.offset_from_utc_datetime(&utc.and_hms_opt(0, 0, 0).unwrap())
        }

        fn offset_from_utc_datetime(&self, utc: &chrono::NaiveDateTime) -> SwitchOffset {
            let ms = utc.and_utc().timestamp_millis();
            self.offset(if ms < self.at_ms {
                self.before
            } else {
                self.after
            })
        }
    }

    const HOUR: u64 = 60 * 60 * 1000;
    const EST: i32 = -5 * 3600;
    const EDT: i32 = -4 * 3600;

    fn est() -> chrono::FixedOffset {
        chrono::FixedOffset::east_opt(EST).unwrap()
    }

    /// A local wall time in `tz`, in ms since the epoch.
    fn at<Tz: TimeZone>(tz: &Tz, (y, m, d): (i32, u32, u32), h: u32, min: u32) -> u64 {
        let local = tz.with_ymd_and_hms(y, m, d, h, min, 0).earliest().unwrap();
        local.timestamp_millis() as u64
    }

    // Late 2026: Friday the 27th of November, Monday the 30th.
    const FRI: (i32, u32, u32) = (2026, 11, 27);
    const SAT: (i32, u32, u32) = (2026, 11, 28);
    const SUN: (i32, u32, u32) = (2026, 11, 29);
    const MON: (i32, u32, u32) = (2026, 11, 30);
    const TUE: (i32, u32, u32) = (2026, 12, 1);
    const WED: (i32, u32, u32) = (2026, 12, 2);

    #[test]
    fn the_weekend_does_not_count() {
        let tz = est();
        // Friday 17:00 to Monday 10:00: 7 hours on Friday, 10 on Monday.
        let ms = weekday_ms(&tz, at(&tz, FRI, 17, 0), at(&tz, MON, 10, 0));
        assert_eq!(ms, 17 * HOUR);
        // Monday 17:00 is a full day of weekday time.
        let ms = weekday_ms(&tz, at(&tz, FRI, 17, 0), at(&tz, MON, 17, 0));
        assert_eq!(ms, 24 * HOUR);
    }

    #[test]
    fn a_start_on_the_weekend_counts_from_monday() {
        let tz = est();
        let sat = at(&tz, SAT, 9, 30);
        assert_eq!(weekday_ms(&tz, sat, at(&tz, SUN, 23, 0)), 0);
        assert_eq!(weekday_ms(&tz, sat, at(&tz, MON, 8, 0)), 8 * HOUR);
        let sun = at(&tz, SUN, 23, 0);
        assert_eq!(weekday_ms(&tz, sun, at(&tz, TUE, 0, 0)), 24 * HOUR);
    }

    #[test]
    fn less_than_a_day_counts_as_is() {
        let tz = est();
        let tue = at(&tz, TUE, 9, 0);
        assert_eq!(weekday_ms(&tz, tue, tue + 9 * HOUR + 5), 9 * HOUR + 5);
        assert_eq!(weekday_ms(&tz, tue, tue), 0);
        // A start after the end counts nothing.
        assert_eq!(weekday_ms(&tz, tue + HOUR, tue), 0);
    }

    #[test]
    fn a_pane_folds_after_more_than_a_day() {
        let tz = est();
        let list = json!([pane_json(1, "/w/a", "Idle", "")]);
        let mut pane = panes("s", &list, &[], NOW).remove(0);
        pane.since_ms = at(&tz, TUE, 10, 0);
        let day_later = at(&tz, WED, 10, 0);
        assert_eq!(weekday_ms(&tz, pane.since_ms, day_later), 24 * HOUR);
        assert!(!folds(&pane, day_later, &tz));
        assert!(folds(&pane, day_later + 1, &tz));
        // Idle since Friday 17:00: not folded on Monday 10:00, folded on
        // Monday 18:00.
        pane.since_ms = at(&tz, FRI, 17, 0);
        assert!(!folds(&pane, at(&tz, MON, 10, 0), &tz));
        assert!(folds(&pane, at(&tz, MON, 18, 0), &tz));
        // Any other state stays, however old.
        for status in [
            Status::NeedsYou,
            Status::Failed,
            Status::Done,
            Status::Working,
        ] {
            pane.status = status;
            assert!(!folds(&pane, at(&tz, MON, 18, 0) + 30 * 24 * HOUR, &tz));
        }
    }

    #[test]
    fn dst_on_a_weekend_changes_nothing() {
        // Toronto in 2026: clocks go back on Sunday the 1st of November at
        // 2:00, and forward on Sunday the 8th of March at 2:00.
        let fall = OneSwitch {
            at_ms: at(&chrono::Utc, (2026, 11, 1), 6, 0) as i64,
            before: EDT,
            after: EST,
        };
        let ms = weekday_ms(
            &fall,
            at(&fall, (2026, 10, 30), 17, 0),
            at(&fall, (2026, 11, 2), 10, 0),
        );
        assert_eq!(ms, 17 * HOUR);
        let spring = OneSwitch {
            at_ms: at(&chrono::Utc, (2026, 3, 8), 7, 0) as i64,
            before: EST,
            after: EDT,
        };
        let ms = weekday_ms(
            &spring,
            at(&spring, (2026, 3, 6), 17, 0),
            at(&spring, (2026, 3, 9), 10, 0),
        );
        assert_eq!(ms, 17 * HOUR);
    }

    #[test]
    fn dst_on_a_weekday_counts_real_time() {
        // Clocks go forward on Wednesday the 11th of March at 2:00: that
        // Wednesday has 23 hours.
        let spring = OneSwitch {
            at_ms: at(&chrono::Utc, (2026, 3, 11), 7, 0) as i64,
            before: EST,
            after: EDT,
        };
        let (tue, wed, thu) = ((2026, 3, 10), (2026, 3, 11), (2026, 3, 12));
        let day = weekday_ms(&spring, at(&spring, wed, 0, 0), at(&spring, thu, 0, 0));
        assert_eq!(day, 23 * HOUR);
        let noon = weekday_ms(&spring, at(&spring, tue, 12, 0), at(&spring, wed, 12, 0));
        assert_eq!(noon, 23 * HOUR);
        // Clocks go back on the Wednesday instead: it has 25 hours.
        let fall = OneSwitch {
            at_ms: at(&chrono::Utc, (2026, 3, 11), 6, 0) as i64,
            before: EDT,
            after: EST,
        };
        let day = weekday_ms(&fall, at(&fall, wed, 0, 0), at(&fall, thu, 0, 0));
        assert_eq!(day, 25 * HOUR);
    }

    #[test]
    fn a_dst_change_can_skip_midnight() {
        // Midnight on Wednesday does not exist: the day starts at 1:00.
        let skip = OneSwitch {
            at_ms: at(&chrono::Utc, (2026, 3, 11), 5, 0) as i64,
            before: EST,
            after: EDT,
        };
        let tue = at(&skip, (2026, 3, 10), 0, 0);
        let thu = at(&skip, (2026, 3, 12), 0, 0);
        assert_eq!(weekday_ms(&skip, tue, thu), 47 * HOUR);
        // The weekend after it still does not count.
        let sat = at(&skip, (2026, 3, 14), 0, 0);
        let mon = at(&skip, (2026, 3, 16), 0, 0);
        assert_eq!(weekday_ms(&skip, sat, mon), 0);
    }

    #[test]
    fn a_skipped_day_counts_nothing() {
        // Samoa skipped Friday the 30th of December 2011: Thursday ended at
        // 24:00 at UTC-10, and Saturday began at UTC+14.
        let samoa = OneSwitch {
            at_ms: at(&chrono::Utc, (2011, 12, 30), 10, 0) as i64,
            before: -10 * 3600,
            after: 14 * 3600,
        };
        let thu = at(&samoa, (2011, 12, 29), 0, 0);
        let mon = at(&samoa, (2012, 1, 2), 0, 0);
        assert_eq!(weekday_ms(&samoa, thu, mon), 24 * HOUR);
    }

    #[test]
    fn a_day_starts_when_its_gap_ends() {
        // The clocks jump from Monday 0:00 to 1:07: Monday has 22h53m.
        let odd = OneSwitch {
            at_ms: at(&chrono::Utc, (2026, 3, 9), 5, 0) as i64,
            before: EST,
            after: EST + 67 * 60,
        };
        let sat = at(&odd, (2026, 3, 7), 0, 0);
        let tue = at(&odd, (2026, 3, 10), 0, 0);
        assert_eq!(weekday_ms(&odd, sat, tue), 23 * HOUR - 7 * 60 * 1000);
    }

    #[test]
    fn an_unknown_state_shows_and_never_folds() {
        let tz = est();
        let list = json!([pane_json(1, "/w/a", "Snoozing", "")]);
        let mut pane = panes("s", &list, &[], NOW).remove(0);
        assert_eq!(pane.status, Status::Unknown);
        pane.since_ms = at(&tz, MON, 9, 0);
        assert!(!folds(&pane, at(&tz, WED, 10, 0), &tz));
        let repos = group(vec![pane], |c| Some(c.to_owned()));
        let rows = rows(&unfolded(repos), false, false, NOW);
        assert_eq!(rows[2].text(), "   └─ ? tab 1  title 1");
    }

    const DAY: u64 = 24 * 60 * 60 * 1000;

    /// An open PR in `repo` that last changed `ago_ms` before `now`.
    fn open_pr(repo: &str, n: u64, badges: &str, now: u64, ago_ms: u64) -> OpenPr {
        OpenPr {
            pr: Pr {
                badges: badges.into(),
                checked: true,
                ..Pr::new(format!("https://github.com/{repo}/pull/{n}"), n)
            },
            repo: repo.into(),
            title: format!("title {n}"),
            updated_ms: now - ago_ms,
        }
    }

    fn open_list(prs: Vec<OpenPr>, checked_ms: u64) -> OpenPrs {
        OpenPrs {
            checked_ms,
            asked_ms: checked_ms,
            total: prs.len() as u64,
            prs,
            ..Default::default()
        }
    }

    #[test]
    fn a_pr_on_a_pane_is_not_left_out_of_the_group() {
        // The list holds 1 of 5 open PRs. o/r#9, the PR of pane 2, is one
        // of the 4 it could not hold: 3 are left out of the group, not 4.
        let mut tree = unfolded(sample());
        let mut list = open_list(vec![open_pr("o/api", 481, "CI…", NOW, 0)], NOW);
        list.total = 5;
        add_open_prs(&mut tree, &list, NOW);
        assert_eq!(tree.paneless.left_out, 3);
        assert_eq!(
            rows(&tree, false, false, NOW)[10].text(),
            "└─ 1 of 4 open PRs without a pane"
        );
        // When the list holds o/r#9, nothing changes for the others.
        let mut tree = unfolded(sample());
        let mut list = open_list(
            vec![
                open_pr("o/api", 481, "CI…", NOW, 0),
                open_pr("o/r", 9, "CI✓", NOW, 0),
            ],
            NOW,
        );
        list.total = 5;
        add_open_prs(&mut tree, &list, NOW);
        assert_eq!(tree.paneless.left_out, 3);
    }

    #[test]
    fn a_tagged_pr_shows_under_its_pane_only_and_the_others_in_a_group() {
        let mut tree = unfolded(sample());
        // o/r#9 is the PR of pane 2.
        let list = open_list(
            vec![
                open_pr("o/r", 9, "CI✓", NOW, 0),
                open_pr("o/api", 481, "CI…", NOW, DAY),
                open_pr("o/r", 12, "draft", NOW, 2 * DAY),
                open_pr("o/api", 477, "CI✓ ✓ready", NOW, 3 * DAY),
            ],
            NOW,
        );
        add_open_prs(&mut tree, &list, NOW);
        let rows = rows(&tree, false, false, NOW);
        assert_eq!(
            texts(&rows),
            vec![
                "work  3 agents · 1 needs you",
                "├─ zenith  /w/zenith",
                "│  ├─ ● tab 3  title 3",
                "│  │     needs you: permission prompt · 2m  claude",
                "│  └─ · tab 1  title 1",
                "│        idle · 2m  claude",
                "├─ probe  /w/probe",
                "│  └─ ✗ tab 2  title 2",
                "│        failed · 2m  claude",
                "│        PR #9 CI✓  https://github.com/o/r/pull/9",
                "└─ 3 open PRs without a pane",
                "   ├─ o/api",
                "   │  ├─ PR #481 CI…  title 481",
                "   │  └─ PR #477 CI✓ ✓ready  title 477",
                "   └─ o/r",
                "      └─ PR #12 draft  title 12",
            ]
        );
        // A PR row of the group leads to the PR, and to no pane.
        assert_eq!(
            rows[12].target,
            Some(Target {
                pane: None,
                url: Some("https://github.com/o/api/pull/481".into()),
            })
        );
        // `PR #481` is a link to it.
        assert_eq!(
            rows[12].spans[1].link.as_deref(),
            Some("https://github.com/o/api/pull/481")
        );
        // A URL in another case is the same PR.
        let mut tree = unfolded(sample());
        let list = open_list(vec![open_pr("O/R", 9, "CI✓", NOW, 0)], NOW);
        add_open_prs(&mut tree, &list, NOW);
        assert!(tree.paneless.is_empty());
    }

    #[test]
    fn an_open_pr_folds_after_30_days_without_a_change() {
        let (repos, now) = old_panes();
        let mut tree = fold(repos, now, &est());
        let list = open_list(
            vec![
                open_pr("o/api", 481, "CI…", now, 29 * DAY),
                open_pr("o/old", 3, "", now, 31 * DAY),
            ],
            now,
        );
        add_open_prs(&mut tree, &list, now);
        let text = |show| texts(&rows(&tree, show, false, now));
        let closed = text(false);
        assert_eq!(
            closed[9..],
            [
                "├─ ▸ 2 idle for more than a day",
                "└─ 2 open PRs without a pane",
                "   ├─ o/api",
                "   │  └─ PR #481 CI…  title 481",
                "   └─ ▸ 1 with no change for 30 days",
            ]
        );
        // `z` opens both fold rows.
        let open = text(true);
        assert_eq!(
            open[9..],
            [
                "├─ ▾ 2 idle for more than a day",
                "│  ├─ probe  /w/probe",
                "│  │  └─ · tab 3  title 3",
                "│  │        idle · 2d  claude",
                "│  └─ zenith  /w/zenith",
                "│     └─ · tab 1  title 1",
                "│           idle · 2d  claude",
                "└─ 2 open PRs without a pane",
                "   ├─ o/api",
                "   │  └─ PR #481 CI…  title 481",
                "   └─ ▾ 1 with no change for 30 days",
                "      └─ o/old",
                "         └─ PR #3  title 3",
            ]
        );
    }

    #[test]
    fn the_group_row_says_when_the_list_is_old_or_cut() {
        let mut tree = Tree::default();
        let mut list = open_list(
            vec![open_pr("o/api", 481, "CI…", NOW, 0)],
            NOW - 12 * 60_000,
        );
        list.total = 63;
        add_open_prs(&mut tree, &list, NOW);
        assert_eq!(
            texts(&rows(&tree, false, false, NOW)),
            vec![
                "work  0 agents",
                "├─ no coding agent is running in zellij",
                "└─ 1 of 63 open PRs without a pane · checked 12m ago",
                "   └─ o/api",
                "      └─ PR #481 CI…  title 481",
            ]
        );
        // A filter and the ready view leave the PRs the list could not hold
        // out of the count: they may not match.
        assert_eq!(
            rows_matching(&tree, "481", false, false, NOW)[1].text(),
            "└─ 1 open PR without a pane · checked 12m ago"
        );
        assert_eq!(only_ready(&tree).paneless.left_out, 0);
        // A list never answered adds nothing.
        let mut tree = Tree::default();
        add_open_prs(&mut tree, &open_list(list.prs.clone(), 0), NOW);
        assert!(tree.paneless.is_empty());
    }

    #[test]
    fn open_prs_keep_the_order_of_the_tree_everywhere() {
        // GitHub lists them by last change. The tree shows them by repo,
        // and `O` must step through them in that same order.
        let mut tree = Tree::default();
        let list = open_list(
            vec![
                open_pr("o/zeta", 1, "✓ready", NOW, 0),
                open_pr("o/alpha", 3, "✓ready", NOW, DAY / 2),
                open_pr("o/Beta", 4, "✓ready", NOW, DAY),
                open_pr("o/alpha", 2, "✓ready", NOW, 2 * DAY),
            ],
            NOW,
        );
        add_open_prs(&mut tree, &list, NOW);
        let shown: Vec<u64> = rows(&tree, false, false, NOW)
            .iter()
            .filter_map(|r| r.target.as_ref()?.url.as_ref())
            .filter_map(|url| url.rsplit('/').next()?.parse().ok())
            .collect();
        assert_eq!(shown, vec![3, 2, 4, 1]);
        let ready: Vec<u64> = ready_prs(&tree).iter().map(|r| r.number).collect();
        assert_eq!(ready, shown);
        let kept: Vec<u64> = tree.paneless.prs.iter().map(|p| p.pr.number).collect();
        assert_eq!(kept, shown);
    }

    #[test]
    fn the_filter_and_the_ready_list_reach_a_folded_open_pr() {
        let mut tree = unfolded(sample());
        let list = open_list(
            vec![
                open_pr("o/api", 481, "CI…", NOW, 0),
                open_pr("o/old", 3, "CI✓ ✓ready", NOW, 40 * DAY),
            ],
            NOW,
        );
        add_open_prs(&mut tree, &list, NOW);
        let found = |query| texts(&rows_matching(&tree, query, false, false, NOW));
        // "title 3" finds pane 3 too.
        for query in ["#3", "o/OLD", "title 3", "github.com/o/old/pull/3"] {
            let rows = found(query);
            assert_eq!(
                rows[rows.len() - 4..],
                [
                    "└─ 1 open PR without a pane",
                    "   └─ ▾ 1 with no change for 30 days",
                    "      └─ o/old",
                    "         └─ PR #3 CI✓ ✓ready  title 3",
                ],
                "{query}"
            );
        }
        assert_eq!(found("nothing")[1], "└─ no pane matches \"nothing\"");
        // `O` opens it, after the PRs of the panes.
        let ready = ready_prs(&tree);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].number, 3);
        assert_eq!(ready[0].repo, "old");
        assert_eq!(ready[0].target.pane, None);
        // The view with only the ready PRs shows it.
        let only = texts(&rows_ready(&tree, "", false, NOW));
        assert_eq!(
            only[1..],
            [
                "└─ 1 open PR without a pane",
                "   └─ o/old",
                "      └─ PR #3 CI✓ ✓ready  title 3",
            ]
        );
    }

    /// Old panes in three repos, as of Wednesday 10:00. Pane 4 went idle an
    /// hour ago, the others on Monday.
    fn old_panes() -> (Vec<Repo>, u64) {
        let tz = est();
        let now = at(&tz, WED, 10, 0);
        let list = json!([
            pane_json(1, "/w/zenith", "Idle", ""),
            pane_json(
                2,
                "/w/zenith",
                "NeedsYou",
                "needs approval: permission prompt"
            ),
            pane_json(3, "/w/probe", "Idle", ""),
            pane_json(4, "/w/zenith", "Idle", ""),
            pane_json(5, "/w/done", "Done", ""),
        ]);
        let mut list = panes("s", &list, &[], now);
        for pane in &mut list {
            pane.since_ms = at(&tz, MON, 9, 0);
        }
        list[3].since_ms = now - HOUR;
        (group(list, |c| Some(c.to_owned())), now)
    }

    fn shape(repos: &[Repo]) -> Vec<(String, Vec<u32>)> {
        repos
            .iter()
            .map(|r| (r.name.clone(), r.panes.iter().map(|p| p.id).collect()))
            .collect()
    }

    #[test]
    fn only_old_idle_panes_fold() {
        let (repos, now) = old_panes();
        let tree = fold(repos, now, &est());
        assert_eq!(
            shape(&tree.repos),
            vec![("zenith".into(), vec![2, 4]), ("done".into(), vec![5])]
        );
        assert_eq!(
            shape(&tree.folded),
            vec![("probe".into(), vec![3]), ("zenith".into(), vec![1])]
        );
    }

    #[test]
    fn a_pane_with_live_tasks_or_no_time_does_not_fold() {
        let (mut repos, now) = old_panes();
        for pane in repos.iter_mut().flat_map(|r| &mut r.panes) {
            if pane.id == 1 {
                pane.tasks.push(Task {
                    title: "subagent".into(),
                    updated_ms: now,
                });
            }
            if pane.id == 3 {
                pane.since_ms = 0;
            }
        }
        assert!(fold(repos, now, &est()).folded.is_empty());
    }

    #[test]
    fn folded_panes_go_in_one_row_at_the_bottom() {
        let (repos, now) = old_panes();
        let tree = fold(repos, now, &est());
        let text = |show| -> Vec<String> {
            rows(&tree, show, false, now)
                .iter()
                .map(Row::text)
                .collect()
        };
        let closed = text(false);
        assert_eq!(
            closed,
            vec![
                "work  5 agents · 1 needs you",
                "├─ zenith  /w/zenith",
                "│  ├─ ● tab 2  title 2",
                "│  │     needs you: permission prompt · 2d  claude",
                "│  └─ · tab 4  title 4",
                "│        idle · 1h  claude",
                "├─ done  /w/done",
                "│  └─ ✓ tab 5  title 5",
                "│        done, not seen yet · 2d  claude",
                "└─ ▸ 2 idle for more than a day",
            ]
        );
        let open = text(true);
        assert_eq!(open[..9], closed[..9]);
        assert_eq!(
            open[9..],
            [
                "└─ ▾ 2 idle for more than a day",
                "   ├─ probe  /w/probe",
                "   │  └─ · tab 3  title 3",
                "   │        idle · 2d  claude",
                "   └─ zenith  /w/zenith",
                "      └─ · tab 1  title 1",
                "            idle · 2d  claude",
            ]
        );
        // Folded panes can be selected once shown, and only then.
        let targets = |show| -> Vec<u32> {
            rows(&tree, show, false, now)
                .iter()
                .filter_map(|r| r.target.as_ref().and_then(|t| t.pane.as_ref()))
                .map(|(_, id)| *id)
                .collect()
        };
        assert_eq!(targets(false), vec![2, 4, 5]);
        assert_eq!(targets(true), vec![2, 4, 5, 3, 1]);
    }

    #[test]
    fn a_short_window_shows_the_lines_under_the_selection() {
        let (repos, now) = old_panes();
        let rows = rows(&fold(repos, now, &est()), false, false, now);
        // Row 7 is the last pane: under it, its state line and the fold row.
        assert_eq!(rows[7].text(), "│  └─ ✓ tab 5  title 5");
        assert_eq!(offset(&rows, Some(7), 0, 6), 4);
        // Already in view: the window does not move.
        assert_eq!(offset(&rows, Some(7), 4, 6), 4);
        assert_eq!(offset(&rows, Some(2), 0, 6), 0);
        // Moving up past the top scrolls up to the selected row.
        assert_eq!(offset(&rows, Some(4), 5, 6), 4);
        // On the first pane, the head of the tree shows too.
        assert_eq!(offset(&rows, Some(2), 4, 6), 0);
        assert_eq!(offset(&rows, Some(2), 4, 2), 1);
        // A pane taller than the window keeps its own row in view.
        assert_eq!(offset(&rows, Some(7), 0, 1), 7);
        // A window taller than the tree shows it all.
        assert_eq!(offset(&rows, Some(7), 4, 40), 0);
        assert_eq!(offset(&rows, None, 4, 6), 4);
        assert_eq!(offset(&[], None, 4, 6), 0);
    }

    fn texts(rows: &[Row]) -> Vec<String> {
        rows.iter().map(Row::text).collect()
    }

    #[test]
    fn a_filter_ignores_case() {
        let repos = sample();
        let zenith = &repos[0];
        let pane = &zenith.panes[0];
        for query in [
            "ZEN",
            "/W/Zenith",
            "Tab 3",
            "TITLE 3",
            "Claude",
            "s",
            "S/tab 3",
            "  zen ",
        ] {
            assert!(matches(zenith, pane, query), "{query}");
        }
        assert!(!matches(zenith, pane, "probe"));
        assert!(!matches(zenith, pane, "zen ith"));
    }

    #[test]
    fn a_filter_finds_a_pr_with_or_without_its_hash() {
        let repos = sample();
        let (probe, pane) = (&repos[1], &repos[1].panes[0]);
        for query in ["#9", "9", "pull/9", "GITHUB.COM/O/R"] {
            assert!(matches(probe, pane, query), "{query}");
        }
        // The other repo's panes have no PR.
        assert!(!matches(&repos[0], &repos[0].panes[0], "#9"));
        let tree = unfolded(repos.clone());
        assert_eq!(
            texts(&rows_matching(&tree, "#9", false, false, NOW)),
            vec![
                "work  3 agents · 1 needs you",
                "└─ probe  /w/probe",
                "   └─ ✗ tab 2  title 2",
                "         failed · 2m  claude",
                "         PR #9 CI✓  https://github.com/o/r/pull/9",
            ]
        );
    }

    #[test]
    fn a_filter_keeps_the_repo_of_a_matching_pane() {
        let tree = unfolded(sample());
        let rows = rows_matching(&tree, "tab 1", false, false, NOW);
        assert_eq!(
            texts(&rows),
            vec![
                "work  3 agents · 1 needs you",
                "└─ zenith  /w/zenith",
                "   └─ · tab 1  title 1",
                "         idle · 2m  claude",
            ]
        );
        // The selection lands on the matching pane, not on the one that
        // needs you, which is hidden.
        let at = reselect(&rows, None).unwrap();
        assert_eq!(
            rows[at].target.as_ref().and_then(|t| t.pane.clone()),
            Some(("s".into(), 1))
        );
        // A selected pane that still matches stays selected.
        let picked = rows[at].target.clone();
        let again = rows_matching(&tree, "tab", false, false, NOW);
        let at = reselect(&again, picked.as_ref()).unwrap();
        assert_eq!(again[at].target, picked);
    }

    #[test]
    fn a_filter_shows_matching_folded_panes() {
        let (repos, now) = old_panes();
        let tree = fold(repos, now, &est());
        // Folded or not, `z` makes no difference.
        for show in [false, true] {
            assert_eq!(
                texts(&rows_matching(&tree, "PROBE", show, false, now)),
                vec![
                    "work  5 agents · 1 needs you",
                    "└─ ▾ 1 idle for more than a day",
                    "   └─ probe  /w/probe",
                    "      └─ · tab 3  title 3",
                    "            idle · 2d  claude",
                ]
            );
        }
        // A query on both sides: the repo shows in each part.
        let both = filter(&tree, "zenith");
        assert_eq!(shape(&both.repos), vec![("zenith".into(), vec![2, 4])]);
        assert_eq!(shape(&both.folded), vec![("zenith".into(), vec![1])]);
    }

    #[test]
    fn a_filter_with_no_match_says_so() {
        let tree = unfolded(sample());
        let rows = rows_matching(&tree, " nothing ", false, false, NOW);
        assert_eq!(
            texts(&rows),
            vec![
                "work  3 agents · 1 needs you",
                "└─ no pane matches \"nothing\"",
            ]
        );
        assert_eq!(reselect(&rows, None), None);
        // What you type never reaches the terminal as a control character.
        let rows = rows_matching(&tree, "\u{1b}[2J", false, false, NOW);
        assert!(!rows[1].text().chars().any(char::is_control));
    }

    #[test]
    fn an_empty_filter_shows_everything() {
        let (repos, now) = old_panes();
        let tree = fold(repos, now, &est());
        for query in ["", "   "] {
            assert_eq!(
                rows_matching(&tree, query, false, false, now),
                rows(&tree, false, false, now)
            );
        }
        assert_eq!(filter(&tree, ""), tree);
    }

    #[test]
    fn everything_folded_shows_only_the_fold_row() {
        let (mut repos, now) = old_panes();
        for repo in &mut repos {
            repo.panes.retain(|p| p.id == 1 || p.id == 3);
        }
        repos.retain(|r| !r.panes.is_empty());
        let tree = fold(repos, now, &est());
        assert!(tree.repos.is_empty());
        let rows = rows(&tree, false, false, now);
        let text: Vec<String> = rows.iter().map(Row::text).collect();
        assert_eq!(
            text,
            vec!["work  2 agents", "└─ ▸ 2 idle for more than a day"]
        );
        assert_eq!(reselect(&rows, None), None);
    }
}
