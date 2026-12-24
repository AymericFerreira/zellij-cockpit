//! cockpit-pr: put the PR number in the name of the pane that opened it.
//!
//! Called by Claude Code hooks (see `assets/cockpit-hooks.json`):
//!
//! - `cockpit-pr opened`: PostToolUse and PostToolUseFailure on Bash.
//!   Reads the hook JSON on stdin. If the command ran `gh pr create`, it finds
//!   the PR URL in the output and renames the pane to `#438 · <title>`. When
//!   the output has no URL, it asks gh for the PR the command just made.
//! - `cockpit-pr refresh`: Stop. Checks every tagged PR on GitHub and shows its
//!   state in the name: `#438 CI✓ 💬2 · <title>`. When all PRs of a pane are
//!   merged or closed, the pane gets its old name back. It also saves the list
//!   of all your open PRs, at most once a minute: see `refresh_list`.
//! - `cockpit-pr watch`: runs `refresh` in a loop while any pane is tagged or
//!   the list has an open PR, so CI results show up even when no Claude
//!   session is busy. `opened` and `refresh` start it; only one runs at a
//!   time, and it stops when no tag and no open PR is left.
//!
//! When `refresh` sees CI fail, a review land, a merge and so on, it runs the
//! user's notify hook (`~/.config/zellij-cockpit/notify`) once per event, with
//! the event as JSON on stdin. See `pr::Event` and the README.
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
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use zellij_cockpit::pr::{self, PaneTag};
use zellij_cockpit::process;

/// Ask `gh` about a pane's PRs at most this often, so a busy session does not spam GitHub.
const CHECK_EVERY_SECS: u64 = 60;
const ZELLIJ_TIMEOUT: Duration = Duration::from_secs(5);
const GH_TIMEOUT: Duration = Duration::from_secs(20);
/// How long Claude waits, at most, for gh to find a PR whose URL was not in
/// the output. See `find_new_pr`.
const NEW_PR_TIMEOUT: Duration = Duration::from_secs(8);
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
            let hooks = refresh();
            ensure_watcher();
            for hook in hooks {
                let _ = hook.join();
            }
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
        // No URL, often because the agent cut it with `| tail -1`. Ask gh
        // which PR the command made. No `gh auth status` check then: the
        // URL comes from gh itself.
        return match find_new_pr(&hook, command, &session, pane) {
            Some(found) => tag_pane(&session, pane, found),
            None => false,
        };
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
    tag_pane(&session, pane, found)
}

/// Add `found` to the tag of the pane and rename the pane. Returns true if
/// it tagged the pane.
fn tag_pane(session: &str, pane: u32, found: pr::Pr) -> bool {
    let session = session.to_owned();
    let Some(dir) = pr::tags_dir() else {
        return false;
    };
    let Ok(_lock) = pr::Lock::acquire(&dir) else {
        log("cannot take the tag lock");
        return false;
    };
    let panes = panes(&session).unwrap_or_default();
    let Some(title) = title_in(&panes, pane) else {
        log(&format!("{session}/{pane}: cannot read the pane title"));
        return false;
    };
    let path = pr::tag_path(&dir, &session, pane);
    // Still showing our name, or the one before a rename that has not
    // happened yet: add this PR to the same tag.
    let before = pr::load(&path).filter(|tag| tag.holds(&title));
    let mut tag = before.clone().unwrap_or_else(|| PaneTag {
        // No tag yet, or someone renamed the pane since: start from what it shows now.
        session: session.clone(),
        pane,
        named: is_named(&session, &panes, pane, &title),
        base: title.clone(),
        ..Default::default()
    });
    if !tag.add(found.clone()) {
        return false;
    }
    tag.applied = tag.name();
    // What the pane shows until the rename. For a pane's first PR, that is
    // its own title, while `applied` is still empty.
    tag.previous = Some(title);
    // Save before the rename: a tree that sees the new name on the pane must
    // find it in the tag too, or it drops the tag. Until the rename, the tree
    // finds the old name in `previous`.
    // No second look at the title here, unlike `update_pane`: it was read
    // just above, under the lock. And on a first PR it is often the title of
    // the pane's program, which changes by itself, not a sign of a hand rename.
    if let Err(e) = pr::save(&path, &tag) {
        log(&format!(
            "{session}/{pane}: cannot save the tag ({e}), not tagging {}",
            found.url
        ));
        return false;
    }
    if !rename_to_tag(&tag) {
        // The pane kept its name: the file must say so again. If that save
        // or removal fails, the saved tag still has the old name in
        // `previous`, so the next refresh renames the pane.
        match before {
            Some(before) => save(&path, &before),
            None => remove(&path, &tag),
        }
        return false;
    }
    log(&format!(
        "{session}/{pane}: tagged {} -> {:?}",
        found.url, tag.applied
    ));
    true
}

