//! The pure parts of `cockpit-restart`: build the record of a session, print
//! the plan, and build the zellij commands that reopen it.
//!
//! The record lists each tab in order, with its Claude Code panes: their
//! folder and their conversation id. Claude Code keeps a registry of its
//! running sessions in `~/.claude/sessions/<pid>.json`. A process inside a
//! zellij pane has `ZELLIJ_SESSION_NAME` and `ZELLIJ_PANE_ID` in its
//! environment. Together with `zellij action list-panes --json`, they tell
//! which conversation runs in which pane of which tab.
//!
//! `running` reads the registry and `/proc`. The other reads of files and
//! the zellij calls live in `src/bin/restart.rs`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The program to run when the one a pane ran is gone.
pub const DEFAULT_PROGRAM: &str = "claude";

/// `--save` keeps this many records per session, and deletes older ones.
/// It saves only when the session changed, so this covers days of work.
pub const AUTO_KEEP: usize = 100;

/// What gets saved, and what `--from` reads back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// The format of this file. Python records have none, and read as 1.
    #[serde(default = "first_version")]
    pub version: u32,
    pub session: String,
    /// When the record was made, in local time. Empty in old records.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub saved_at: String,
    /// Tabs in order. Only tabs with at least one Claude pane are kept.
    pub tabs: Vec<Tab>,
    /// Conversations that run outside a pane. They are listed, not reopened.
    #[serde(default)]
    pub background: Vec<Background>,
}

fn first_version() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub name: String,
    /// Top to bottom, then left to right. Never empty in a built record.
    pub panes: Vec<Agent>,
}

/// One Claude Code pane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub cwd: String,
    /// The conversation id, for `--resume`.
    pub id: String,
    /// The conversation name, as Claude Code shows it. Can be empty.
    #[serde(default)]
    pub name: String,
    /// The Claude Code program that ran in the pane.
    #[serde(default = "default_program")]
    pub program: String,
}

fn default_program() -> String {
    DEFAULT_PROGRAM.to_string()
}

/// A conversation that is not in a pane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Background {
    /// Python records saved the whole registry entry, with `sessionId`.
    #[serde(alias = "sessionId")]
    pub id: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub name: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub cwd: String,
}

fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// One running Claude Code process, read from the registry and `/proc`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Found {
    pub pid: u32,
    /// The conversation id.
    pub id: String,
    pub name: String,
    pub cwd: String,
    /// `interactive` for a Claude in a terminal. Anything else runs in the
    /// background.
    pub kind: String,
    /// When the process started, from the registry. Used to pick one when
    /// two share a pane.
    pub started_at: u64,
    pub program: String,
    /// `ZELLIJ_SESSION_NAME` of the process, if any.
    pub zellij_session: Option<String>,
    /// `ZELLIJ_PANE_ID` of the process, if any.
    pub pane_id: Option<String>,
}

/// The fields of a registry file `~/.claude/sessions/<pid>.json` we use.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryEntry {
    pub session_id: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub name: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub cwd: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub kind: String,
    #[serde(default)]
    pub started_at: u64,
    /// Field 22 of `/proc/<pid>/stat` when Claude Code started.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub proc_start: String,
}

