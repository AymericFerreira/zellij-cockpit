//! The JSON report of `cockpit-tree --json`: the tree's state, once, for
//! scripts and assistants.
//!
//! The schema is stable: `VERSION` changes only when a field is removed or
//! changes its meaning. New fields can appear in the same version. The
//! README lists the fields. This module only turns a read tree into the
//! report. The zellij and git calls live in `src/bin/tree.rs`.

use std::collections::HashMap;

use chrono::{SecondsFormat, TimeZone};
use serde::Serialize;

use crate::answer::Asked;
use crate::preview::{Dialog, Field, Form, FormCursor};
use crate::tree::{self, Status, Tree};

/// The version of the schema.
pub const VERSION: u32 = 1;

/// The whole report.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Report {
    pub version: u32,
    /// When the tree was read, RFC 3339 with the local offset.
    pub generated_at: String,
    pub generated_unix: u64,
    /// True when the waiting panes' dialogs were read (`--questions`).
    /// Without it, every `question` is null because nobody looked.
    pub questions_read: bool,
    pub sessions: Vec<Session>,
    pub repos: Vec<Repo>,
    pub panes: Vec<Pane>,
    /// Your open PRs on GitHub that no pane shows, from the list
    /// `cockpit-pr refresh` saves. The folded ones too.
    pub open_prs_without_pane: Vec<OpenPr>,
    /// When `cockpit-pr` last got the list from GitHub. Null when it never
    /// did: then nobody knows whether you have open PRs.
    pub open_prs_checked_at: Option<String>,
    pub open_prs_checked_unix: Option<u64>,
    /// How many open PRs GitHub had beyond the ones the list holds. They
    /// can be missing from `open_prs_without_pane`.
    pub open_prs_left_out: u64,
    pub errors: Vec<Error>,
}

/// A zellij session.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Session {
    pub name: String,
    /// False when its panes could not be read: see `errors`.
    pub read: bool,
    /// How many agent panes it has.
    pub pane_count: usize,
}

/// A repo, or a folder outside git, with agent panes in it.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Repo {
    pub name: String,
    pub path: String,
    /// The most urgent state of its panes, folded ones too.
    pub state: &'static str,
    pub pane_count: usize,
    /// How many of its panes are folded.
    pub folded_count: usize,
}

/// An agent pane.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Pane {
    pub session: String,
    pub tab: String,
    /// From 0, as zellij counts. Null when zellij does not say.
    pub tab_position: Option<u32>,
    pub pane_id: u32,
    /// The pane title, without the PR tag `cockpit-pr` adds.
    pub title: String,
    /// `claude`, `codex`, or the app zellij names.
    pub agent: String,
    /// `needs_you`, `failed`, `done`, `working`, `idle` or `unknown`.
    pub state: &'static str,
    /// Why, as zellij says it: "needs approval: permission prompt".
    pub state_text: String,
    /// You have not looked at the pane since its state changed.
    pub unseen: bool,
    /// When the state started. Null when zellij does not know.
    pub state_since: Option<String>,
    pub state_since_unix: Option<u64>,
    /// How long the pane has been in this state.
    pub state_seconds: Option<u64>,
    pub cwd: String,
    /// The `path` of its repo in `repos`.
    pub repo_path: String,
    /// The git branch checked out in `cwd`. Null outside git or on a
    /// detached HEAD.
    pub branch: Option<String>,
    /// The pane this command runs in.
    pub own_pane: bool,
    /// Idle for more than a day of weekdays: the text view hides it under `z`.
    pub folded: bool,
    /// Subagents and background tasks it reports as working.
    pub tasks: Vec<Task>,
    pub prs: Vec<Pr>,
    /// The numbered dialog the pane waits on. Only read for `needs_you`
    /// panes, and only with `--questions`.
    pub question: Option<Question>,
}

/// A subagent or background task.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Task {
    pub title: String,
    pub updated_at: String,
    pub updated_unix: u64,
}