/// The PR a `gh pr create` made, when its output had no URL, for example
/// after `| tail -1`. Asks gh for the open PRs of the branch, in the folder
/// the command ran in, and takes the one you made just now. None, with the
/// reason in `pr.log`, when it is not sure.
fn find_new_pr(hook: &Value, command: &str, session: &str, pane: u32) -> Option<pr::Pr> {
    let who = format!("{session}/{pane}");
    let found = new_pr_in(hook, command, session, pane);
    match &found {
        Ok((p, head, dir)) => log(&format!(
            "{who}: no PR URL, found {} (head {head}, in {})",
            p.url,
            dir.display()
        )),
        Err(why) => log(&format!("{who}: no PR URL, gave up: {why}")),
    }
    found.ok().map(|(p, _, _)| p)
}

/// The PR, its head as asked, and the folder. Or why it gave up.
fn new_pr_in(
    hook: &Value,
    command: &str,
    session: &str,
    pane: u32,
) -> Result<(pr::Pr, String, PathBuf), String> {
    if hook["hook_event_name"] == "PostToolUseFailure" {
        return Err("the command failed".into());
    }
    let cwd = hook["cwd"].as_str().ok_or("the hook gives no folder")?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let args = pr::pr_create_args(command, Path::new(cwd), home.as_deref())
        .ok_or("cannot read the folder, head or repo from the command")?;
    if !args.dir.is_dir() {
        return Err(format!("no folder {}", args.dir.display()));
    }
    // gh fills in {owner}, {repo} and {branch} from the folder's git repo,
    // as `gh pr create` did. Only -F fills them in; -f keeps a value as text.
    let head = args.head.clone().unwrap_or_else(|| "{branch}".into());
    let head_arg = match &args.head {
        Some(h) => ["-f".to_owned(), format!("head={h}")],
        None => ["-F".to_owned(), "head={branch}".to_owned()],
    };
    let mut command = Command::new("gh");
    command
        .args(["api", "graphql"])
        .arg("-f")
        .arg(format!("query={}", pr::HEAD_PRS_QUERY));
    match args
        .repo
        .as_deref()
        .map(|r| r.split('/').collect::<Vec<_>>())
    {
        // Without --repo, `gh api` asks gh's default host, github.com. So a
        // folder whose remote is on GitHub Enterprise finds nothing here,
        // and the pane stays untagged, as before.
        None => {
            command.args(["-F", "owner={owner}", "-F", "name={repo}"]);
        }
        Some(parts) => {
            let (host, owner, name) = match parts.as_slice() {
                [owner, name] => (None, owner, name),
                [host, owner, name] => (Some(host), owner, name),
                _ => return Err("cannot read the repo".into()),
            };
            if let Some(host) = host {
                command.args(["--hostname", host]);
            }
            command
                .arg("-f")
                .arg(format!("owner={owner}"))
                .arg("-f")
                .arg(format!("name={name}"));
        }
    }
    command
        .args(head_arg)
        .args(["--jq", ".data.repository.pullRequests.nodes"])
        .current_dir(&args.dir);
    // The error starts with the whole command: keep the query out of the
    // log, and keep the log to one line.
    let answer = process::run_command(command, None, NEW_PR_TIMEOUT).map_err(|e| {
        let e = e.replace(pr::HEAD_PRS_QUERY, "<query>");
        e.split_whitespace().collect::<Vec<_>>().join(" ")
    })?;
    let found = pr::pick_new_pr(&answer, args.head.as_deref(), now() as i64)?;
    if let Some(dir) = pr::tags_dir() {
        let other = tag_files(&dir)
            .into_iter()
            .filter_map(|p| pr::load(&p))
            .find(|t| {
                (t.session != session || t.pane != pane) && t.prs.iter().any(|p| p.url == found.url)
            });
        if let Some(t) = other {
            return Err(format!(
                "{} is already on pane {}/{}",
                found.url, t.session, t.pane
            ));
        }
    }
    Ok((found, head, args.dir))
}