/// Every live process in Claude Code's registry, `<home>/.claude/sessions`.
/// `cockpit-restart` reopens them, and `cockpit-tree` leaves them out of the
/// past conversations.
pub fn running(home: &Path) -> Vec<Found> {
    let Ok(files) = std::fs::read_dir(home.join(".claude/sessions")) else {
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
        let Some(entry) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<RegistryEntry>(&t).ok())
        else {
            continue;
        };
        let proc_dir = PathBuf::from(format!("/proc/{pid}"));
        let stat = std::fs::read_to_string(proc_dir.join("stat")).ok();
        if !is_live(&entry, stat.as_deref()) {
            continue;
        }
        let env = std::fs::read(proc_dir.join("environ"))
            .map(|raw| parse_environ(&raw))
            .unwrap_or_default();
        let exe = std::fs::read_link(proc_dir.join("exe"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        found.push(Found {
            pid,
            id: entry.session_id,
            name: entry.name,
            cwd: entry.cwd,
            kind: entry.kind,
            started_at: entry.started_at,
            program: choose_program(exe.as_deref()),
            zellij_session: env.get("ZELLIJ_SESSION_NAME").cloned(),
            pane_id: env.get("ZELLIJ_PANE_ID").cloned(),
        });
    }
    found
}

/// The `KEY=value` pairs of a `/proc/<pid>/environ` file.
pub fn parse_environ(raw: &[u8]) -> HashMap<String, String> {
    raw.split(|b| *b == 0)
        .filter_map(|kv| {
            let kv = String::from_utf8_lossy(kv);
            let (k, v) = kv.split_once('=')?;
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

/// Field 22 of `/proc/<pid>/stat`: when the process started, in clock ticks
/// since boot. The process name in field 2 can hold spaces and `)`, so the
/// fields are counted from the last `)`.
pub fn start_time(stat: &str) -> Option<&str> {
    let rest = &stat[stat.rfind(')')? + 1..];
    // After the name come fields 3, 4, ... so field 22 is the 20th.
    rest.split_whitespace().nth(19)
}

/// True when the registry entry belongs to the process that runs now. A
/// registry file can outlive its process, and the pid can go to another one.
pub fn is_live(entry: &RegistryEntry, stat: Option<&str>) -> bool {
    match stat.and_then(start_time) {
        Some(now) => entry.proc_start.is_empty() || entry.proc_start == now,
        None => false,
    }
}

/// The program to resume a conversation with, from the `/proc/<pid>/exe`
/// link of the process.
///
/// The exact binary keeps the same Claude Code version. It falls back to
/// `claude` when there is no link, when the binary was deleted (an update
/// removed it), or when it is a script runtime like `node`, which needs
/// its script.
pub fn choose_program(exe: Option<&str>) -> String {
    let Some(exe) = exe.filter(|e| !e.is_empty()) else {
        return default_program();
    };
    if exe.ends_with(" (deleted)") {
        return default_program();
    }
    let base = Path::new(exe)
        .file_name()
        .and_then(|b| b.to_str())
        .unwrap_or_default();
    if matches!(base, "node" | "nodejs" | "bun" | "deno") {
        return default_program();
    }
    exe.to_string()
}

/// The program to run now. A full path that no longer exists, from an old
/// record, becomes `claude`.
pub fn runnable(program: &str, exists: impl Fn(&Path) -> bool) -> String {
    if program.starts_with('/') && !exists(Path::new(program)) {
        return default_program();
    }
    program.to_string()
}

/// Build the record of `session` from `zellij action list-panes --json` and
/// the running Claude Code processes.
///
/// Tabs come in `tab_position` order, panes top to bottom then left to
/// right, floating panes last. Plugin panes, panes without Claude and tabs
/// without Claude are left out. A Claude whose pane is not in the list is
/// put with the background ones, so it is still listed.
pub fn build(session: &str, panes: &Value, found: &[Found]) -> Record {
    let mine: Vec<&Found> = found
        .iter()
        .filter(|f| f.zellij_session.as_deref() == Some(session))
        .collect();

    // The interactive Claude of each pane. When two share a pane, the first
    // started one is the one the user sees: the other runs under it.
    let mut by_pane: HashMap<&str, &Found> = HashMap::new();
    let mut background = Vec::new();
    for f in &mine {
        match (f.kind.as_str(), f.pane_id.as_deref()) {
            ("interactive", Some(pane)) => {
                let keep = by_pane
                    .get(pane)
                    .is_none_or(|old| (f.started_at, f.pid) < (old.started_at, old.pid));
                if keep {
                    if let Some(old) = by_pane.insert(pane, f) {
                        background.push(old);
                    }
                } else {
                    background.push(f);
                }
            }
            _ => background.push(f),
        }
    }

    let mut terminals: Vec<&Value> = panes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| !p["is_plugin"].as_bool().unwrap_or(false))
        .collect();
    let num = |p: &Value, key: &str| p[key].as_u64().unwrap_or(0);
    terminals.sort_by_key(|p| {
        (
            num(p, "tab_position"),
            p["is_floating"].as_bool().unwrap_or(false),
            num(p, "pane_y"),
            num(p, "pane_x"),
            num(p, "id"),
        )
    });

    let mut tabs: BTreeMap<u64, Tab> = BTreeMap::new();
    for p in terminals {
        let Some(id) = p["id"].as_u64() else { continue };
        let Some(f) = by_pane.remove(id.to_string().as_str()) else {
            continue;
        };
        let cwd = if f.cwd.is_empty() {
            p["pane_cwd"].as_str().unwrap_or_default().to_string()
        } else {
            f.cwd.clone()
        };
        tabs.entry(num(p, "tab_position"))
            .or_insert_with(|| Tab {
                name: p["tab_name"].as_str().unwrap_or_default().to_string(),
                panes: Vec::new(),
            })
            .panes
            .push(Agent {
                cwd,
                id: f.id.clone(),
                name: f.name.clone(),
                program: f.program.clone(),
            });
    }

    // Claude processes whose pane was not found.
    background.extend(by_pane.into_values());
    background.sort_by_key(|f| (f.started_at, f.pid));

    Record {
        version: first_version(),
        session: session.to_string(),
        saved_at: String::new(),
        tabs: tabs.into_values().collect(),
        background: background
            .into_iter()
            .map(|f| Background {
                id: f.id.clone(),
                name: f.name.clone(),
                cwd: f.cwd.clone(),
            })
            .collect(),
    }
}

/// Quote `s` for a POSIX shell.
pub fn quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@%+=:,./-_".contains(&b));
    if safe {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The command a pane runs to resume its conversation. A login shell, so
/// the agent gets the usual environment (PATH, tokens, ...).
pub fn command(program: &str, id: &str) -> Vec<String> {
    vec![
        "bash".into(),
        "-lc".into(),
        format!("exec {} --resume {}", quote(program), quote(id)),
    ]
}

/// The command a pane runs to start a new conversation. A login shell too,
/// like `command`.
pub fn start_command(program: &str) -> Vec<String> {
    vec![
        "bash".into(),
        "-lc".into(),
        format!("exec {}", quote(program)),
    ]
}

/// The `zellij action` arguments that open a tab with its first pane.
pub fn new_tab_args(name: &str, cwd: &str, command: &[String]) -> Vec<String> {
    let mut args = vec!["new-tab".to_string()];
    if !name.is_empty() {
        args.extend(["--name".into(), name.into()]);
    }
    if !cwd.is_empty() {
        args.extend(["--cwd".into(), cwd.into()]);
    }
    args.push("--".into());
    args.extend(command.iter().cloned());
    args
}

/// The `zellij action` arguments that add a pane to the tab `tab_id`.
pub fn new_pane_args(tab_id: u64, cwd: &str, command: &[String]) -> Vec<String> {
    let mut args = vec![
        "new-pane".to_string(),
        "--tab-id".into(),
        tab_id.to_string(),
    ];
    if !cwd.is_empty() {
        args.extend(["--cwd".into(), cwd.into()]);
    }
    args.push("--".into());
    args.extend(command.iter().cloned());
    args
}

/// The tab id `zellij action new-tab` prints.
pub fn parse_tab_id(out: &str) -> Option<u64> {
    out.trim().parse().ok()
}

/// The ids of the tabs in `zellij action list-tabs --json`.
pub fn tab_ids(list_tabs: &Value) -> Vec<u64> {
    list_tabs
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["tab_id"].as_u64())
        .collect()
}

/// What `zellij list-sessions --no-formatting` says about `session` after
/// its name, or None when it does not list it. Each line is a name, then
/// ` [Created 2m ago] ` and the state. A name can hold spaces, brackets and
/// the word EXITED, so the name ends at the last ` [Created `.
fn details<'a>(list_sessions: &'a str, session: &str) -> Option<&'a str> {
    list_sessions
        .lines()
        .map(|l| l.rsplit_once(" [Created ").unwrap_or((l, "")))
        .find_map(|(name, details)| (name == session).then_some(details))
}

/// True when `zellij list-sessions --no-formatting` lists `session`.
pub fn is_listed(list_sessions: &str, session: &str) -> bool {
    details(list_sessions, session).is_some()
}

/// True when `zellij list-sessions --no-formatting` lists `session` as
/// running. An exited session waits to be resurrected: it has no panes to
/// read.
pub fn is_running(list_sessions: &str, session: &str) -> bool {
    details(list_sessions, session).is_some_and(|d| !d.contains("EXITED"))
}

/// True when two records reopen the same tabs. The time they were saved
/// does not count.
pub fn same_content(a: &Record, b: &Record) -> bool {
    a.session == b.session && a.tabs == b.tabs && a.background == b.background
}

/// When the computer booted, in seconds since 1970, from the `btime` line
/// of `/proc/stat`.
pub fn boot_time(proc_stat: &str) -> Option<i64> {
    proc_stat
        .lines()
        .find_map(|l| l.strip_prefix("btime "))
        .and_then(|v| v.trim().parse().ok())
}

/// A saved record, as `--before-boot` sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    pub path: PathBuf,
    pub session: String,
    /// When it was saved, in milliseconds since 1970.
    pub time: i64,
    pub tabs: usize,
}

