//! cockpit-pr: put the PR number in the name of the pane that opened it.
//!
//! Called by Claude Code hooks (see `assets/cockpit-hooks.json`):
//!
//! - `cockpit-pr opened`: PostToolUse and PostToolUseFailure on Bash.
//!   Reads the hook JSON on stdin. If the command ran `gh pr create`, it finds
//!   the PR URL in the output and renames the pane to `#438 · <title>`.
//! - `cockpit-pr refresh`: Stop. Checks every tagged PR on GitHub and shows its
//!   state in the name: `#438 CI✓ 💬2 · <title>`. When all PRs of a pane are
//!   merged or closed, the pane gets its old name back.
//! - `cockpit-pr watch`: runs `refresh` in a loop while any pane is tagged, so
//!   CI results show up even when no Claude session is busy. `opened` and
//!   `refresh` start it; only one runs at a time, and it stops when no tag is left.
//!
//! Every read-modify-write of a tag file runs under `pr::Lock`. The slow `gh`
//! calls run outside the lock, so a refresh never makes `opened` wait on GitHub.
//!
//! It never fails the hook: problems go to `~/.cache/zellij-cockpit/pr.log`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use zellij_cockpit::pr::{self, PaneTag};

/// Ask `gh` about a pane's PRs at most this often, so a busy session does not spam GitHub.
const CHECK_EVERY_SECS: u64 = 60;
const ZELLIJ_TIMEOUT: Duration = Duration::from_secs(5);
const GH_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the watcher sleeps between two refreshes.
const WATCH_EVERY: Duration = Duration::from_secs(20);

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("opened") => {
            if opened() {
                ensure_watcher();
            }
        }
        Some("refresh") => {
            refresh();
            ensure_watcher();
        }
        Some("watch") => watch(),
        _ => {
            eprintln!("usage: cockpit-pr opened|refresh|watch");
            std::process::exit(2);
        }
    }
}

/// Returns true if it tagged a pane.
fn opened() -> bool {
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return false;
    }
    let Ok(hook) = serde_json::from_str::<Value>(&input) else {
        return false;
    };
    let command = hook["tool_input"]["command"].as_str().unwrap_or("");
    if !pr::is_pr_create(command) {
        return false;
    }
    let (Some(session), Some(pane)) = (
        std::env::var("ZELLIJ_SESSION_NAME").ok(),
        std::env::var("ZELLIJ_PANE_ID")
            .ok()
            .and_then(|p| p.parse::<u32>().ok()),
    ) else {
        return false;
    };
    // PostToolUse puts the output in `tool_response`. PostToolUseFailure puts it
    // in `error`, for example "a pull request for branch ... already exists: <url>".
    // Never search `tool_input`: the PR body can link to other PRs.
    let output = format!("{}\n{}", hook["tool_response"], hook["error"]);
    let Some(found) = pr::last_pr_url(&output) else {
        log(&format!(
            "{session}/{pane}: gh pr create ran, but no PR URL in its output"
        ));
        return false;
    };
    // Only keep links to a host gh is logged in to. Anything else could make
    // later refreshes call an unknown server.
    if run(
        "gh",
        &["auth", "status", "--hostname", found.host()],
        GH_TIMEOUT,
    )
    .is_none()
    {
        log(&format!(
            "{session}/{pane}: gh is not logged in to {}, not tagging {}",
            found.host(),
            found.url
        ));
        return false;
    }

    let Some(dir) = pr::tags_dir() else {
        return false;
    };
    let Ok(_lock) = pr::Lock::acquire(&dir) else {
        log("cannot take the tag lock");
        return false;
    };
    let Some(title) = pane_title(&session, pane) else {
        log(&format!("{session}/{pane}: cannot read the pane title"));
        return false;
    };
    let path = pr::tag_path(&dir, &session, pane);
    let mut tag = match pr::load(&path) {
        // Still showing our name: add this PR to the same tag.
        Some(tag) if tag.applied == title => tag,
        // No tag yet, or someone renamed the pane since: start from what it shows now.
        _ => PaneTag {
            session: session.clone(),
            pane,
            base: title,
            ..Default::default()
        },
    };
    if !tag.add(found.clone()) {
        return false;
    }
    let name = tag.name();
    if !rename(&session, pane, &name) {
        return false;
    }
    tag.applied = name;
    match pr::save(&path, &tag) {
        Ok(()) => {
            log(&format!(
                "{session}/{pane}: tagged {} -> {:?}",
                found.url, tag.applied
            ));
            true
        }
        Err(e) => {
            // Without its state, nothing would ever remove the tag. Undo it now.
            log(&format!(
                "{session}/{pane}: cannot save the tag ({e}), undoing the rename"
            ));
            zellij(
                &session,
                &["undo-rename-pane", "--pane-id", &pane.to_string()],
            );
            false
        }
    }
}