/// Check the tags that are due. Returns the threads that run the notify hook:
/// join them before the process exits, or the hook gets cut off.
fn refresh() -> Vec<JoinHandle<()>> {
    let Some(dir) = pr::tags_dir() else {
        return Vec::new();
    };
    refresh_list(&dir);

    // 1. Under the lock: claim the tags that are due, so a second refresh
    //    running at the same time skips them.
    let due: Vec<(PathBuf, PaneTag)> = {
        let Ok(_lock) = pr::Lock::acquire(&dir) else {
            log("cannot take the tag lock");
            return Vec::new();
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
        return Vec::new();
    }

    // 2. No lock: ask GitHub. These calls are the slow part.
    let mut seen = HashSet::new();
    let answers: HashMap<String, pr::Answer> = due
        .iter()
        .flat_map(|(_, t)| t.prs.iter())
        .filter(|p| seen.insert(p.url.clone()))
        // gh failed: no entry, so the PR keeps its tag and its old badges.
        .filter_map(|p| Some((p.url.clone(), ask(p)?)))
        .collect();
    let due: HashSet<PathBuf> = due.into_iter().map(|(path, _)| path).collect();

    // 3. Under the lock again: reload the tags, since `opened` or another
    //    refresh may have changed them meanwhile. Take every tag that holds
    //    a PR we have news about, due or not: one PR in two panes must send
    //    each event once (see `pr::apply`). Check the panes, then rename and save.
    let Ok(lock) = pr::Lock::acquire(&dir) else {
        log("cannot take the tag lock");
        return Vec::new();
    };
    let mut loaded: Vec<(PathBuf, bool)> = Vec::new();
    let mut tags: Vec<PaneTag> = Vec::new();
    let mut places: HashMap<String, Vec<pr::Place>> = HashMap::new();
    let mut panes_by_session: HashMap<String, Option<Vec<Value>>> = HashMap::new();
    for path in tag_files(&dir) {
        let Some(mut tag) = pr::load(&path) else {
            continue;
        };
        if !due.contains(&path) && !tag.prs.iter().any(|p| answers.contains_key(&p.url)) {
            continue;
        }
        let panes = panes_by_session
            .entry(tag.session.clone())
            .or_insert_with(|| panes(&tag.session));
        let title = panes.as_deref().and_then(|panes| title_in(panes, tag.pane));
        // True when zellij showed us the pane, so a rename is safe.
        let pane_seen = match panes {
            Some(_) if title.as_deref().is_none_or(|title| !tag.holds(title)) => {
                log(&format!(
                    "{}/{}: pane gone or renamed, dropping the tag",
                    tag.session, tag.pane
                ));
                let _ = fs::remove_file(&path);
                continue;
            }
            Some(_) => {
                // The pane shows its name before our last rename: that rename
                // never happened, for example because cockpit-pr died between
                // the save and the rename. Start from what the pane shows, so
                // `update_pane` renames it. Otherwise the rename is done.
                if let Some(previous) = tag.previous.take()
                    && title.as_deref() == Some(previous.as_str())
                {
                    log(&format!(
                        "{}/{}: the pane still shows {previous:?}, renaming it again",
                        tag.session, tag.pane
                    ));
                    tag.applied = previous;
                }
                true
            }
            None if !session_exists(&tag.session) => {
                log(&format!("{}: session gone, dropping the tag", tag.session));
                let _ = fs::remove_file(&path);
                continue;
            }
            // zellij did not answer. The tag still takes the new PR state,
            // so it stays in step with the other panes, but the pane waits
            // for a refresh that can see it.
            None => false,
        };
        let tab = panes.as_deref().and_then(|panes| tab_in(panes, tag.pane));
        for p in &tag.prs {
            places
                .entry(p.url.clone())
                .or_default()
                .push(tag.place(tab.as_deref()));
        }
        loaded.push((path, pane_seen));
        tags.push(tag);
    }
    let changes = pr::apply(&mut tags, &answers);
    let mut notices = Vec::new();
    for change in &changes {
        log(&change.log_line());
        let places = places.get(&change.pr.url).map(Vec::as_slice);
        notices.extend(change.notices(places.unwrap_or_default()));
    }
    for ((path, pane_seen), tag) in loaded.into_iter().zip(tags) {
        if pane_seen {
            update_pane(&path, tag);
        } else {
            save(&path, &tag);
        }
    }
    // A merged PR leaves its pane now. It must not show as open in the
    // list until the next time the list is asked for.
    let finished: Vec<&str> = changes
        .iter()
        .filter(|c| c.end.is_some())
        .map(|c| c.pr.url.as_str())
        .collect();
    drop_from_list(&finished);
    // The hooks run without the lock, so a slow one never holds up a tag.
    drop(lock);
    notify(notices)
}

/// Save the list of your open PRs, if it was not asked for in the last
/// minute. `dir` is the tag folder, whose lock guards the list file too.
///
/// The ask time goes in the file before the call, under the lock, so two
/// refreshes never both ask, and a failing `gh` is asked once a minute at
/// most. When `gh` fails, the old list stays, with its old time. An answer
/// asked for before the saved one is dropped: the watcher, a hook and the
/// tree can all refresh at the same time.
fn refresh_list(dir: &Path) {
    let Some(path) = pr::open_prs_path() else {
        return;
    };
    let asked_ms = {
        let Ok(_lock) = pr::Lock::acquire(dir) else {
            log("cannot take the tag lock");
            return;
        };
        let mut list = pr::load_open_prs(&path).unwrap_or_default();
        let now = now_ms();
        if now.saturating_sub(list.asked_ms) < CHECK_EVERY_SECS * 1000 {
            return;
        }
        list.asked_ms = now;
        if let Err(e) = pr::save_json(&path, &list) {
            log(&format!("cannot save the open PR list: {e}"));
            return;
        }
        now
    };
    let Some(out) = run(
        "gh",
        &[
            "api",
            "graphql",
            "-f",
            &format!("query={}", pr::OPEN_PRS_QUERY),
            "--jq",
            ".data.viewer.pullRequests",
        ],
        GH_TIMEOUT,
    ) else {
        return;
    };
    let Ok(_lock) = pr::Lock::acquire(dir) else {
        log("cannot take the tag lock");
        return;
    };
    let before = pr::load_open_prs(&path).unwrap_or_default();
    // A newer answer is in, or a tag refresh saw a PR merged since we asked.
    if !before.takes(asked_ms) {
        return;
    }
    let answer: Option<Value> = serde_json::from_str(&out).ok();
    let Some(list) = answer.and_then(|a| pr::open_prs(&a, &before, asked_ms)) else {
        log(&format!(
            "unexpected answer from gh for the open PRs: {}",
            one_line(&out, 300)
        ));
        return;
    };
    if let Err(e) = pr::save_json(&path, &list) {
        log(&format!("cannot save the open PR list: {e}"));
    }
}

/// Take merged or closed PRs out of the list. Call it under the tag lock.
fn drop_from_list(urls: &[&str]) {
    if urls.is_empty() {
        return;
    }
    let Some(path) = pr::open_prs_path() else {
        return;
    };
    let Some(mut list) = pr::load_open_prs(&path) else {
        return;
    };
    if !list.drop_finished(urls, now_ms()) {
        return;
    }
    if let Err(e) = pr::save_json(&path, &list) {
        log(&format!("cannot save the open PR list: {e}"));
    }
}

/// True while the watcher has work: a tagged pane, or an open PR in the list.
fn has_work(dir: &Path) -> bool {
    !tag_files(dir).is_empty()
        || pr::open_prs_path()
            .and_then(|path| pr::load_open_prs(&path))
            .is_some_and(|list| !list.prs.is_empty())
}

/// Make the pane show what `tag` says, and save the tag. The refresh saw the
/// pane show `tag.applied`. Before a rename, it looks again: a pane renamed
/// by hand since then loses the tag and keeps its name.
/// The tag is saved before the rename, with the name the pane shows now in
/// `previous`. A failed rename puts the old tag back, so the next refresh
/// tries again.
fn update_pane(path: &Path, mut tag: PaneTag) {
    if !tag.prs.is_empty() && tag.name() == tag.applied {
        save(path, &tag);
        return;
    }
    // The refresh read the title before it renamed other panes, which can
    // take seconds. Look again right before the rename, so a hand rename
    // since then is not lost. zellij cannot rename a pane only if it still
    // shows a given name, so this makes the window small, but cannot close it.
    match title_now(&tag.session, tag.pane) {
        Some(title) if tag.holds(&title) => {}
        Some(_) => {
            log(&format!(
                "{}/{}: renamed since the refresh read it, dropping the tag",
                tag.session, tag.pane
            ));
            remove(path, &tag);
            return;
        }
        None => {
            // As when the refresh could not see the pane: try next time.
            save(path, &tag);
            return;
        }
    }
    if tag.prs.is_empty() {
        if restore(&tag) {
            log(&format!(
                "{}/{}: all PRs done, name restored",
                tag.session, tag.pane
            ));
            remove(path, &tag);
            return;
        }
        // Keep the tag with no PR, so the next refresh tries the undo again.
        // Until then, cockpit-tree shows no PR row for the pane.
    } else {
        // Save the new name before the rename, as `opened` does.
        let old = tag.clone();
        let name = tag.name();
        tag.previous = Some(std::mem::replace(&mut tag.applied, name));
        if pr::save(path, &tag).is_ok() && rename_to_tag(&tag) {
            return;
        }
        // Not renamed: the file must hold the old tag again. If this save
        // fails, the file keeps the name the pane shows in `previous`, so
        // the next refresh renames the pane.
        tag = old;
    }
    save(path, &tag);
}

fn remove(path: &Path, tag: &PaneTag) {
    if let Err(e) = fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log(&format!(
            "{}/{}: cannot remove the tag: {e}",
            tag.session, tag.pane
        ));
    }
}

