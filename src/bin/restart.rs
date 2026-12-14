//! cockpit-restart: restart a zellij session and reopen every Claude Code
//! conversation where it was.
//!
//! ```text
//! cockpit-restart [SESSION]           show what it would do (default: cockpit)
//! cockpit-restart --go [SESSION]      do it
//! cockpit-restart --go --from FILE    reopen the tabs saved in FILE
//! cockpit-restart --go --before-boot  reopen the last record saved before this boot
//! cockpit-restart --save [SESSION]    save a record if the session changed
//! ```
//!
//! It records each tab in order with its Claude Code panes, and saves that
//! record. With `--go`, it kills and deletes the session, then attaches to a
//! new one with your default layout. A copy of itself, started in the
//! background, waits for that client and opens each tab with
//! `claude --resume <id>`. Claude Code asks the terminal questions when it
//! starts, so the tabs must open once a client is attached.
//!
//! `--save` is for a timer. It saves a record in the `auto/<session>` folder
//! only when the session changed, and keeps the newest ones there. After a
//! reboot, `--before-boot` finds the last record saved before it.

use std::fs;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use zellij_cockpit::process;
use zellij_cockpit::restart::{self, Record};

const ZELLIJ_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the background copy waits for the new client.
const CLIENT_WAIT: Duration = Duration::from_secs(60);
/// The pause after the client attached, so the default layout is up.
const SETTLE: Duration = Duration::from_secs(2);
/// The pause between two new panes, so zellij is not flooded.
const BETWEEN: Duration = Duration::from_secs(1);
/// Killing a session whose server is in trouble can be slow.
const KILL_TIMEOUT: Duration = Duration::from_secs(30);

const USAGE: &str = "\
Usage:
  cockpit-restart [SESSION]           show what it would do (default session: cockpit)
  cockpit-restart --go [SESSION]      restart the session and reopen its Claude Code tabs
  cockpit-restart --go --from FILE    reopen the tabs saved in FILE
  cockpit-restart --go --before-boot  reopen the last record saved before this computer booted
  cockpit-restart --save [SESSION]    save a record if the session changed, for a timer

Run it from a terminal outside that zellij session.
Records go to $XDG_STATE_HOME/cockpit-restart (default ~/.local/state/cockpit-restart).
--save writes to its auto/<session> folder there, and keeps the newest 100.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match restart::parse_args(&args) {
        Ok(cli) => cli,
        Err(e) => fail(&format!("{e}\n\n{USAGE}")),
    };
    if cli.help {
        println!("{USAGE}");
        return;
    }
    if cli.save {
        autosave(cli.session.as_deref().unwrap_or("cockpit"));
        return;
    }
    if cli.reopen {
        // parse_args checked that both are there.
        if let (Some(session), Some(file)) = (&cli.session, &cli.from) {
            reopen(session, file);
        }
        return;
    }

    let from = if cli.before_boot {
        Some(before_boot(cli.session.as_deref().unwrap_or("cockpit")))
    } else {
        cli.from.clone()
    };
    let (record, saved) = match &from {
        Some(file) => {
            let mut record = load(file);
            if let Some(session) = &cli.session {
                record.session = session.clone();
            }
            (record, file.clone())
        }
        None => {
            let session = cli.session.clone().unwrap_or_else(|| "cockpit".into());
            refuse_inside(&session);
            let record = read_session(&session).unwrap_or_else(|e| fail(&e));
            if record.tabs.is_empty() {
                fail(&format!(
                    "no Claude Code conversation found in '{session}'."
                ));
            }
            let saved = save(&record).unwrap_or_else(|e| fail(&e));
            (record, saved)
        }
    };
    refuse_inside(&record.session);

    print!("{}", restart::plan(&record, &saved));
    if !cli.go {
        println!("\nNothing changed. Run again with --go to restart.");
        return;
    }
    // Without --from or --before-boot, `record` is the session as it is now.
    if from.is_some() {
        save_current(&record.session);
    }
    go(&record, &saved);
}

/// Save the session as it is now, before another record replaces it. The
/// restart goes on when zellij cannot list or read the session: that can be
/// why you restart it. When the session was read but its record cannot be
/// written, this stops the program: the restart would lose it.
fn save_current(session: &str) {
    let now = match is_running(session) {
        Ok(false) => return,
        Ok(true) => read_session(session),
        Err(e) => Err(e),
    };
    match now {
        Err(e) => eprintln!("cockpit-restart: cannot save the session as it is now: {e}"),
        Ok(now) if now.tabs.is_empty() => {}
        Ok(now) => match save(&now) {
            Ok(path) => println!("\nThe session as it is now is saved to {}", path.display()),
            Err(e) => fail(&format!(
                "cannot save '{session}' as it is now, so nothing was restarted: {e}"
            )),
        },
    }
}