/// The newest record of `session` with at least one tab, saved before
/// `boot`, in milliseconds since 1970.
pub fn newest_before<'a>(saved: &'a [Saved], session: &str, boot: i64) -> Option<&'a Saved> {
    saved
        .iter()
        .filter(|s| s.session == session && s.time < boot && s.tabs > 0)
        .max_by_key(|s| s.time)
}

/// The files to delete so only the `keep` newest stay. Each file comes with
/// the time it was written, in any unit.
pub fn to_prune(files: &[(PathBuf, i64)], keep: usize) -> Vec<PathBuf> {
    let mut sorted: Vec<&(PathBuf, i64)> = files.iter().collect();
    // Newest first. The name breaks a tie, so the result never depends on
    // the order of the folder listing.
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    sorted.into_iter().skip(keep).map(|f| f.0.clone()).collect()
}

/// True when `zellij action list-clients` shows a client. Its output is a
/// header line, then one line per client.
pub fn has_client(list_clients: &str) -> bool {
    list_clients.lines().skip(1).any(|l| !l.trim().is_empty())
}

/// What `cockpit-restart` prints before it does anything.
pub fn plan(record: &Record, saved: &Path) -> String {
    let mut out = format!(
        "Session '{}', {} tabs, saved to {}:\n",
        record.session,
        record.tabs.len(),
        saved.display()
    );
    for (i, tab) in record.tabs.iter().enumerate() {
        for (j, pane) in tab.panes.iter().enumerate() {
            let place = if j == 0 {
                format!("{}. {}", i + 1, tab.name)
            } else {
                "   (second pane)".to_string()
            };
            let name = if pane.name.is_empty() {
                "-"
            } else {
                &pane.name
            };
            out += &format!("  {place:24} {name:32} {}\n", pane.cwd);
            out += &format!(
                "  {:24} cd {} && claude --resume {}\n",
                "",
                quote(&pane.cwd),
                pane.id
            );
        }
    }
    for b in &record.background {
        // `~` stays unquoted, so the shell expands it.
        let cwd = if b.cwd.is_empty() {
            "~".to_string()
        } else {
            quote(&b.cwd)
        };
        out += &format!(
            "  Background session '{}' is not in a pane. Resume it with:\n",
            b.name
        );
        out += &format!("    cd {cwd} && claude --resume {}\n", b.id);
    }
    out
}

