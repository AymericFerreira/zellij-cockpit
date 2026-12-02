//! The session tree: every coding-agent pane, grouped by repo.
//!
//! zellij 0.46 tracks what each pane is doing (`attention` and
//! `program_status` in `zellij action list-panes --json`), and Claude Code
//! reports into it. This module turns that JSON, plus the PR tags of
//! `cockpit-pr`, into a tree. The zellij and git calls live in
//! `src/bin/tree.rs`.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::pr::{PaneTag, Pr};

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
    Idle,
}

impl Status {
    fn parse(s: &str) -> Status {
        match s {
            "NeedsYou" => Status::NeedsYou,
            "Failed" => Status::Failed,
            "Done" => Status::Done,
            "Working" => Status::Working,
            _ => Status::Idle,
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
            // it. Renamed by hand, the pane drops the tag, like cockpit-pr does.
            let tag = tag.filter(|t| p["title"].as_str() == Some(t.applied.as_str()));
            let title = match tag {
                Some(t) => t.base.clone(),
                None => p["title"].as_str().unwrap_or("").to_owned(),
            };
            Some(Pane {
                session: session.to_owned(),
                id,
                tab: p["tab_name"].as_str().unwrap_or("").to_owned(),
                title: one_line(&title),
                cwd: p["pane_cwd"].as_str().unwrap_or("").to_owned(),
                app,
                status: Status::parse(attention["status"].as_str().unwrap_or("")),
                text: one_line(attention["text"].as_str().unwrap_or("")),
                since_ms: attention["changed_ms"].as_u64().unwrap_or(0),
                unseen: attention["seen"].as_bool() == Some(false),
                tasks,
                prs: tag.map(|t| t.prs.clone()).unwrap_or_default(),
            })
        })
        .collect()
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
            Repo { name, path, panes }
        })
        .collect();
    repos.sort_by(|a, b| {
        (a.status(), a.name.to_lowercase()).cmp(&(b.status(), b.name.to_lowercase()))
    });
    repos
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
}

/// A span of `text`, without control characters. Titles and status texts
/// come from the programs in the panes: an escape sequence in them must not
/// reach the terminal, where it could redraw the tree or change the terminal.
fn span(text: impl Into<String>, tone: Tone) -> Span {
    let text: String = text.into();
    Span {
        text: crate::preview::printable(&text),
        tone,
    }
}

/// What a row leads to when you pick it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub session: String,
    pub pane: u32,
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

/// The whole tree as rows. `many_sessions` adds the session name to each
/// pane, which only matters when there is more than one.
pub fn rows(repos: &[Repo], many_sessions: bool, now_ms: u64) -> Vec<Row> {
    let mut out = Vec::new();
    let panes: Vec<&Pane> = repos.iter().flat_map(|r| &r.panes).collect();
    let needs = panes
        .iter()
        .filter(|p| p.status == Status::NeedsYou)
        .count();
    let agents = if panes.len() == 1 { "agent" } else { "agents" };
    let mut head = vec![
        span("work", Tone::Bold),
        span(format!("  {} {agents}", panes.len()), Tone::Plain),
    ];
    if needs > 0 {
        let verb = if needs == 1 { "needs" } else { "need" };
        head.push(span(" · ", Tone::Plain));
        head.push(span(format!("{needs} {verb} you"), Tone::RedBold));
    }
    out.push(Row {
        spans: head,
        target: None,
    });
    if panes.is_empty() {
        out.push(Row {
            spans: vec![
                span("└─ ", Tone::Plain),
                span("no coding agent is running in zellij", Tone::Dim),
            ],
            target: None,
        });
    }

    for (r, repo) in repos.iter().enumerate() {
        let (branch, stem) = guides(r + 1 == repos.len());
        out.push(Row {
            spans: vec![
                span(format!("{branch} "), Tone::Plain),
                span(&repo.name, Tone::Bold),
                span("  ", Tone::Plain),
                span(&repo.path, Tone::Dim),
            ],
            target: None,
        });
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
                    session: pane.session.clone(),
                    pane: pane.id,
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
            for task in &pane.tasks {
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
                let mut spans = vec![
                    span(&indent, Tone::Plain),
                    span("PR ", Tone::Magenta),
                    span(format!("#{}", pr.number), Tone::MagentaBold),
                ];
                if !pr.badges.is_empty() {
                    spans.push(span(format!(" {}", pr.badges), Tone::Plain));
                }
                spans.push(span("  ", Tone::Plain));
                spans.push(span(&pr.url, Tone::Dim));
                out.push(Row {
                    spans,
                    target: target(Some(pr.url.clone())),
                });
            }
        }
    }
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
        Status::Idle => ("·", Tone::Dim),
    }
}