fn fail(message: &str) -> ! {
    eprintln!("cockpit-restart: {message}");
    std::process::exit(1);
}

/// Restarting the session this terminal runs in would end this program
/// halfway, with the session gone.
fn refuse_inside(session: &str) {
    if std::env::var("ZELLIJ_SESSION_NAME").as_deref() == Ok(session) {
        fail(&format!(
            "this terminal runs inside '{session}'. Run it from a terminal outside it."
        ));
    }
}

fn state_dir() -> Result<PathBuf, String> {
    let xdg = std::env::var("XDG_STATE_HOME").ok();
    let home = std::env::var("HOME").ok();
    restart::state_dir(xdg.as_deref(), home.as_deref())
        .ok_or_else(|| "neither XDG_STATE_HOME nor HOME is set".to_string())
}

fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

fn try_load(file: &Path) -> Result<Record, String> {
    let text =
        fs::read_to_string(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("cannot read {}: {e}", file.display()))
}

fn load(file: &Path) -> Record {
    try_load(file).unwrap_or_else(|e| fail(&e))
}

/// Save the record in the state folder, and return its path.
fn save(record: &Record) -> Result<PathBuf, String> {
    save_in(&state_dir()?, record)
}

/// The folder of the records `--save` writes for `session`.
fn auto_dir(session: &str) -> Result<PathBuf, String> {
    Ok(state_dir()?.join("auto").join(session))
}

/// The `.json` files of `dir`, each with the time it was last written, in
/// milliseconds since 1970. A folder that is not there has none.
fn json_files(dir: &Path) -> Vec<(PathBuf, i64)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .filter_map(|p| {
            let modified = fs::metadata(&p).and_then(|m| m.modified()).ok()?;
            let millis = modified
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_millis();
            Some((p, i64::try_from(millis).ok()?))
        })
        .collect()
}

/// For a timer: save a record of `session` if it changed since the last
/// one, then delete the oldest so `AUTO_KEEP` stay. It says why when it
/// saves nothing, and fails only when zellij cannot be asked.
fn autosave(session: &str) {
    if !is_running(session).unwrap_or_else(|e| fail(&e)) {
        println!("'{session}' is not running, nothing saved.");
        return;
    }
    let record = read_session(session).unwrap_or_else(|e| fail(&e));
    if record.tabs.is_empty() {
        println!("no Claude Code pane in '{session}', nothing saved.");
        return;
    }
    let dir = auto_dir(session).unwrap_or_else(|e| fail(&e));
    // Compare with the records saved by hand too: `--before-boot` takes the
    // newest of them all, so that one must match the session as it is now.
    let saved = all_saved();
    if let Some(newest) = restart::newest_before(&saved, session, i64::MAX)
        && let Ok(last) = try_load(&newest.path)
        && restart::same_content(&last, &record)
    {
        println!(
            "'{session}' did not change since {}, nothing saved.",
            newest.path.display()
        );
        return;
    }
    let path = save_in(&dir, &record).unwrap_or_else(|e| fail(&e));
    println!(
        "saved {} tabs of '{session}' to {}",
        record.tabs.len(),
        path.display()
    );
    for old in restart::to_prune(&json_files(&dir), restart::AUTO_KEEP) {
        match fs::remove_file(&old) {
            Ok(()) => println!("deleted {}", old.display()),
            Err(e) => eprintln!("cockpit-restart: cannot delete {}: {e}", old.display()),
        }
    }
}

/// Every record there is: the ones saved by hand and the ones `--save`
/// wrote, of all sessions.
fn all_saved() -> Vec<restart::Saved> {
    let dir = state_dir().unwrap_or_else(|e| fail(&e));
    let mut files = json_files(&dir);
    if let Ok(entries) = fs::read_dir(dir.join("auto")) {
        for entry in entries.flatten() {
            files.extend(json_files(&entry.path()));
        }
    }
    files
        .into_iter()
        .filter_map(|(path, written)| {
            let record = try_load(&path)
                .inspect_err(|e| eprintln!("cockpit-restart: skipped a record: {e}"))
                .ok()?;
            // Old records have no saved_at: the file time stands in.
            let time = chrono::DateTime::parse_from_rfc3339(&record.saved_at)
                .map(|t| t.timestamp_millis())
                .unwrap_or(written);
            Some(restart::Saved {
                path,
                session: record.session,
                time,
                tabs: record.tabs.len(),
            })
        })
        .collect()
}