/// A PR of a pane, from the tags of `cockpit-pr`.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Pr {
    pub number: u64,
    pub url: String,
    /// `owner/name`, from the URL.
    pub github_repo: Option<String>,
    /// The badges as the text view shows them, like `CI✓ ✓ready 💬2`.
    pub badges: String,
    /// False until `cockpit-pr` got an answer from GitHub. Until then, the
    /// fields below are null.
    pub checked: bool,
    /// `running`, `passed` or `failed`. Null without CI.
    pub ci: Option<&'static str>,
    /// `approved` or `changes_requested`. Null when no review decided yet.
    pub review: Option<&'static str>,
    /// Approved, and nothing blocks the merge.
    pub ready: Option<bool>,
    pub conflict: Option<bool>,
    pub draft: Option<bool>,
    /// Unresolved review threads, plus comments waiting for the author.
    pub comments: Option<u32>,
}

/// An open PR of yours that no pane shows.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct OpenPr {
    #[serde(flatten)]
    pub pr: Pr,
    pub title: String,
    /// GitHub's "last updated" time.
    pub updated_at: String,
    pub updated_unix: u64,
    /// No change for more than 30 days: the text view hides it under `z`.
    pub folded: bool,
}

/// A numbered dialog, like Claude Code's permission prompt, or one
/// question of a question form.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Question {
    /// What `cockpit-tree answer --seen` takes: it answers only while the
    /// pane shows this same question.
    pub id: String,
    /// The title, the command or the file, and the question, one per line.
    /// On a form, the question, or on its review tab the answers.
    pub lines: Vec<String>,
    pub choices: Vec<Choice>,
    /// The number of the choice the cursor is on. 0 when it is on none, like
    /// on a form's button.
    pub selected: usize,
    /// Null for a permission dialog.
    pub form: Option<FormInfo>,
    /// The question takes typed text: `cockpit-tree answer --text`.
    pub free_text: bool,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Choice {
    /// What to press, from 1.
    pub number: usize,
    pub text: String,
    /// The lines under it on a form, like its description. Null when none.
    pub detail: Option<String>,
    /// On a question with boxes, whether its box is checked. Else null.
    pub checked: Option<bool>,
}

/// Where a question is in its form.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct FormInfo {
    /// The tabs: one per question, then "Submit" when there are several.
    pub tabs: Vec<FormTab>,
    /// The open question, from 1, and how many there are. Null on the
    /// review tab.
    pub question: Option<usize>,
    pub questions: usize,
    /// The tab that lists the answers, with "Submit answers" and "Cancel".
    pub review: bool,
    /// The question takes several answers: a number checks or unchecks a
    /// box, and `--next` goes on.
    pub multi: bool,
    /// "Next", or "Submit" in a form with one question. Null without boxes.
    pub button: Option<String>,
    /// The cursor is on the button.
    pub on_button: bool,
    /// The text in the open "Type something else" field. Null when it is
    /// not open.
    pub text: Option<String>,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct FormTab {
    pub name: String,
    pub answered: bool,
}

/// Something that could not be read.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Error {
    /// Null when the sessions could not be listed at all.
    pub session: Option<String>,
    /// Set when only one pane could not be read.
    pub pane_id: Option<u32>,
    pub message: String,
}

/// How reading one session went.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRead {
    pub name: String,
    /// Why its panes could not be read.
    pub error: Option<String>,
}

/// What the report is made from, besides the tree.
pub struct Input<'a> {
    pub tree: &'a Tree,
    pub sessions: &'a [SessionRead],
    pub now_ms: u64,
    /// What the panes ask, by session and pane id. None when not asked for.
    pub questions: Option<&'a HashMap<(String, u32), Asked>>,
}

