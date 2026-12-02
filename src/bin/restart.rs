//! cockpit-restart: restart a zellij session and reopen every Claude Code
//! conversation where it was.
//!
//! ```text
//! cockpit-restart [SESSION]           show what it would do (default: cockpit)
//! cockpit-restart --go [SESSION]      do it
//! cockpit-restart --go --from FILE    reopen the tabs saved in FILE
//! ```
//!
//! It records each tab in order with its Claude Code panes, and saves that
//! record. With `--go`, it kills and deletes the session, then attaches to a
//! new one with your default layout. A copy of itself, started in the
//! background, waits for that client and opens each tab with
//! `claude --resume <id>`. Claude Code asks the terminal questions when it
//! starts, so the tabs must open once a client is attached.

use std::fs;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use zellij_cockpit::process;
use zellij_cockpit::restart::{self, Found, Record, RegistryEntry};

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

Run it from a terminal outside that zellij session.
Records go to $XDG_STATE_HOME/cockpit-restart (default ~/.local/state/cockpit-restart).";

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
    if cli.reopen {
        // parse_args checked that both are there.
        if let (Some(session), Some(file)) = (&cli.session, &cli.from) {
            reopen(session, file);
        }
        return;
    }

    let (record, saved) = match &cli.from {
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
    go(&record, &saved);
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

fn load(file: &Path) -> Record {
    let text = fs::read_to_string(file)
        .unwrap_or_else(|e| fail(&format!("cannot read {}: {e}", file.display())));
    serde_json::from_str(&text)
        .unwrap_or_else(|e| fail(&format!("cannot read {}: {e}", file.display())))
}

/// Save the record in the state folder, and return its path.
fn save(record: &Record) -> Result<PathBuf, String> {
    let dir = state_dir()?;
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let mut record = record.clone();
    record.saved_at = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
    let path = dir.join(format!("{}-{}.json", record.session, stamp()));
    let text = serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?;
    fs::write(&path, text + "\n").map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

fn zellij(session: &str, action: &[String]) -> Result<String, String> {
    let mut args = vec!["--session", session, "action"];
    args.extend(action.iter().map(String::as_str));
    process::run("zellij", &args, ZELLIJ_TIMEOUT)
}

/// The record of `session`: its panes, and the Claude Code processes in it.
fn read_session(session: &str) -> Result<Record, String> {
    let out = zellij(session, &["list-panes".into(), "--json".into()])
        .map_err(|e| format!("cannot read session '{session}': {e}"))?;
    let panes: Value =
        serde_json::from_str(&out).map_err(|e| format!("cannot read session '{session}': {e}"))?;
    Ok(restart::build(session, &panes, &running_claudes()))
}

/// Every live process in Claude Code's registry, `~/.claude/sessions`.
fn running_claudes() -> Vec<Found> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    let Ok(files) = fs::read_dir(PathBuf::from(home).join(".claude/sessions")) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for file in files.flatten() {
        let path = file.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(pid) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let Some(entry) = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<RegistryEntry>(&t).ok())
        else {
            continue;
        };
        let proc_dir = PathBuf::from(format!("/proc/{pid}"));
        let stat = fs::read_to_string(proc_dir.join("stat")).ok();
        if !restart::is_live(&entry, stat.as_deref()) {
            continue;
        }
        let env = fs::read(proc_dir.join("environ"))
            .map(|raw| restart::parse_environ(&raw))
            .unwrap_or_default();
        let exe = fs::read_link(proc_dir.join("exe"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        found.push(Found {
            pid,
            id: entry.session_id,
            name: entry.name,
            cwd: entry.cwd,
            kind: entry.kind,
            started_at: entry.started_at,
            program: restart::choose_program(exe.as_deref()),
            zellij_session: env.get("ZELLIJ_SESSION_NAME").cloned(),
            pane_id: env.get("ZELLIJ_PANE_ID").cloned(),
        });
    }
    found
}

/// Kill the session, start the background copy that reopens the tabs, and
/// turn into the new client.
fn go(record: &Record, saved: &Path) -> ! {
    let session = &record.session;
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

    // The background copy writes to a log: the client owns this terminal.
    let log_path = state_dir()
        .and_then(|dir| {
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            Ok(dir.join(format!("{session}-{}.log", stamp())))
        })
        .unwrap_or_else(|e| fail(&e));
    let log = fs::File::create(&log_path)
        .unwrap_or_else(|e| fail(&format!("cannot write {}: {e}", log_path.display())));
    let me = std::env::current_exe().unwrap_or_else(|e| fail(&format!("cannot find myself: {e}")));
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
        .stdout(log.try_clone().unwrap_or_else(|e| fail(&e.to_string())))
        .stderr(log);
    // SAFETY: setsid is async-signal-safe. Its own session keeps the copy
    // running when this terminal closes.
    unsafe {
        starter.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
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