fn refresh() {
    let Some(dir) = pr::tags_dir() else { return };

    // 1. Under the lock: claim the tags that are due, so a second refresh
    //    running at the same time skips them.
    let due: Vec<(PathBuf, PaneTag)> = {
        let Ok(_lock) = pr::Lock::acquire(&dir) else {
            log("cannot take the tag lock");
            return;
        };
        let now = now();
        tag_files(&dir)
            .into_iter()
            .filter_map(|path| {
                let Some(mut tag) = pr::load(&path) else {
                    let _ = fs::remove_file(&path);
                    return None;
                };
                if now.saturating_sub(tag.checked_at) < CHECK_EVERY_SECS {
                    return None;
                }
                tag.checked_at = now;
                pr::save(&path, &tag).ok()?;
                Some((path, tag))
            })
            .collect()
    };
    if due.is_empty() {
        return;
    }

    // 2. No lock: ask GitHub. These calls are the slow part.
    let mut seen = HashSet::new();
    let statuses: HashMap<String, pr::PrStatus> = due
        .iter()
        .flat_map(|(_, t)| t.prs.iter())
        .filter(|p| seen.insert(p.url.clone()))
        // gh failed: no entry, so the PR keeps its tag and its old badges.
        .filter_map(|p| Some((p.url.clone(), pr_status(p)?)))
        .collect();

    // 3. Under the lock again: reload each tag, since `opened` may have added a
    //    PR meanwhile, check the pane, then rename and save.
    let Ok(_lock) = pr::Lock::acquire(&dir) else {
        log("cannot take the tag lock");
        return;
    };
    let mut panes_by_session: HashMap<String, Option<Vec<Value>>> = HashMap::new();
    for (path, _) in due {
        let Some(mut tag) = pr::load(&path) else {
            continue;
        };
        let panes = panes_by_session
            .entry(tag.session.clone())
            .or_insert_with(|| panes(&tag.session));
        let Some(panes) = panes else {
            if !session_exists(&tag.session) {
                log(&format!("{}: session gone, dropping the tag", tag.session));
                let _ = fs::remove_file(&path);
            }
            continue;
        };
        if title_in(panes, tag.pane).as_deref() != Some(tag.applied.as_str()) {
            log(&format!(
                "{}/{}: pane gone or renamed, dropping the tag",
                tag.session, tag.pane
            ));
            let _ = fs::remove_file(&path);
            continue;
        }
        for p in &mut tag.prs {
            if let Some(status) = statuses.get(&p.url) {
                if status.finished {
                    log(&format!("{} is merged or closed", p.url));
                } else if status.badges != p.badges {
                    log(&format!("{}: {:?} -> {:?}", p.url, p.badges, status.badges));
                    p.badges = status.badges.clone();
                }
            }
        }
        tag.prs
            .retain(|p| !statuses.get(&p.url).is_some_and(|s| s.finished));
        update_pane(&path, tag);
    }
}

/// Make the pane show what `tag` says, and save the tag.
/// A failed rename keeps the old `applied`, so the next refresh tries again.
fn update_pane(path: &Path, mut tag: PaneTag) {
    let pane = tag.pane.to_string();
    if tag.prs.is_empty() {
        if zellij(&tag.session, &["undo-rename-pane", "--pane-id", &pane]).is_some() {
            log(&format!(
                "{}/{}: all PRs done, name restored",
                tag.session, tag.pane
            ));
            let _ = fs::remove_file(path);
        }
        return;
    }
    let name = tag.name();
    if name != tag.applied && rename(&tag.session, tag.pane, &name) {
        tag.applied = name;
    }
    if let Err(e) = pr::save(path, &tag) {
        log(&format!(
            "{}/{}: cannot save the tag: {e}",
            tag.session, tag.pane
        ));
    }
}