/// Build the report. `own` tells the pane this command runs in, and `branch`
/// the branch of a folder. Panes come in the order the tree shows them, the
/// folded ones last.
pub fn report<Tz: TimeZone>(
    input: &Input,
    tz: &Tz,
    own: impl Fn(&tree::Pane) -> bool,
    mut branch: impl FnMut(&str) -> Option<String>,
) -> Report
where
    Tz::Offset: std::fmt::Display,
{
    let Input {
        tree,
        sessions,
        now_ms,
        questions,
    } = *input;
    let checked = Some(tree.paneless.checked_ms).filter(|&ms| ms > 0);
    let folded_ids: Vec<(&str, u32)> = tree
        .folded
        .iter()
        .flat_map(|r| r.panes.iter().map(|p| (p.session.as_str(), p.id)))
        .collect();
    let panes: Vec<Pane> = tree
        .panes()
        .map(|(repo, p)| {
            let since = (p.since_ms > 0).then_some(p.since_ms);
            Pane {
                session: p.session.clone(),
                tab: p.tab.clone(),
                tab_position: p.tab_position,
                pane_id: p.id,
                title: p.title.clone(),
                agent: p.app.clone(),
                state: state(p.status),
                state_text: p.text.clone(),
                unseen: p.unseen,
                state_since: since.map(|ms| time(tz, ms)),
                state_since_unix: since.map(|ms| ms / 1000),
                state_seconds: since.map(|ms| now_ms.saturating_sub(ms) / 1000),
                cwd: p.cwd.clone(),
                repo_path: repo.path.clone(),
                branch: branch(&p.cwd),
                own_pane: own(p),
                folded: folded_ids.contains(&(p.session.as_str(), p.id)),
                tasks: p
                    .tasks
                    .iter()
                    .map(|t| Task {
                        title: t.title.clone(),
                        updated_at: time(tz, t.updated_ms),
                        updated_unix: t.updated_ms / 1000,
                    })
                    .collect(),
                prs: p.prs.iter().map(pr).collect(),
                question: questions
                    .and_then(|q| q.get(&(p.session.clone(), p.id)))
                    .and_then(question),
            }
        })
        .collect();
    Report {
        version: VERSION,
        generated_at: time(tz, now_ms),
        generated_unix: now_ms / 1000,
        questions_read: questions.is_some(),
        sessions: sessions
            .iter()
            .map(|s| Session {
                name: s.name.clone(),
                read: s.error.is_none(),
                pane_count: panes.iter().filter(|p| p.session == s.name).count(),
            })
            .collect(),
        repos: repos(tree),
        errors: sessions
            .iter()
            .filter_map(|s| {
                Some(Error {
                    session: Some(s.name.clone()),
                    pane_id: None,
                    message: s.error.clone()?,
                })
            })
            .collect(),
        panes,
        open_prs_without_pane: tree
            .paneless
            .prs
            .iter()
            .map(|p| (p, false))
            .chain(tree.paneless.folded.iter().map(|p| (p, true)))
            .map(|(p, folded)| OpenPr {
                pr: pr(&p.pr),
                title: p.title.clone(),
                updated_at: time(tz, p.updated_ms),
                updated_unix: p.updated_ms / 1000,
                folded,
            })
            .collect(),
        open_prs_checked_at: checked.map(|ms| time(tz, ms)),
        open_prs_checked_unix: checked.map(|ms| ms / 1000),
        open_prs_left_out: tree.paneless.left_out,
    }
}

/// The report when the sessions could not even be listed.
pub fn failed<Tz: TimeZone>(now_ms: u64, tz: &Tz, questions: bool, message: String) -> Report
where
    Tz::Offset: std::fmt::Display,
{
    let tree = Tree::default();
    let input = Input {
        tree: &tree,
        sessions: &[],
        now_ms,
        questions: None,
    };
    let mut report = report(&input, tz, |_| false, |_| None);
    report.questions_read = questions;
    report.errors.push(Error {
        session: None,
        pane_id: None,
        message,
    });
    report
}