/// The newest record of `session` saved before this computer booted, from
/// the records saved by hand and the ones `--save` wrote.
fn before_boot(session: &str) -> PathBuf {
    let stat = fs::read_to_string("/proc/stat").unwrap_or_else(|e| {
        fail(&format!(
            "--before-boot reads the boot time in /proc/stat, which only Linux has: {e}"
        ))
    });
    let boot =
        restart::boot_time(&stat).unwrap_or_else(|| fail("no boot time (btime) in /proc/stat"));
    let when = chrono::DateTime::from_timestamp(boot, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| boot.to_string());
    let saved = all_saved();
    match restart::newest_before(&saved, session, boot * 1000) {
        Some(found) => {
            println!(
                "The last record of '{session}' before the boot at {when}: {}\n",
                found.path.display()
            );
            found.path.clone()
        }
        None => fail(&format!(
            "no record of '{session}' was saved before the boot at {when}."
        )),
    }
}

/// Save the record in `dir`, and return its path.
fn save_in(dir: &Path, record: &Record) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let mut record = record.clone();
    // Milliseconds, so two records saved in the same second still sort.
    record.saved_at = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false);
    let text = serde_json::to_string_pretty(&record).map_err(|e| e.to_string())? + "\n";
    let base = format!("{}-{}", record.session, stamp());
    // Write the whole file under another name first, so a crash or a full
    // disk never leaves a record cut short.
    let temp = dir.join(format!(".{base}.{}.tmp", std::process::id()));
    let result = fs::File::create(&temp)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .map_err(|e| format!("cannot write {}: {e}", temp.display()))
        .and_then(|()| publish(&temp, dir, &base));
    let _ = fs::remove_file(&temp);
    result
}

/// Give the finished file `temp` its name in `dir`. It never replaces a
/// record: a timer save and a save by hand can come in the same second, and
/// unlike a rename, a hard link fails when the name is taken.
fn publish(temp: &Path, dir: &Path, base: &str) -> Result<PathBuf, String> {
    for n in 0..100 {
        let name = if n == 0 {
            format!("{base}.json")
        } else {
            format!("{base}-{n}.json")
        };
        let path = dir.join(name);
        match fs::hard_link(temp, &path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot write {}: {e}", path.display())),
        }
    }
    Err(format!(
        "cannot find a free name for {base} in {}",
        dir.display()
    ))
}

fn zellij(session: &str, action: &[String]) -> Result<String, String> {
    let mut args = vec!["--session", session, "action"];
    args.extend(action.iter().map(String::as_str));
    process::run("zellij", &args, ZELLIJ_TIMEOUT)
}

/// True when `session` runs now. An exited session does not count.
fn is_running(session: &str) -> Result<bool, String> {
    match process::run(
        "zellij",
        &["list-sessions", "--no-formatting"],
        ZELLIJ_TIMEOUT,
    ) {
        Ok(out) => Ok(restart::is_running(&out, session)),
        // zellij fails to list when there is no session at all.
        Err(e) if e.contains("No active zellij sessions found") => Ok(false),
        Err(e) => Err(format!("cannot list the zellij sessions: {e}")),
    }
}

/// The record of `session`: its panes, and the Claude Code processes in it.
fn read_session(session: &str) -> Result<Record, String> {
    let out = zellij(session, &["list-panes".into(), "--json".into()])
        .map_err(|e| format!("cannot read session '{session}': {e}"))?;
    let panes: Value =
        serde_json::from_str(&out).map_err(|e| format!("cannot read session '{session}': {e}"))?;
    let found = std::env::var_os("HOME")
        .map(|home| restart::running(Path::new(&home)))
        .unwrap_or_default();
    Ok(restart::build(session, &panes, &found))
}