fn tag_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect()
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

/// Every pane of the session, in every tab.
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
    run(
        "zellij",
        &["list-sessions", "--short", "--no-formatting"],
        ZELLIJ_TIMEOUT,
    )
    .map(|out| out.lines().any(|l| l.trim() == session))
    .unwrap_or(true) // when unsure, keep the tag
}

/// One GraphQL call: state, CI, reviews, threads and comments of a PR.
fn pr_status(p: &pr::Pr) -> Option<pr::PrStatus> {
    let (owner, name) = p.repo()?;
    let out = run(
        "gh",
        &[
            "api",
            "graphql",
            "--hostname",
            p.host(),
            "-f",
            &format!("query={}", pr::STATUS_QUERY),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
            "-F",
            &format!("number={}", p.number),
            "--jq",
            ".data.repository.pullRequest",
        ],
        GH_TIMEOUT,
    )?;
    let status = serde_json::from_str(&out)
        .ok()
        .and_then(|v| pr::summarize(&v));
    if status.is_none() {
        log(&format!(
            "{}: unexpected answer from gh: {}",
            p.url,
            out.trim()
        ));
    }
    status
}

/// Refresh in a loop while any pane is tagged. Only one watcher runs at a time:
/// it holds `.watch` while it refreshes, and the kernel frees it if it dies.
/// When it finds no tag, it lets go of `.watch` before it looks one last
/// time, and takes it again if a tag appeared (see `pr::watch_while`).
fn watch() {
    let Some(dir) = pr::tags_dir() else { return };
    let mut started = false;
    pr::watch_while(
        &dir.join(".watch"),
        || !tag_files(&dir).is_empty(),
        || {
            if !started {
                log("watcher started");
                started = true;
            }
            refresh();
            std::thread::sleep(WATCH_EVERY);
        },
    );
    if started {
        log("no tag left, watcher stopped");
    }
}

/// Start a watcher in the background if tags exist and none is running.
fn ensure_watcher() {
    let Some(dir) = pr::tags_dir() else { return };
    if tag_files(&dir).is_empty() {
        return;
    }
    // Free right now means nobody is watching. Release it for the new watcher,
    // which takes it again: if two of us race, one of them just exits.
    match pr::Lock::try_acquire(&dir.join(".watch")) {
        Ok(Some(free)) => drop(free),
        _ => return,
    }
    let Ok(me) = std::env::current_exe() else {
        return;
    };
    let mut command = Command::new(me);
    command
        .arg("watch")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Its own process group, so it outlives the hook that started it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    if let Err(e) = command.spawn() {
        log(&format!("cannot start the watcher: {e}"));
    }
}

/// `zellij --session <s> action <args>`. Stdout on success.
fn zellij(session: &str, args: &[&str]) -> Option<String> {
    let mut full = vec!["--session", session, "action"];
    full.extend_from_slice(args);
    run("zellij", &full, ZELLIJ_TIMEOUT)
}

/// Run a command with a deadline. Stdout on success; every failure is logged.
fn run(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let what = format!("{program} {}", args.join(" "));
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Its own process group, so a timeout also kills what it started.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            log(&format!("{what}: cannot start: {e}"));
            return None;
        }
    };
    // Read both pipes on threads, so a chatty command cannot fill a pipe and block.
    let mut stdout = child.stdout.take()?;
    let mut stderr = child.stderr.take()?;
    let out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                #[cfg(unix)]
                // SAFETY: plain syscall. The child leads its own group, so -pid is that group.
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                let _ = child.kill();
                let _ = child.wait();
                log(&format!(
                    "{what}: no answer after {}s, killed",
                    timeout.as_secs()
                ));
                return None;
            }
            Err(e) => {
                log(&format!("{what}: {e}"));
                return None;
            }
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    if !status.success() {
        log(&format!("{what}: {}", stderr.trim()));
        return None;
    }
    Some(stdout)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn log(msg: &str) {
    let Some(dir) = pr::cache_dir() else { return };
    if pr::create_private_dir(&dir).is_err() {
        return;
    }
    let path = dir.join("pr.log");
    if let Ok(mut f) =
        pr::private_file(fs::OpenOptions::new().create(true).append(true)).open(&path)
    {
        let _ = writeln!(
            f,
            "{} {msg}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        );
    }
}