/// Each repo once, in the order the tree shows it: the folded panes of a
/// repo join its entry, and a repo with only folded panes comes last.
fn repos(tree: &Tree) -> Vec<Repo> {
    let mut out: Vec<Repo> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for (repo, is_folded) in tree
        .repos
        .iter()
        .map(|r| (r, false))
        .chain(tree.folded.iter().map(|r| (r, true)))
    {
        let i = *at.entry(repo.path.as_str()).or_insert_with(|| {
            out.push(Repo {
                name: repo.name.clone(),
                path: repo.path.clone(),
                state: state(Status::Idle),
                pane_count: 0,
                folded_count: 0,
            });
            out.len() - 1
        });
        let entry = &mut out[i];
        entry.pane_count += repo.panes.len();
        if is_folded {
            entry.folded_count += repo.panes.len();
        }
        let urgent = repo.status().min(parse_state(entry.state));
        entry.state = state(urgent);
    }
    out
}

/// The state's name in the report.
pub fn state(status: Status) -> &'static str {
    match status {
        Status::NeedsYou => "needs_you",
        Status::Failed => "failed",
        Status::Done => "done",
        Status::Working => "working",
        Status::Unknown => "unknown",
        Status::Idle => "idle",
    }
}

fn parse_state(name: &str) -> Status {
    [
        Status::NeedsYou,
        Status::Failed,
        Status::Done,
        Status::Working,
        Status::Unknown,
        Status::Idle,
    ]
    .into_iter()
    .find(|s| state(*s) == name)
    .unwrap_or(Status::Idle)
}

fn time<Tz: TimeZone>(tz: &Tz, ms: u64) -> String
where
    Tz::Offset: std::fmt::Display,
{
    tz.timestamp_millis_opt(ms as i64)
        .single()
        .map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, false))
        .unwrap_or_default()
}

/// A PR, with its badges read back into fields. The badges are the ones
/// `pr::summarize` makes.
fn pr(pr: &crate::pr::Pr) -> Pr {
    let known = pr.checked || !pr.badges.is_empty();
    let badges: Vec<&str> = pr.badges.split_whitespace().collect();
    let has = |b: &str| badges.contains(&b);
    let ci = if has("CI✓") {
        Some("passed")
    } else if has("CI✗") {
        Some("failed")
    } else if has("CI…") {
        Some("running")
    } else {
        None
    };
    let review = if has("✓ready") || has("✓approved") {
        Some("approved")
    } else if has("✗changes") {
        Some("changes_requested")
    } else {
        None
    };
    let comments = badges
        .iter()
        .find_map(|b| b.strip_prefix("💬")?.parse().ok())
        .unwrap_or(0);
    let when = |value| known.then_some(value);
    Pr {
        number: pr.number,
        url: pr.url.clone(),
        github_repo: pr.repo().map(|(owner, name)| format!("{owner}/{name}")),
        badges: pr.badges.clone(),
        checked: pr.checked,
        ci: ci.filter(|_| known),
        review: review.filter(|_| known),
        ready: when(has("✓ready")),
        conflict: when(has("⚠conflict")),
        draft: when(has("draft")),
        comments: known.then_some(comments),
    }
}

/// The question of a pane, for the report and for `cockpit-tree question`.
/// None for a form that cockpit cannot read.
pub fn question(asked: &Asked) -> Option<Question> {
    match asked {
        Asked::Dialog(dialog) => Some(dialog_question(dialog)),
        Asked::Form(form) => Some(form_question(form)),
        Asked::UnknownForm => None,
    }
}

fn dialog_question(dialog: &Dialog) -> Question {
    Question {
        id: dialog.id(),
        lines: dialog.lines.clone(),
        choices: dialog
            .choices
            .iter()
            .enumerate()
            .map(|(i, text)| Choice {
                number: i + 1,
                text: text.clone(),
                detail: None,
                checked: None,
            })
            .collect(),
        selected: dialog.selected + 1,
        form: None,
        free_text: false,
    }
}