/// Get the background copy that reopens the tabs ready, kill the session,
/// start the copy, and turn into the new client.
fn go(record: &Record, saved: &Path) -> ! {
    let session = &record.session;

    // First everything that can fail while the session is still there.
    let stop = |e: String| -> ! { fail(&format!("{e}. Nothing was restarted.")) };
    // The background copy writes to a log: the client owns this terminal.
    let log_path = state_dir()
        .and_then(|dir| {
            fs::create_dir_all(&dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
            Ok(dir.join(format!("{session}-{}.log", stamp())))
        })
        .unwrap_or_else(|e| stop(e));
    let log = fs::File::create(&log_path)
        .unwrap_or_else(|e| stop(format!("cannot write {}: {e}", log_path.display())));
    let me = std::env::current_exe().unwrap_or_else(|e| stop(format!("cannot find myself: {e}")));
    // `sh` starts the copy in the background and exits at once. The copy then
    // belongs to init, which reaps it when it ends. A direct child would stay
    // a zombie under the zellij client this program turns into.
    let mut starter = Command::new("sh");
    starter
        .args(["-c", r#""$0" "$@" &"#])
        .arg(me)
        .args(["--reopen", "--from"])
        .arg(saved)
        .arg(session)
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap_or_else(|e| stop(e.to_string())))
        .stderr(log);
    // SAFETY: setsid is async-signal-safe. Its own session keeps the copy
    // running when this terminal closes.
    unsafe {
        starter.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    println!("\nRestarting '{session}'...");
    // Both fail when the session is already gone. That is fine.
    let _ = process::run("zellij", &["kill-session", session], KILL_TIMEOUT);
    let _ = process::run(
        "zellij",
        &["delete-session", "--force", session],
        KILL_TIMEOUT,
    );
    // If the old session survived, the attach below would join it, and the
    // reopen step would close its tabs. Stop here instead.
    match process::run(
        "zellij",
        &["list-sessions", "--no-formatting"],
        ZELLIJ_TIMEOUT,
    ) {
        Ok(out) if !restart::is_listed(&out, session) => {}
        Ok(_) => fail(&format!(
            "'{session}' is still there after kill-session and delete-session. \
             Nothing was reopened. Kill it yourself, then run: cockpit-restart --go --from {}",
            saved.display()
        )),
        // zellij fails to list when no session is left at all.
        Err(e) if e.contains("No active zellij sessions found") => {}
        Err(e) => fail(&format!(
            "cannot check that '{session}' is gone: {e}. Nothing was reopened."
        )),
    }

    match starter.status() {
        Ok(s) if s.success() => {}
        Ok(s) => fail(&format!("cannot start the reopen step: sh exited with {s}")),
        Err(e) => fail(&format!("cannot start the reopen step: {e}")),
    }
    println!(
        "The tabs reopen once zellij is up. Log: {}",
        log_path.display()
    );

    let e = Command::new("zellij")
        .args(["attach", "--create", session])
        .exec();
    fail(&format!(
        "cannot start zellij: {e}. Attach yourself with: zellij attach --create {session}"
    ))
}

/// Log a line with the time. stderr goes to the log file.
macro_rules! log {
    ($($arg:tt)*) => {{
        eprintln!("{} {}", chrono::Local::now().format("%H:%M:%S"), format!($($arg)*));
        let _ = std::io::stderr().flush();
    }};
}

/// The background step: wait for a client, open the tabs, then close the
/// tabs the default layout made.
fn reopen(session: &str, file: &Path) {
    let record = load(file);
    log!(
        "reopening {} tabs of {} in '{session}'",
        record.tabs.len(),
        file.display()
    );

    let started = Instant::now();
    loop {
        match zellij(session, &["list-clients".into()]) {
            Ok(out) if restart::has_client(&out) => break,
            _ if started.elapsed() > CLIENT_WAIT => {
                log!(
                    "no client after {}s, opening the tabs anyway",
                    CLIENT_WAIT.as_secs()
                );
                break;
            }
            _ => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    std::thread::sleep(SETTLE);

    let initial = zellij(session, &["list-tabs".into(), "--json".into()])
        .ok()
        .and_then(|out| serde_json::from_str::<Value>(&out).ok())
        .map(|tabs| restart::tab_ids(&tabs))
        .unwrap_or_default();
    log!("tabs of the default layout: {initial:?}");

    let exists = |p: &Path| p.is_file();
    let mut first_new = None;
    for tab in &record.tabs {
        let Some((first, others)) = tab.panes.split_first() else {
            continue;
        };
        let command = restart::command(&restart::runnable(&first.program, exists), &first.id);
        let tab_id = match zellij(
            session,
            &restart::new_tab_args(&tab.name, &first.cwd, &command),
        ) {
            Ok(out) => restart::parse_tab_id(&out),
            Err(e) => {
                log!("cannot open tab '{}': {e}", tab.name);
                continue;
            }
        };
        log!("opened tab '{}' ({tab_id:?}) with {}", tab.name, first.id);
        first_new = first_new.or(tab_id);
        std::thread::sleep(BETWEEN);
        let Some(tab_id) = tab_id else {
            log!(
                "zellij gave no tab id, so the other panes of '{}' are not opened",
                tab.name
            );
            continue;
        };
        for pane in others {
            let command = restart::command(&restart::runnable(&pane.program, exists), &pane.id);
            match zellij(
                session,
                &restart::new_pane_args(tab_id, &pane.cwd, &command),
            ) {
                Ok(_) => log!("opened a pane in '{}' with {}", tab.name, pane.id),
                Err(e) => log!("cannot open a pane in '{}': {e}", tab.name),
            }
            std::thread::sleep(BETWEEN);
        }
    }

    // Closing the last tab would end the session, so keep the default tabs
    // when nothing opened.
    let Some(first_new) = first_new else {
        log!("no tab opened, the default tabs stay");
        return;
    };
    for id in initial {
        if let Err(e) = zellij(session, &["close-tab-by-id".into(), id.to_string()]) {
            log!("cannot close the default tab {id}: {e}");
        }
    }
    let _ = zellij(session, &["go-to-tab-by-id".into(), first_new.to_string()]);
    log!("done");
}
