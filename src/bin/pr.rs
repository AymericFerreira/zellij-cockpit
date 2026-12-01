//! cockpit-pr: put the PR number in the name of the pane that opened it.
//!
//! Called by Claude Code hooks (see `assets/cockpit-hooks.json`):
//!
//! - `cockpit-pr opened`: PostToolUse and PostToolUseFailure on Bash. Reads the hook JSON on stdin.
//!   If the command ran `gh pr create`, it finds the PR URL in the output and
//!   renames the pane to `#438 · <title>`.
//! - `cockpit-pr refresh`: Stop. Checks every tagged pane with `gh pr view`.
//!   When all PRs of a pane are merged or closed, the pane gets its old name back.
//!
//! It never fails the hook: errors go to `~/.cache/zellij-cockpit/pr.log`.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use zellij_cockpit::pr::{self, PaneTag};

/// Ask `gh` about a PR at most this often, so a busy session does not spam GitHub.
const CHECK_EVERY_SECS: u64 = 60;

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("opened") => opened(),
        Some("refresh") => refresh(),
        _ => {
            eprintln!("usage: cockpit-pr opened|refresh");
            std::process::exit(2);
        }
    }
}

fn opened() {
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return;
    }
    let Ok(hook) = serde_json::from_str::<Value>(&input) else {
        return;
    };
    let command = hook["tool_input"]["command"].as_str().unwrap_or("");
    if !pr::is_pr_create(command) {
        return;
    }
    // PostToolUse puts the output in `tool_response`. PostToolUseFailure puts it
    // in `error`, for example "a pull request for branch ... already exists: <url>".
    // Never search `tool_input`: the PR body can link to other PRs.
    let output = format!("{}\n{}", hook["tool_response"], hook["error"]);
    let Some(found) = pr::last_pr_url(&output) else {
        log(&format!(
            "{}/{}: gh pr create ran, but no PR URL in its output",
            std::env::var("ZELLIJ_SESSION_NAME").unwrap_or_default(),
            std::env::var("ZELLIJ_PANE_ID").unwrap_or_default(),
        ));
        return;
    };
    let (Some(session), Some(pane)) = (
        std::env::var("ZELLIJ_SESSION_NAME").ok(),
        std::env::var("ZELLIJ_PANE_ID")
            .ok()
            .and_then(|p| p.parse::<u32>().ok()),
    ) else {
        return;
    };

    let path = pr::tag_path(&pr::tags_dir(), &session, pane);
    let mut tag = match pr::load(&path) {
        Some(tag) => tag,
        None => {
            let Some(title) = pane_title(&session, pane) else {
                log(&format!("{session}/{pane}: cannot read the pane title"));
                return;
            };
            PaneTag {
                session: session.clone(),
                pane,
                base: title,
                ..Default::default()
            }
        }
    };
    if !tag.add(found.clone()) {
        return;
    }
    tag.applied = tag.name();
    if rename(&session, pane, &tag.applied) {
        let _ = pr::save(&path, &tag);
        log(&format!(
            "{session}/{pane}: tagged {} -> {:?}",
            found.url, tag.applied
        ));
    }
}

fn refresh() {
    let Ok(entries) = fs::read_dir(pr::tags_dir()) else {
        return;
    };
    let now = now();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(mut tag) = pr::load(&path) else {
            let _ = fs::remove_file(&path);
            continue;
        };
        if now.saturating_sub(tag.checked_at) < CHECK_EVERY_SECS {
            continue;
        }

        // Is the pane still there, with our name on it?
        match panes(&tag.session) {
            Some(list) => match title_in(&list, tag.pane) {
                Some(title) if title == tag.applied => {}
                _ => {
                    log(&format!(
                        "{}/{}: pane gone or renamed, dropping the tag",
                        tag.session, tag.pane
                    ));
                    let _ = fs::remove_file(&path);
                    continue;
                }
            },
            None => {
                if !session_exists(&tag.session) {
                    log(&format!("{}: session gone, dropping the tag", tag.session));
                    let _ = fs::remove_file(&path);
                }
                continue;
            }
        }

        let before = tag.prs.len();
        tag.prs.retain(|p| match pr_state(&p.url) {
            Some(state) if pr::is_finished(&state) => {
                log(&format!(
                    "{}/{}: {} is {}",
                    tag.session,
                    tag.pane,
                    p.url,
                    state.trim()
                ));
                false
            }
            _ => true, // open, or gh failed: keep the tag
        });
        tag.checked_at = now;

        if tag.prs.is_empty() {
            if zellij(
                &tag.session,
                &["undo-rename-pane", "--pane-id", &tag.pane.to_string()],
            )
            .is_some()
            {
                let _ = fs::remove_file(&path);
            }
        } else if tag.prs.len() != before {
            let name = tag.name();
            if rename(&tag.session, tag.pane, &name) {
                tag.applied = name;
            }
            let _ = pr::save(&path, &tag);
        } else {
            let _ = pr::save(&path, &tag);
        }
    }
}

fn rename(session: &str, pane: u32, name: &str) -> bool {
    zellij(
        session,
        &["rename-pane", "--pane-id", &pane.to_string(), name],
    )
    .is_some()
}

fn pane_title(session: &str, pane: u32) -> Option<String> {
    title_in(&panes(session)?, pane)
}

fn panes(session: &str) -> Option<Vec<Value>> {
    serde_json::from_str(&zellij(session, &["list-panes", "--json"])?).ok()
}

fn title_in(panes: &[Value], pane: u32) -> Option<String> {
    panes
        .iter()
        .find(|p| p["id"].as_u64() == Some(pane as u64) && p["is_plugin"].as_bool() == Some(false))
        .and_then(|p| p["title"].as_str())
        .map(str::to_owned)
}

fn session_exists(session: &str) -> bool {
    run("zellij", &["list-sessions", "--short", "--no-formatting"])
        .map(|out| out.lines().any(|l| l.trim() == session))
        .unwrap_or(true) // when unsure, keep the tag
}

fn pr_state(url: &str) -> Option<String> {
    run(
        "gh",
        &["pr", "view", url, "--json", "state", "--jq", ".state"],
    )
}

/// `zellij --session <s> action <args>`. Stdout on success.
fn zellij(session: &str, args: &[&str]) -> Option<String> {
    let mut full = vec!["--session", session, "action"];
    full.extend_from_slice(args);
    run("zellij", &full)
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        log(&format!(
            "{program} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn log(msg: &str) {
    let path = pr::cache_dir().join("pr.log");
    let _ = fs::create_dir_all(pr::cache_dir());
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(
            f,
            "{} {msg}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        );
    }
}