fn form_question(form: &Form) -> Question {
    let questions = if form.tabs.len() > 1 {
        form.tabs.len() - 1
    } else {
        1
    };
    Question {
        id: form.id.clone(),
        lines: form.question.clone(),
        choices: form
            .choices
            .iter()
            .enumerate()
            .map(|(i, c)| Choice {
                number: i + 1,
                text: c.text.clone(),
                detail: (!c.detail.is_empty()).then(|| c.detail.join(" ")),
                checked: c.checked,
            })
            .collect(),
        selected: match form.cursor {
            FormCursor::Choice(i) => i + 1,
            _ => 0,
        },
        form: Some(FormInfo {
            tabs: form
                .tabs
                .iter()
                .map(|t| FormTab {
                    name: t.name.clone(),
                    answered: t.answered,
                })
                .collect(),
            question: form.number().map(|(n, _)| n),
            questions,
            review: form.review,
            multi: form.multi,
            button: form.button.clone(),
            on_button: form.cursor == FormCursor::Button,
            text: match &form.field {
                Field::Closed => None,
                Field::Empty => Some(String::new()),
                Field::Text(text) => Some(text.clone()),
                Field::Unknown => Some(crate::preview::OTHER.to_owned()),
            },
        }),
        free_text: form.free_text(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pr::{Known, PaneTag, summarize};
    use serde_json::json;

    /// 2026-12-02 10:00:00 in Montreal (UTC-5).
    const NOW: u64 = 1_796_223_600_000;

    fn montreal() -> chrono::FixedOffset {
        chrono::FixedOffset::west_opt(5 * 3600).unwrap()
    }

    fn pane_json(id: u32, tab: u32, cwd: &str, status: &str, ago_ms: u64) -> serde_json::Value {
        json!({
            "id": id, "is_plugin": false, "exited": false,
            "title": format!("title {id}"), "tab_name": format!("tab {tab}"), "tab_position": tab,
            "pane_cwd": cwd, "pane_command": "claude",
            "attention": {"status": status, "text": if status == "NeedsYou" { "needs approval: permission prompt" } else { "" },
                          "changed_ms": NOW - ago_ms, "seen": status != "Done"},
            "program_status": [{"state": status, "app": "claude-code", "updated_ms": NOW - ago_ms}]
        })
    }

    /// Three panes in one session: one waits with a PR, one is done in a
    /// worktree folder, one is idle for days and folds.
    fn sample() -> (Tree, Vec<SessionRead>) {
        let mut needs = pane_json(3, 1, "/w/api", "NeedsYou", 780_000);
        needs["title"] = json!("#453 Fix login");
        needs["program_status"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "t1", "state": "Working", "title": "Run the tests", "updated_ms": NOW - 60_000}));
        let done = pane_json(4, 2, "/w/web", "Done", 60_000);
        let old = pane_json(7, 0, "/w/api", "Idle", 5 * 24 * 3600 * 1000);
        let mut pr = crate::pr::Pr::new("https://github.com/you/api/pull/453".into(), 453);
        pr.badges = "CI✗ ✓approved 💬2 ⚠conflict".into();
        pr.checked = true;
        let fresh = crate::pr::Pr::new("https://github.com/you/api/pull/454".into(), 454);
        let tags = vec![PaneTag {
            session: "work".into(),
            pane: 3,
            base: "Fix login".into(),
            prs: vec![pr, fresh],
            applied: "#453 Fix login".into(),
            ..Default::default()
        }];
        let panes = tree::panes("work", &json!([needs, done, old]), &tags, NOW);
        let repos = tree::group(panes, |cwd| Some(cwd.to_owned()));
        let sessions = vec![
            SessionRead {
                name: "work".into(),
                error: None,
            },
            SessionRead {
                name: "broken".into(),
                error: Some("cannot read session broken: timed out".into()),
            },
        ];
        let mut tree = tree::fold(repos, NOW, &montreal());
        // #453 shows under its pane. #500 has no pane, and #20 had no
        // change for 40 days.
        let open = |n: u64, badges: &str, days: u64| crate::pr::OpenPr {
            pr: crate::pr::Pr {
                badges: badges.into(),
                checked: true,
                ..crate::pr::Pr::new(format!("https://github.com/you/api/pull/{n}"), n)
            },
            repo: "you/api".into(),
            title: format!("title {n}"),
            updated_ms: NOW - days * 24 * 3600 * 1000,
        };
        let list = crate::pr::OpenPrs {
            checked_ms: NOW,
            asked_ms: NOW,
            total: 3,
            prs: vec![
                open(453, "CI✗", 0),
                open(500, "CI✓ ✓ready", 1),
                open(20, "draft", 40),
            ],
            ..Default::default()
        };
        tree::add_open_prs(&mut tree, &list, NOW);
        (tree, sessions)
    }

    fn build(questions: Option<&HashMap<(String, u32), Asked>>) -> serde_json::Value {
        let (tree, sessions) = sample();
        let input = Input {
            tree: &tree,
            sessions: &sessions,
            now_ms: NOW,
            questions,
        };
        let report = report(
            &input,
            &montreal(),
            |p| p.id == 4,
            |cwd| (cwd == "/w/api").then(|| "main".to_owned()),
        );
        serde_json::to_value(report).unwrap()
    }

    #[test]
    fn the_report_of_a_fixed_tree() {
        let got = build(None);
        let head = json!({
            "version": 1,
            "generated_at": "2026-12-02T10:00:00-05:00",
            "generated_unix": 1_796_223_600u64,
            "questions_read": false,
            "sessions": [
                {"name": "work", "read": true, "pane_count": 3},
                {"name": "broken", "read": false, "pane_count": 0}
            ],
            "repos": [
                {"name": "api", "path": "/w/api", "state": "needs_you", "pane_count": 2, "folded_count": 1},
                {"name": "web", "path": "/w/web", "state": "done", "pane_count": 1, "folded_count": 0}
            ],
            "errors": [
                {"session": "broken", "pane_id": null,
                 "message": "cannot read session broken: timed out"}
            ]
        });
        let waiting = json!({
            "session": "work", "tab": "tab 1", "tab_position": 1, "pane_id": 3,
            "title": "Fix login", "agent": "claude",
            "state": "needs_you", "state_text": "needs approval: permission prompt",
            "unseen": false,
            "state_since": "2026-12-02T09:47:00-05:00",
            "state_since_unix": 1_796_222_820u64, "state_seconds": 780,
            "cwd": "/w/api", "repo_path": "/w/api", "branch": "main",
            "own_pane": false, "folded": false,
            "tasks": [{"title": "Run the tests",
                       "updated_at": "2026-12-02T09:59:00-05:00",
                       "updated_unix": 1_796_223_540u64}],
            "prs": [],
            "question": null
        });
        let prs = json!([
            {"number": 453, "url": "https://github.com/you/api/pull/453",
             "github_repo": "you/api", "badges": "CI✗ ✓approved 💬2 ⚠conflict",
             "checked": true, "ci": "failed", "review": "approved",
             "ready": false, "conflict": true, "draft": false, "comments": 2},
            {"number": 454, "url": "https://github.com/you/api/pull/454",
             "github_repo": "you/api", "badges": "", "checked": false,
             "ci": null, "review": null, "ready": null,
             "conflict": null, "draft": null, "comments": null}
        ]);
        let done = json!({
            "session": "work", "tab": "tab 2", "tab_position": 2, "pane_id": 4,
            "title": "title 4", "agent": "claude",
            "state": "done", "state_text": "", "unseen": true,
            "state_since": "2026-12-02T09:59:00-05:00",
            "state_since_unix": 1_796_223_540u64, "state_seconds": 60,
            "cwd": "/w/web", "repo_path": "/w/web", "branch": null,
            "own_pane": true, "folded": false,
            "tasks": [], "prs": [], "question": null
        });
        let old = json!({
            "session": "work", "tab": "tab 0", "tab_position": 0, "pane_id": 7,
            "title": "title 7", "agent": "claude",
            "state": "idle", "state_text": "", "unseen": false,
            "state_since": "2026-11-27T10:00:00-05:00",
            "state_since_unix": 1_795_791_600u64, "state_seconds": 432_000,
            "cwd": "/w/api", "repo_path": "/w/api", "branch": "main",
            "own_pane": false, "folded": true,
            "tasks": [], "prs": [], "question": null
        });
        let mut want = head;
        let mut waiting = waiting;
        waiting["prs"] = prs;
        want["panes"] = json!([waiting, done, old]);
        want["open_prs_without_pane"] = json!([
            {"number": 500, "url": "https://github.com/you/api/pull/500",
             "github_repo": "you/api", "badges": "CI✓ ✓ready", "checked": true,
             "ci": "passed", "review": "approved", "ready": true,
             "conflict": false, "draft": false, "comments": 0,
             "title": "title 500",
             "updated_at": "2026-12-01T10:00:00-05:00",
             "updated_unix": 1_796_137_200u64, "folded": false},
            {"number": 20, "url": "https://github.com/you/api/pull/20",
             "github_repo": "you/api", "badges": "draft", "checked": true,
             "ci": null, "review": null, "ready": false,
             "conflict": false, "draft": true, "comments": 0,
             "title": "title 20",
             "updated_at": "2026-10-23T10:00:00-05:00",
             "updated_unix": 1_792_767_600u64, "folded": true}
        ]);
        want["open_prs_checked_at"] = json!("2026-12-02T10:00:00-05:00");
        want["open_prs_checked_unix"] = json!(1_796_223_600u64);
        want["open_prs_left_out"] = json!(0);
        assert_eq!(got, want);
    }

    #[test]
    fn a_read_question_shows_on_its_pane() {
        let screen = "\
────────────────────────────────
 Bash command

   rm -rf build

 Do you want to proceed?
 ❯ 1. Yes
   2. No, and tell Claude what to do differently (esc)

 Esc to cancel
";
        let dialog = crate::preview::dialog(screen).unwrap();
        let id = dialog.id();
        let read = HashMap::from([(("work".to_owned(), 3), Asked::Dialog(dialog))]);
        let got = build(Some(&read));
        assert_eq!(got["questions_read"], json!(true));
        assert_eq!(
            got["panes"][0]["question"],
            json!({
                "id": id,
                "lines": ["Bash command", "rm -rf build", "Do you want to proceed?"],
                "choices": [
                    {"number": 1, "text": "Yes", "detail": null, "checked": null},
                    {"number": 2, "text": "No, and tell Claude what to do differently (esc)",
                     "detail": null, "checked": null}
                ],
                "selected": 1,
                "form": null,
                "free_text": false
            })
        );
        assert_eq!(got["panes"][1]["question"], json!(null));
    }

    #[test]
    fn a_read_form_shows_its_question_tabs_and_boxes() {
        let screen = include_str!("testdata/form3-checked-claude-2.1.354-title-rule.ansi");
        let form = crate::preview::form(screen).unwrap();
        let id = form.id.clone();
        let read = HashMap::from([
            (("work".to_owned(), 3), Asked::Form(form)),
            (("work".to_owned(), 1), Asked::UnknownForm),
        ]);
        let got = build(Some(&read));
        assert_eq!(
            got["panes"][0]["question"],
            json!({
                "id": id,
                "lines": ["Which pizza toppings do you want? Pick all that apply."],
                "choices": [
                    {"number": 1, "text": "Cheese", "detail": "Cheese topping.", "checked": true},
                    {"number": 2, "text": "Olives", "detail": "Olives topping.", "checked": false},
                    {"number": 3, "text": "Ham", "detail": "Ham topping.", "checked": true},
                    {"number": 4, "text": "Type something else", "detail": null, "checked": false}
                ],
                "selected": 1,
                "form": {
                    "tabs": [
                        {"name": "Color", "answered": true},
                        {"name": "Toppings", "answered": true},
                        {"name": "Size", "answered": false},
                        {"name": "Submit", "answered": false}
                    ],
                    "question": 2,
                    "questions": 3,
                    "review": false,
                    "multi": true,
                    "button": "Next",
                    "on_button": false,
                    "text": null
                },
                "free_text": false
            })
        );
        // A form cockpit cannot read: no question.
        assert_eq!(got["panes"][1]["question"], json!(null));
    }

    #[test]
    fn a_pane_with_an_unknown_time_has_null_times() {
        let mut p = pane_json(1, 0, "/w/a", "Working", 0);
        p["attention"]["changed_ms"] = json!(0);
        let panes = tree::panes("s", &json!([p]), &[], NOW);
        let tree = tree::fold(tree::group(panes, |_| None), NOW, &montreal());
        let input = Input {
            tree: &tree,
            sessions: &[],
            now_ms: NOW,
            questions: None,
        };
        let got = serde_json::to_value(report(&input, &montreal(), |_| false, |_| None)).unwrap();
        let pane = &got["panes"][0];
        assert_eq!(
            (
                &pane["state_since"],
                &pane["state_since_unix"],
                &pane["state_seconds"]
            ),
            (&json!(null), &json!(null), &json!(null))
        );
    }

    #[test]
    fn a_failed_read_is_one_error_and_no_pane() {
        let got = serde_json::to_value(failed(
            NOW,
            &montreal(),
            true,
            "cannot list the zellij sessions: no server".into(),
        ))
        .unwrap();
        assert_eq!(got["panes"], json!([]));
        assert_eq!(got["sessions"], json!([]));
        assert_eq!(got["questions_read"], json!(true));
        // No list was read: null says nobody knows, an empty list alone would not.
        assert_eq!(got["open_prs_without_pane"], json!([]));
        assert_eq!(got["open_prs_checked_at"], json!(null));
        assert_eq!(got["open_prs_checked_unix"], json!(null));
        assert_eq!(
            got["errors"],
            json!([{"session": null, "pane_id": null,
                    "message": "cannot list the zellij sessions: no server"}])
        );
    }

    /// The badges `pr::summarize` makes read back into the same facts, so
    /// the two cannot drift apart.
    #[test]
    fn badges_from_summarize_read_back() {
        let base = json!({
            "state": "OPEN", "isDraft": false, "mergeable": "MERGEABLE",
            "mergeStateStatus": "CLEAN", "reviewDecision": "APPROVED",
            "author": {"login": "me"},
            "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]},
            "reviewThreads": {"nodes": [{"isResolved": false}]},
            "comments": {"nodes": []}
        });
        let read = |pr: serde_json::Value| {
            let mut p = crate::pr::Pr::new("https://github.com/o/r/pull/1".into(), 1);
            p.badges = summarize(&pr, &Known::default()).unwrap().badges;
            p.checked = true;
            let got = super::pr(&p);
            (
                got.ci,
                got.review,
                got.ready,
                got.conflict,
                got.draft,
                got.comments,
            )
        };
        assert_eq!(
            read(base.clone()),
            (
                Some("passed"),
                Some("approved"),
                Some(true),
                Some(false),
                Some(false),
                Some(1)
            )
        );
        let mut changes = base.clone();
        changes["reviewDecision"] = json!("CHANGES_REQUESTED");
        changes["mergeable"] = json!("CONFLICTING");
        changes["isDraft"] = json!(true);
        changes["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = json!("PENDING");
        changes["reviewThreads"] = json!({"nodes": []});
        assert_eq!(
            read(changes),
            (
                Some("running"),
                Some("changes_requested"),
                Some(false),
                Some(true),
                Some(true),
                Some(0)
            )
        );
        let mut failing = base;
        failing["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = json!("FAILURE");
        failing["reviewDecision"] = json!("REVIEW_REQUIRED");
        assert_eq!(
            read(failing),
            (
                Some("failed"),
                None,
                Some(false),
                Some(false),
                Some(false),
                Some(1)
            )
        );
    }
}