/// The command line of `cockpit-restart`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cli {
    pub session: Option<String>,
    pub go: bool,
    pub from: Option<PathBuf>,
    /// Internal: wait for a client, then open the tabs of `from`. The
    /// restart starts itself again with this flag, in the background.
    pub reopen: bool,
    /// Save a record if the session changed, delete old saved records, and
    /// do nothing else. A timer runs this.
    pub save: bool,
    /// Use the newest record saved before this computer booted.
    pub before_boot: bool,
    pub help: bool,
}

/// Parse the arguments after the program name.
pub fn parse_args(args: &[String]) -> Result<Cli, String> {
    let mut cli = Cli::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--go" => cli.go = true,
            "--reopen" => cli.reopen = true,
            "--save" => cli.save = true,
            "--before-boot" => cli.before_boot = true,
            "-h" | "--help" => cli.help = true,
            "--from" => {
                let file = it.next().ok_or("--from needs a file")?;
                cli.from = Some(PathBuf::from(file));
            }
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if cli.session.is_some() => return Err(format!("one session only, got {s} too")),
            s => cli.session = Some(s.to_string()),
        }
    }
    if cli.reopen && (cli.from.is_none() || cli.session.is_none()) {
        return Err("--reopen needs --from FILE and a session".into());
    }
    if cli.save && (cli.go || cli.from.is_some() || cli.before_boot || cli.reopen) {
        return Err("--save takes only a session".into());
    }
    if cli.before_boot && cli.from.is_some() {
        return Err("use --before-boot or --from FILE, not both".into());
    }
    Ok(cli)
}