/// "needs you: permission prompt · 12m  claude".
fn state_spans(pane: &Pane, now_ms: u64) -> Vec<Span> {
    let (word, tone) = match pane.status {
        Status::NeedsYou => ("needs you", Tone::RedBold),
        Status::Failed => ("failed", Tone::Red),
        Status::Done if pane.unseen => ("done, not seen yet", Tone::Green),
        Status::Done => ("done", Tone::Green),
        Status::Working => ("working", Tone::Yellow),
        Status::Idle => ("idle", Tone::Dim),
    };
    let mut spans = vec![span(word, tone)];
    let text = pane
        .text
        .strip_prefix("needs approval: ")
        .unwrap_or(&pane.text);
    // zellij's text is often just the state again: "working", "done".
    if !text.is_empty() && !["working", "done", "failed", "idle"].contains(&text) {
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
    fn a_merged_pr_leaves_the_tree() {
        use crate::pr::PrStatus;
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
            rows(&repos, false, NOW)
                .iter()
                .map(Row::text)
                .filter(|t| t.contains("PR #"))
                .collect()
        };
        assert_eq!(pr_rows(&tag).len(), 2);
        // #438 is merged. The refresh drops it, but has not renamed the pane yet.
        let finished = PrStatus {
            finished: true,
            badges: String::new(),
        };
        let merged = HashMap::from([(tag.prs[0].url.clone(), finished.clone())]);
        tag.apply(&merged);
        let left = pr_rows(&tag);
        assert_eq!(left.len(), 1);
        assert!(left[0].contains("PR #441"));
        // #441 is closed: no PR row is left.
        let closed = HashMap::from([(tag.prs[0].url.clone(), finished)]);
        tag.apply(&closed);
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
    fn rows_read_like_the_tree() {
        let text: Vec<String> = rows(&sample(), false, NOW).iter().map(Row::text).collect();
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
    fn only_panes_and_prs_can_be_selected() {
        let rows = rows(&sample(), true, NOW);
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
        let before = rows(&sample(), false, NOW);
        let picked = before[step(&before, reselect(&before, None), true).unwrap()]
            .target
            .clone();
        // The pane that needed you is answered and moves down the list.
        let mut repos = sample();
        repos[0].panes.reverse();
        let after = rows(&repos, false, NOW);
        let at = reselect(&after, picked.as_ref()).unwrap();
        assert_eq!(after[at].target, picked);
        // A target that is gone falls back to the first selectable row.
        let gone = Target {
            session: "s".into(),
            pane: 99,
            url: None,
        };
        assert_eq!(reselect(&rows(&[], false, NOW), Some(&gone)), None);
    }

    #[test]
    fn state_text_that_repeats_the_state_is_dropped() {
        let list = json!([pane_json(1, "/w/a", "Working", "working")]);
        let mut repos = group(panes("s", &list, &[], NOW), |c| Some(c.to_owned()));
        repos[0].panes[0].tasks.push(Task {
            title: "x".repeat(100),
            updated_ms: NOW,
        });
        let text: Vec<String> = rows(&repos, false, NOW).iter().map(Row::text).collect();
        assert_eq!(text[3], "         working · 2m  claude");
        assert_eq!(text[4], format!("         ↳ {}…  0s", "x".repeat(71)));
    }

    #[test]
    fn control_characters_never_reach_the_terminal() {
        let mut p = pane_json(1, "/w/a", "NeedsYou", "needs approval: \u{1b}[2Jgone");
        p["title"] = json!("evil\u{1b}]0;new title\u{7}");
        let repos = group(panes("s", &json!([p]), &[], NOW), |c| Some(c.to_owned()));
        for row in rows(&repos, false, NOW) {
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
}