fn save(path: &Path, tag: &PaneTag) {
    if let Err(e) = pr::save(path, tag) {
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

/// Give the pane back what it showed before the tag: its name, or no name,
/// so its program's title shows again. Returns false if zellij failed.
fn restore(tag: &PaneTag) -> bool {
    if tag.named {
        return rename(&tag.session, tag.pane, &tag.base);
    }
    let pane = tag.pane.to_string();
    zellij(&tag.session, &["undo-rename-pane", "--pane-id", &pane]).is_some()
}

/// Rename the pane to `tag.applied`, saved already. zellij can say a rename
/// failed after it did it, so on a failure, look at the pane again. True when
/// it shows the new name. True too when zellij cannot say: the saved tag
/// holds for both names, and the next refresh sees which one the pane shows.
fn rename_to_tag(tag: &PaneTag) -> bool {
    if rename(&tag.session, tag.pane, &tag.applied) {
        return true;
    }
    match title_now(&tag.session, tag.pane) {
        Some(title) if title == tag.applied => {
            log(&format!(
                "{}/{}: zellij said the rename failed, but the pane shows the new name",
                tag.session, tag.pane
            ));
            true
        }
        Some(_) => false,
        None => {
            log(&format!(
                "{}/{}: the rename failed, and the pane cannot be read: keeping the new tag",
                tag.session, tag.pane
            ));
            true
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

/// Whether `title`, what the pane shows, is its name, set by hand or by the
/// layout, and not its program's title. See `pr::is_pane_name`. When zellij
/// cannot tell, false: the pane then gets `undo-rename-pane`, as before.
fn is_named(session: &str, panes: &[Value], pane: u32, title: &str) -> bool {
    let Some(tab) = tab_in(panes, pane) else {
        log(&format!(
            "{session}/{pane}: no tab, taking the title as the program's"
        ));
        return false;
    };
    let named =
        zellij(session, &["dump-layout"]).and_then(|layout| pr::is_pane_name(&layout, &tab, title));
    named.unwrap_or_else(|| {
        log(&format!(
            "{session}/{pane}: cannot read the layout, taking the title as the program's"
        ));
        false
    })
}

/// Every pane of the session, in every tab.
fn panes(session: &str) -> Option<Vec<Value>> {
    serde_json::from_str(&zellij(session, &["list-panes", "--json"])?).ok()
}

/// What the pane shows now. One `list-panes`.
fn title_now(session: &str, pane: u32) -> Option<String> {
    title_in(&panes(session)?, pane)
}

fn title_in(panes: &[Value], pane: u32) -> Option<String> {
    field_of(panes, pane, "title")
}

/// The name of the tab that holds `pane`.
fn tab_in(panes: &[Value], pane: u32) -> Option<String> {
    field_of(panes, pane, "tab_name")
}

/// A text field of the terminal pane `pane`, from `list-panes --json`.
fn field_of(panes: &[Value], pane: u32, field: &str) -> Option<String> {
    panes
        .iter()
        .find(|p| p["id"].as_u64() == Some(pane as u64) && p["is_plugin"].as_bool() == Some(false))
        .and_then(|p| p[field].as_str())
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
fn ask(p: &pr::Pr) -> Option<pr::Answer> {
    let (owner, name) = p.repo()?;
    // Taken before the call: of two answers, the one asked for later is newer.
    let asked_at = now_ms();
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
    let answer = serde_json::from_str(&out)
        .ok()
        .filter(|v| pr::summarize(v, &pr::Known::default()).is_some())
        .map(|v| pr::Answer { asked_at, pr: v });
    if answer.is_none() {
        log(&format!(
            "{}: unexpected answer from gh: {}",
            p.url,
            out.trim()
        ));
    }
    answer
}

/// Refresh in a loop while any pane is tagged, or the list has an open PR.
/// Only one watcher runs at a time:
/// it holds `.watch` while it refreshes, and the kernel frees it if it dies.
/// When it finds no tag, it lets go of `.watch` before it looks one last
/// time, and takes it again if a tag appeared (see `pr::watch_while`).
fn watch() {
    let Some(dir) = pr::tags_dir() else { return };
    let mut started = false;
    // Notify hooks still running. They do not hold up the next refresh.
    let mut hooks: Vec<JoinHandle<()>> = Vec::new();
    pr::watch_while(
        &dir.join(".watch"),
        || has_work(&dir),
        || {
            if !started {
                log("watcher started");
                started = true;
            }
            hooks.retain(|h| !h.is_finished());
            hooks.extend(refresh());
            std::thread::sleep(WATCH_EVERY);
        },
    );
    // The last refresh may have sent "merged": let its hook finish.
    for hook in hooks {
        let _ = hook.join();
    }
    if started {
        log("no tag and no open PR left, watcher stopped");
    }
}

/// Run the notify hook once per notice, each on its own thread, so one slow
/// hook does not delay the others. No hook file: nothing happens.
fn notify(notices: Vec<pr::Notice>) -> Vec<JoinHandle<()>> {
    if notices.is_empty() {
        return Vec::new();
    }
    let hook = match pr::ready_notify_hook() {
        Ok(Some(hook)) => hook,
        Ok(None) => return Vec::new(),
        Err(e) => {
            log(&e);
            return Vec::new();
        }
    };
    let mut threads = Vec::new();
    for notice in notices {
        let Ok(json) = serde_json::to_string(&notice) else {
            continue;
        };
        // The watcher keeps the zellij variables of the pane that started it,
        // likely not this PR's pane: `run_notify_hook` removes them, and the
        // JSON says which pane it is.
        let hook = hook.clone();
        let spawned = std::thread::Builder::new().spawn(move || {
            if let Err(e) = pr::run_notify_hook(&hook, json) {
                log(&format!(
                    "notify hook failed for {} {}: {}",
                    notice.event,
                    notice.url,
                    one_line(&e, 300)
                ));
            }
        });
        match spawned {
            Ok(thread) => threads.push(thread),
            Err(e) => log(&format!("cannot start a thread for the notify hook: {e}")),
        }
    }
    threads
}

/// The first line of `text`, cut to `max` characters, for the log.
fn one_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("");
    if line.chars().count() > max {
        format!("{}…", line.chars().take(max).collect::<String>())
    } else {
        line.to_owned()
    }
}

/// Start a watcher in the background if it has work and none is running.
fn ensure_watcher() {
    let Some(dir) = pr::tags_dir() else { return };
    if !has_work(&dir) {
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
    process::run(program, args, timeout)
        .map_err(|e| log(&e))
        .ok()
}

fn now() -> u64 {
    now_ms() / 1000
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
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
        // Which command wrote the line, and its pid: a watcher and a refresh
        // can run at the same time.
        let command = std::env::args().nth(1).unwrap_or_default();
        let _ = writeln!(
            f,
            "{} [{command} {}] {msg}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            std::process::id()
        );
    }
}