/// Where records are saved: `$XDG_STATE_HOME/cockpit-restart`, else
/// `$HOME/.local/state/cockpit-restart`.
pub fn state_dir(xdg_state_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    let base = match (xdg_state_home.filter(|v| !v.is_empty()), home) {
        (Some(x), _) => PathBuf::from(x),
        (None, Some(h)) if !h.is_empty() => PathBuf::from(h).join(".local/state"),
        _ => return None,
    };
    Some(base.join("cockpit-restart"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pane(id: u64, tab: u64, tab_name: &str, x: u64, y: u64) -> Value {
        json!({
            "id": id, "is_plugin": false, "is_floating": false,
            "tab_position": tab, "tab_name": tab_name,
            "pane_x": x, "pane_y": y, "pane_cwd": "/pane/cwd",
        })
    }

    fn claude(pid: u32, pane: &str, id: &str, cwd: &str) -> Found {
        Found {
            pid,
            id: id.into(),
            name: format!("name-{id}"),
            cwd: cwd.into(),
            kind: "interactive".into(),
            started_at: pid as u64,
            program: "/bin/claude".into(),
            zellij_session: Some("work".into()),
            pane_id: Some(pane.into()),
        }
    }

    fn agent(id: &str, cwd: &str) -> Agent {
        Agent {
            cwd: cwd.into(),
            id: id.into(),
            name: format!("name-{id}"),
            program: "/bin/claude".into(),
        }
    }

    #[test]
    fn two_panes_in_one_tab_come_top_to_bottom_then_left_to_right() {
        let panes = json!([
            pane(3, 0, "hub", 160, 1),
            pane(1, 0, "hub", 0, 30),
            pane(2, 0, "hub", 0, 1),
        ]);
        let found = [
            claude(10, "1", "c-1", "/a"),
            claude(11, "2", "c-2", "/b"),
            claude(12, "3", "c-3", "/c"),
        ];
        let record = build("work", &panes, &found);
        assert_eq!(
            record.tabs,
            vec![Tab {
                name: "hub".into(),
                panes: vec![agent("c-2", "/b"), agent("c-3", "/c"), agent("c-1", "/a")],
            }]
        );
        assert!(record.background.is_empty());
    }

    #[test]
    fn tabs_follow_tab_position_not_pane_ids() {
        let panes = json!([
            pane(1, 2, "third", 0, 1),
            pane(2, 0, "first", 0, 1),
            pane(3, 1, "second", 0, 1),
        ]);
        let found = [
            claude(10, "1", "c-1", "/a"),
            claude(11, "2", "c-2", "/b"),
            claude(12, "3", "c-3", "/c"),
        ];
        let names: Vec<String> = build("work", &panes, &found)
            .tabs
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["first", "second", "third"]);
    }

    #[test]
    fn a_plugin_pane_with_the_same_id_is_ignored() {
        // Plugin and terminal panes count their ids apart, so both can be 1.
        let panes = json!([
            {"id": 1, "is_plugin": true, "tab_position": 0, "tab_name": "bars",
             "pane_x": 0, "pane_y": 0},
            pane(1, 1, "code", 0, 1),
        ]);
        let record = build("work", &panes, &[claude(10, "1", "c-1", "/a")]);
        assert_eq!(
            record.tabs,
            vec![Tab {
                name: "code".into(),
                panes: vec![agent("c-1", "/a")]
            }]
        );
    }

    #[test]
    fn panes_and_tabs_without_claude_are_left_out() {
        let panes = json!([
            pane(1, 0, "shell only", 0, 1),
            pane(2, 1, "mixed", 0, 1),
            pane(3, 1, "mixed", 80, 1),
        ]);
        let record = build("work", &panes, &[claude(10, "3", "c-3", "/c")]);
        assert_eq!(
            record.tabs,
            vec![Tab {
                name: "mixed".into(),
                panes: vec![agent("c-3", "/c")]
            }]
        );
    }

    #[test]
    fn background_sessions_are_listed_not_placed() {
        let panes = json!([pane(1, 0, "code", 0, 1)]);
        let mut bg = claude(20, "1", "bg-1", "/bg");
        bg.kind = "bg".into();
        let mut lost = claude(21, "99", "lost-1", "/lost");
        lost.name = "lost".into();
        let record = build("work", &panes, &[claude(10, "1", "c-1", "/a"), bg, lost]);
        assert_eq!(record.tabs[0].panes, vec![agent("c-1", "/a")]);
        assert_eq!(
            record.background,
            vec![
                Background {
                    id: "bg-1".into(),
                    name: "name-bg-1".into(),
                    cwd: "/bg".into()
                },
                Background {
                    id: "lost-1".into(),
                    name: "lost".into(),
                    cwd: "/lost".into()
                },
            ]
        );
    }

    #[test]
    fn other_sessions_and_plain_processes_are_ignored() {
        let panes = json!([pane(1, 0, "code", 0, 1)]);
        let mut other = claude(10, "1", "other", "/o");
        other.zellij_session = Some("elsewhere".into());
        let mut outside = claude(11, "1", "outside", "/o");
        outside.zellij_session = None;
        let record = build("work", &panes, &[other, outside]);
        assert!(record.tabs.is_empty());
        assert!(record.background.is_empty());
    }

    #[test]
    fn the_first_started_claude_owns_its_pane() {
        let panes = json!([pane(1, 0, "code", 0, 1)]);
        let outer = claude(10, "1", "outer", "/a");
        let inner = claude(11, "1", "inner", "/a");
        let record = build("work", &panes, &[inner, outer]);
        assert_eq!(record.tabs[0].panes[0].id, "outer");
        assert_eq!(record.background[0].id, "inner");
    }

    #[test]
    fn a_missing_cwd_uses_the_pane_folder() {
        let panes = json!([pane(1, 0, "code", 0, 1)]);
        let record = build("work", &panes, &[claude(10, "1", "c-1", "")]);
        assert_eq!(record.tabs[0].panes[0].cwd, "/pane/cwd");
    }

    #[test]
    fn floating_panes_come_last() {
        let mut float = pane(1, 0, "code", 0, 0);
        float["is_floating"] = json!(true);
        let panes = json!([float, pane(2, 0, "code", 0, 5)]);
        let record = build(
            "work",
            &panes,
            &[
                claude(10, "1", "float", "/f"),
                claude(11, "2", "tiled", "/t"),
            ],
        );
        let ids: Vec<&str> = record.tabs[0].panes.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["tiled", "float"]);
    }

    #[test]
    fn environ_is_split_on_nul_and_the_first_equal_sign() {
        let env = parse_environ(b"ZELLIJ_PANE_ID=4\0A=b=c\0junk\0\0");
        assert_eq!(env["ZELLIJ_PANE_ID"], "4");
        assert_eq!(env["A"], "b=c");
        assert_eq!(env.len(), 2);
    }

    #[test]
    fn start_time_skips_a_name_with_spaces_and_parens() {
        let stat = "123 (my (odd) name) S 1 123 123 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 9 0 78359369 1000 50";
        assert_eq!(start_time(stat), Some("78359369"));
        assert_eq!(start_time("garbage"), None);
    }

    #[test]
    fn a_registry_file_counts_only_for_its_own_process() {
        let entry: RegistryEntry = serde_json::from_str(
            r#"{"sessionId": "s", "kind": "interactive", "procStart": "78359369"}"#,
        )
        .unwrap();
        let stat =
            |start: &str| format!("1 (claude) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 9 0 {start} 1 1");
        assert!(is_live(&entry, Some(&stat("78359369"))));
        // The pid went to another process.
        assert!(!is_live(&entry, Some(&stat("99"))));
        // The process is gone.
        assert!(!is_live(&entry, None));
    }

    #[test]
    fn program_falls_back_to_claude() {
        let mise = "/home/me/.local/share/mise/installs/claude/2.1.330/claude";
        assert_eq!(choose_program(Some(mise)), mise);
        assert_eq!(choose_program(None), "claude");
        assert_eq!(choose_program(Some("")), "claude");
        assert_eq!(choose_program(Some(&format!("{mise} (deleted)"))), "claude");
        assert_eq!(choose_program(Some("/usr/bin/node")), "claude");
    }

    #[test]
    fn a_program_that_is_gone_now_becomes_claude() {
        assert_eq!(runnable("/old/claude", |_| false), "claude");
        assert_eq!(runnable("/new/claude", |_| true), "/new/claude");
        assert_eq!(runnable("claude", |_| false), "claude");
    }

    #[test]
    fn quote_keeps_plain_words_and_wraps_the_rest() {
        assert_eq!(quote("/home/me/Work"), "/home/me/Work");
        assert_eq!(quote("/home/me/My Work"), "'/home/me/My Work'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn command_execs_the_program_in_a_login_shell() {
        assert_eq!(
            command("/opt/my claude", "c-1"),
            ["bash", "-lc", "exec '/opt/my claude' --resume c-1"]
        );
    }

    #[test]
    fn start_command_execs_the_program_in_a_login_shell() {
        assert_eq!(start_command("claude"), ["bash", "-lc", "exec claude"]);
        assert_eq!(
            start_command("/opt/my claude"),
            ["bash", "-lc", "exec '/opt/my claude'"]
        );
    }

    // It reads the start time of this process from /proc.
    #[cfg(target_os = "linux")]
    #[test]
    fn running_reads_only_live_entries() {
        let home = std::env::temp_dir().join(format!("cockpit-running-{}", std::process::id()));
        let sessions = home.join(".claude/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        // This test process is alive, with a real start time.
        let me = std::process::id();
        let stat = std::fs::read_to_string(format!("/proc/{me}/stat")).unwrap();
        let start = start_time(&stat).unwrap().to_owned();
        std::fs::write(
            sessions.join(format!("{me}.json")),
            format!(r#"{{"sessionId":"live","kind":"interactive","procStart":"{start}"}}"#),
        )
        .unwrap();
        // Same pid, other start time: the pid went to another process.
        std::fs::write(
            sessions.join("1.json"),
            r#"{"sessionId":"reused","procStart":"1"}"#,
        )
        .unwrap();
        // Not a registry entry.
        std::fs::write(sessions.join("2.json"), r#"{"peerToken":"x"}"#).unwrap();
        std::fs::write(sessions.join("notes.txt"), "x").unwrap();
        let ids: Vec<String> = running(&home).into_iter().map(|f| f.id).collect();
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(ids, ["live"]);
    }

    #[test]
    fn tab_and_pane_args() {
        let cmd = command("claude", "c-1");
        assert_eq!(
            new_tab_args("hub", "/a", &cmd),
            [
                "new-tab",
                "--name",
                "hub",
                "--cwd",
                "/a",
                "--",
                "bash",
                "-lc",
                "exec claude --resume c-1"
            ]
        );
        assert_eq!(new_tab_args("", "", &cmd)[..2], ["new-tab", "--"]);
        assert_eq!(
            new_pane_args(7, "/b", &cmd),
            [
                "new-pane",
                "--tab-id",
                "7",
                "--cwd",
                "/b",
                "--",
                "bash",
                "-lc",
                "exec claude --resume c-1"
            ]
        );
    }

    #[test]
    fn a_session_is_listed_by_its_exact_name() {
        let out = "cockpit [Created 9days ago] (current)\n\
                   work-2 [Created 1h ago] (EXITED - attach to resurrect)\n";
        assert!(is_listed(out, "cockpit"));
        assert!(is_listed(out, "work-2"));
        assert!(!is_listed(out, "work"));
        assert!(!is_listed(out, "cock"));
        assert!(!is_listed("", "cockpit"));
    }

    #[test]
    fn an_exited_session_is_not_running() {
        let out = "cockpit [Created 9days ago] (current)\n\
                   work [Created 1h ago] (EXITED - attach to resurrect)\n";
        assert!(is_running(out, "cockpit"));
        assert!(!is_running(out, "work"));
        assert!(!is_running(out, "cock"));
        assert!(!is_running("", "cockpit"));
    }

    #[test]
    fn exited_in_a_session_name_is_not_its_state() {
        let running = "EXITED-x [Created 1s ago] \n";
        assert!(is_listed(running, "EXITED-x"));
        assert!(is_running(running, "EXITED-x"));
        let exited = "EXITED-x [Created 1h ago] (EXITED - attach to resurrect)\n";
        assert!(is_listed(exited, "EXITED-x"));
        assert!(!is_running(exited, "EXITED-x"));
    }

    #[test]
    fn a_session_is_not_taken_for_one_with_a_longer_name() {
        let out = "my work [Created 1s ago] \n\
                   a [Created b [Created 2m ago] (current)\n";
        for name in ["my work", "a [Created b"] {
            assert!(is_listed(out, name), "{name}");
            assert!(is_running(out, name), "{name}");
        }
        for name in ["my", "work", "my work ", "a"] {
            assert!(!is_listed(out, name), "{name}");
            assert!(!is_running(out, name), "{name}");
        }
    }

    #[test]
    fn same_content_ignores_when_it_was_saved() {
        let a = Record {
            version: 2,
            session: "cockpit".into(),
            saved_at: "2026-12-09T19:20:00-05:00".into(),
            tabs: vec![Tab {
                name: "API".into(),
                panes: vec![agent("c-1", "/w")],
            }],
            background: vec![],
        };
        let mut b = a.clone();
        b.saved_at = "2026-12-09T19:25:00-05:00".into();
        assert!(same_content(&a, &b));
        b.tabs[0].name = "API v2".into();
        assert!(!same_content(&a, &b));
        let mut c = a.clone();
        c.tabs[0].panes[0].id = "c-2".into();
        assert!(!same_content(&a, &c));
    }

    #[test]
    fn boot_time_reads_btime() {
        let stat = "cpu  1 2 3\nintr 9\nbtime 1765327440\nprocesses 12\n";
        assert_eq!(boot_time(stat), Some(1765327440));
        assert_eq!(boot_time("cpu  1 2 3\n"), None);
    }

    #[test]
    fn newest_before_boot_skips_later_empty_and_other_sessions() {
        let s = |p: &str, session: &str, time: i64, tabs: usize| Saved {
            path: PathBuf::from(p),
            session: session.into(),
            time,
            tabs,
        };
        let saved = [
            s("/old", "cockpit", 100, 3),
            s("/last", "cockpit", 190, 5),
            s("/empty", "cockpit", 195, 0),
            s("/other", "work", 199, 2),
            s("/after", "cockpit", 210, 5),
        ];
        let boot = 200;
        assert_eq!(
            newest_before(&saved, "cockpit", boot).map(|s| &s.path),
            Some(&PathBuf::from("/last"))
        );
        assert_eq!(newest_before(&saved, "cockpit", 50), None);
        assert_eq!(newest_before(&saved, "nosuch", boot), None);
    }

    #[test]
    fn to_prune_keeps_the_newest() {
        let f = |p: &str, t: i64| (PathBuf::from(p), t);
        let files = [f("/b", 20), f("/d", 40), f("/a", 10), f("/c", 30)];
        assert_eq!(
            to_prune(&files, 2),
            [PathBuf::from("/b"), PathBuf::from("/a")]
        );
        assert!(to_prune(&files, 4).is_empty());
        assert!(to_prune(&files, 10).is_empty());
        assert_eq!(to_prune(&files, 0).len(), 4);
    }

    #[test]
    fn zellij_outputs() {
        assert_eq!(parse_tab_id("12\n"), Some(12));
        assert_eq!(parse_tab_id(""), None);
        assert_eq!(
            tab_ids(&json!([{"tab_id": 1}, {"tab_id": 4}, {"name": "x"}])),
            [1, 4]
        );
        assert!(!has_client("CLIENT_ID  ZELLIJ_PANE_ID RUNNING_COMMAND\n"));
        assert!(!has_client(""));
        assert!(has_client(
            "CLIENT_ID  ZELLIJ_PANE_ID RUNNING_COMMAND\n1          terminal_3     bash\n"
        ));
    }

    #[test]
    fn plan_lists_tabs_panes_and_background() {
        let record = Record {
            version: 1,
            session: "work".into(),
            saved_at: String::new(),
            tabs: vec![Tab {
                name: "hub".into(),
                panes: vec![agent("c-1", "/a"), agent("c-2", "/my dir")],
            }],
            background: vec![Background {
                id: "bg-1".into(),
                name: "night job".into(),
                cwd: String::new(),
            }],
        };
        let text = plan(&record, Path::new("/state/work.json"));
        let want = [
            "Session 'work', 1 tabs, saved to /state/work.json:",
            "  1. hub                   name-c-1                         /a",
            "                           cd /a && claude --resume c-1",
            "     (second pane)         name-c-2                         /my dir",
            "                           cd '/my dir' && claude --resume c-2",
            "  Background session 'night job' is not in a pane. Resume it with:",
            "    cd ~ && claude --resume bg-1",
        ];
        assert_eq!(text.lines().collect::<Vec<_>>(), want);
    }

    #[test]
    fn a_record_round_trips_and_python_records_still_read() {
        let record = Record {
            version: 1,
            session: "work".into(),
            saved_at: "2026-12-02T14:05:00-05:00".into(),
            tabs: vec![Tab {
                name: "hub".into(),
                panes: vec![agent("c-1", "/a")],
            }],
            background: Vec::new(),
        };
        let text = serde_json::to_string_pretty(&record).unwrap();
        assert_eq!(serde_json::from_str::<Record>(&text).unwrap(), record);

        let python = r#"{"session": "cockpit",
            "tabs": [{"name": "UISG", "panes": [
                {"cwd": "/w", "id": "c-9", "name": "", "program": "/bin/claude"}]}],
            "background": [{"pid": 5, "sessionId": "bg-9", "cwd": "/w",
                "kind": "bg", "name": null}]}"#;
        let old: Record = serde_json::from_str(python).unwrap();
        assert_eq!(old.version, 1);
        assert_eq!(old.tabs[0].panes[0].id, "c-9");
        assert_eq!(old.background[0].id, "bg-9");
        assert_eq!(old.background[0].name, "");
    }

    #[test]
    fn args() {
        let parse = |a: &[&str]| parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(parse(&[]).unwrap(), Cli::default());
        assert_eq!(
            parse(&["--go", "work"]).unwrap(),
            Cli {
                session: Some("work".into()),
                go: true,
                ..Cli::default()
            }
        );
        assert_eq!(
            parse(&["--from", "/r.json", "--go"]).unwrap().from,
            Some(PathBuf::from("/r.json"))
        );
        assert!(parse(&["--from"]).is_err());
        assert!(parse(&["--force"]).is_err());
        assert!(parse(&["a", "b"]).is_err());
        assert!(parse(&["--reopen", "work"]).is_err());
        assert!(parse(&["--reopen", "--from", "/r.json", "work"]).is_ok());
        assert_eq!(
            parse(&["--save", "work"]).unwrap(),
            Cli {
                session: Some("work".into()),
                save: true,
                ..Cli::default()
            }
        );
        assert!(parse(&["--save", "--go"]).is_err());
        assert!(parse(&["--save", "--from", "/r.json"]).is_err());
        assert!(parse(&["--save", "--before-boot"]).is_err());
        assert!(parse(&["--go", "--before-boot"]).unwrap().before_boot);
        assert!(parse(&["--before-boot", "--from", "/r.json"]).is_err());
    }

    #[test]
    fn state_dir_prefers_xdg() {
        assert_eq!(
            state_dir(Some("/x"), Some("/h")),
            Some(PathBuf::from("/x/cockpit-restart"))
        );
        assert_eq!(
            state_dir(Some(""), Some("/h")),
            Some(PathBuf::from("/h/.local/state/cockpit-restart"))
        );
        assert_eq!(state_dir(None, None), None);
    }
}
