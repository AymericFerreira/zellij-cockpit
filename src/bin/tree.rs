//! cockpit-tree: every coding-agent pane in every zellij session, as a tree
//! grouped by repo.
//!
//! In a terminal it runs as a TUI that refreshes on its own: move with the
//! arrows or j/k, Enter jumps to the pane, → answers its question, o opens
//! a PR, y copies its link, x closes the pane once you say yes, z shows the
//! panes idle for more than a day, / filters the panes by what you type,
//! q quits. `n` opens a new tab with Claude Code in the selected pane's
//! repo, and `R` lists the repo's past conversations to resume one. `O`
//! opens the next PR that is ready to merge, without moving to it. `m`
//! opens the PR's map page, when `map_url` is set: see `zellij_cockpit::map`.
//! PR links and the URLs in the preview are clickable. With `--once`, or
//! when its output is not a terminal, it prints the tree once. With
//! `--popup`, a jump or a new tab also quits, so a floating pane opened by a
//! shortcut closes once it has done its job.
//!
//! With `--open-ready`, it starts as a popup that opens the PR ready to
//! merge: see `App::start_ready`.
//!
//! Beside the tree, a preview shows the last lines of the selected pane, so
//! you can read what an agent asks without jumping to it. `p` hides it.
//! When the pane waits on a numbered choice, like a permission prompt, `→`
//! answers it from the tree.
//!
//! With `--json`, it prints the tree once as JSON for scripts, and never
//! changes anything: see `zellij_cockpit::export`. `--questions` also reads
//! the question of each pane that needs you.
//!
//! `cockpit-tree question <session> <pane>` prints the question of one pane
//! as JSON, and `cockpit-tree answer <session> <pane> --seen <id> <number>`
//! (or `--next`, or `--text <text>`) does one step of its answer, with the
//! same safety check as the tree: see `zellij_cockpit::answer`.

use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use colored::Colorize;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};
use ratatui::{DefaultTerminal, Frame};
use serde_json::Value;

use zellij_cockpit::answer::{self, Asked, Outcome, Pane as _, Step, ZellijPane};
use zellij_cockpit::bar::{self, MUTED};
use zellij_cockpit::close::{self, Closing};
use zellij_cockpit::conversations::{self, Conversation};
use zellij_cockpit::link;
use zellij_cockpit::map::{self, Map};
use zellij_cockpit::opener::{self, Opener};
use zellij_cockpit::pr::{self, PaneTag};
use zellij_cockpit::preview;
use zellij_cockpit::process;
use zellij_cockpit::restart;
use zellij_cockpit::status;
use zellij_cockpit::tree::{self, Closes, Pane, Row, Target, Tone, Tree};

const ZELLIJ_TIMEOUT: Duration = Duration::from_secs(5);
const GIT_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the TUI reads the sessions again.
const REFRESH_EVERY: Duration = Duration::from_secs(2);
/// The TUI starts `cockpit-pr refresh` when the list of open PRs is older
/// than this, or missing. That covers the time after a reboot, before any
/// Claude session stops.
const OPEN_PRS_REFRESH_MS: u64 = 3 * 60 * 1000;
/// And at most this often.
const OPEN_PRS_START_EVERY: Duration = Duration::from_secs(60);
/// What Enter, `x`, `→`, `n`, `R` and `b` say on an open PR without a pane.
const NO_PANE: &str = "this PR has no pane";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // First: the text of `answer --text` can look like any flag.
    match args.first().map(String::as_str) {
        Some("question") => std::process::exit(question_command(&args[1..])),
        Some("answer") => std::process::exit(answer_command(&args[1..])),
        _ => {}
    }
    let once = args.iter().any(|a| a == "--once");
    let open_ready = args.iter().any(|a| a == "--open-ready");
    let popup = open_ready || args.iter().any(|a| a == "--popup");
    if open_ready
        && (once || args.iter().any(|a| a == "--json") || !std::io::stdout().is_terminal())
    {
        eprintln!(
            "cockpit-tree: --open-ready needs a terminal: it shows the tree when no PR or several PRs are ready"
        );
        std::process::exit(2);
    }
    if let Some(code) = json_mode(&args) {
        std::process::exit(code);
    }
    if once || !std::io::stdout().is_terminal() {
        match Reader::default().read() {
            Ok(snapshot) => {
                for e in snapshot.errors.iter().chain(&snapshot.status_error) {
                    eprintln!("cockpit-tree: {e}");
                }
                // Not a single session could be read: an empty tree would
                // say that no agent runs, which nobody knows.
                if snapshot.none_read() {
                    std::process::exit(1);
                }
                print(&snapshot.rows(false));
            }
            Err(e) => {
                eprintln!("cockpit-tree: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    // A wrong config.kdl shows in the footer, and `m` stays off.
    let (map, map_error) = match map::config_file().map(|path| map::load(&path)) {
        Some(Ok(map)) => (map, None),
        Some(Err(e)) => (None, Some(format!("config.kdl: {e}"))),
        None => (None, None),
    };
    let terminal = ratatui::init();
    let app = App {
        popup,
        ready_at_start: open_ready,
        close_on_open: open_ready,
        preview_on: true,
        map,
        message: map_error.clone(),
        map_error,
        ..App::default()
    };
    let result = app.run(terminal);
    ratatui::restore();
    if let Err(e) = result {
        eprintln!("cockpit-tree: {e}");
        std::process::exit(1);
    }
}

/// Everything read in one refresh.
struct Snapshot {
    tree: Tree,
    many_sessions: bool,
    now: u64,
    /// Sessions that could not be read this time. Their last panes are kept.
    errors: Vec<String>,
    /// Each session listed, and why it could not be read.
    sessions: Vec<zellij_cockpit::export::SessionRead>,
    /// The status file shows: `b` opens a repo's board page.
    board: bool,
    /// Some repo has a board link: the help shows `b`.
    board_links: bool,
    /// Why the status file could not be read.
    status_error: Option<String>,
}

impl Snapshot {
    fn rows(&self, show_folded: bool) -> Vec<Row> {
        tree::rows(&self.tree, show_folded, self.many_sessions, self.now)
    }

    /// True when sessions were listed, but not one could be read.
    fn none_read(&self) -> bool {
        !self.sessions.is_empty() && self.sessions.iter().all(|s| s.error.is_some())
    }
}

/// Reads the sessions, and keeps what helps the next read.
#[derive(Default)]
struct Reader {
    /// The repo root of each folder. Only found roots are kept, so a failed
    /// lookup is tried again next time.
    roots: HashMap<String, String>,
    /// The last panes read from each session, shown again when a read fails:
    /// one slow `zellij` call must not empty the tree.
    last: HashMap<String, Vec<Pane>>,
    /// Start `cockpit-pr refresh` when the list of open PRs is old. Only
    /// the TUI does: `--once` and `--json` change nothing.
    refresh_list: bool,
    /// When this reader last started `cockpit-pr refresh`.
    refresh_started: Option<Instant>,
}

impl Reader {
    /// Fails only when the sessions cannot be listed at all.
    fn read(&mut self) -> Result<Snapshot, String> {
        let now = now_ms();
        let sessions = sessions()?;
        let mut panes = Vec::new();
        let mut errors = Vec::new();
        let mut reads = Vec::new();
        for session in &sessions {
            let read = session_panes(session, now);
            reads.push(zellij_cockpit::export::SessionRead {
                name: session.clone(),
                error: read.as_ref().err().cloned(),
            });
            match read {
                Ok(read) => {
                    self.last.insert(session.clone(), read.clone());
                    panes.extend(read);
                }
                Err(e) => {
                    errors.push(e);
                    panes.extend(self.last.get(session).cloned().unwrap_or_default());
                }
            }
        }
        self.last.retain(|s, _| sessions.contains(s));
        let roots = &mut self.roots;
        let repos = tree::group(panes, |cwd| {
            if let Some(root) = roots.get(cwd) {
                return Some(root.clone());
            }
            let root = repo_root(cwd)?;
            roots.insert(cwd.to_owned(), root.clone());
            Some(root)
        });
        // Weekends are counted out in the local time zone.
        let mut tree = tree::fold(repos, now, &chrono::Local);
        // Read each time: another program rewrites it.
        let secs = now / 1000;
        let (found, status_error) = match status::file().map(|path| status::load(&path, secs)) {
            Some(Ok(found)) => (found, None),
            Some(Err(e)) => (None, Some(format!("status.json: {e}"))),
            None => (None, None),
        };
        let found = found.filter(|s| s.shown(secs));
        if let Some(found) = &found {
            tree::add_board(&mut tree, |path| found.note(path, secs));
        }
        // The tree never calls gh: it reads what `cockpit-pr refresh` saved.
        let list = pr::open_prs_path()
            .and_then(|path| pr::load_open_prs(&path))
            .unwrap_or_default();
        tree::add_open_prs(&mut tree, &list, now);
        if self.refresh_list {
            self.start_list_refresh(&list, now);
        }
        Ok(Snapshot {
            tree,
            many_sessions: sessions.len() > 1,
            now,
            errors,
            sessions: reads,
            board: found.is_some(),
            board_links: found.is_some_and(|s| s.has_links(secs)),
            status_error,
        })
    }

    /// Start `cockpit-pr refresh` in the background when the list of open
    /// PRs is missing or old, at most once a minute. `cockpit-pr` saves when
    /// it asked in the list, so this also holds across tree processes.
    fn start_list_refresh(&mut self, list: &pr::OpenPrs, now: u64) {
        let old = list.checked_ms == 0 || now.saturating_sub(list.checked_ms) > OPEN_PRS_REFRESH_MS;
        let asked_lately =
            now.saturating_sub(list.asked_ms) < OPEN_PRS_START_EVERY.as_millis() as u64;
        let started_lately = self
            .refresh_started
            .is_some_and(|at| at.elapsed() < OPEN_PRS_START_EVERY);
        if !old || asked_lately || started_lately {
            return;
        }
        self.refresh_started = Some(Instant::now());
        // Next to this program, as the install puts them, else on the PATH.
        let program = std::env::current_exe()
            .ok()
            .and_then(|me| Some(me.parent()?.join("cockpit-pr")))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| "cockpit-pr".into());
        let mut command = std::process::Command::new(program);
        command
            .arg("refresh")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // Its own process group: it outlives a tree that quits.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        // Wait for it on a thread, so it leaves no zombie behind.
        if let Ok(mut child) = command.spawn() {
            std::thread::spawn(move || child.wait());
        }
    }
}

fn sessions() -> Result<Vec<String>, String> {
    let out = process::run(
        "zellij",
        &["list-sessions", "--short", "--no-formatting"],
        ZELLIJ_TIMEOUT,
    )
    .map_err(|e| format!("cannot list the zellij sessions: {e}"))?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

/// The panes of a session, with their PR tags.
fn session_panes(session: &str, now: u64) -> Result<Vec<Pane>, String> {
    let list = list_panes(session)?;
    // Read the tags after the panes, never before: cockpit-pr saves a tag
    // before it renames the pane, so the tag we read is never older than the
    // title we saw. It is at most one rename ahead, and `previous` covers that.
    Ok(tree::panes(session, &list, &tags(), now))
}

/// Every pane of a session, as `list-panes --json` gives it.
fn list_panes(session: &str) -> Result<Value, String> {
    let out = process::run(
        "zellij",
        &[
            "--session",
            session,
            "action",
            "list-panes",
            "--json",
            "--all",
        ],
        ZELLIJ_TIMEOUT,
    )
    .map_err(|e| format!("cannot read session {session}: {e}"))?;
    serde_json::from_str(&out).map_err(|e| format!("cannot read session {session}: {e}"))
}

fn tags() -> Vec<PaneTag> {
    let Some(dir) = pr::cache_dir().map(|d| d.join("prs")) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .filter_map(|p| pr::load(&p))
        .collect()
}

/// The root the folder `cwd` groups under. See `tree::repo_root`.
fn repo_root(cwd: &str) -> Option<String> {
    if cwd.is_empty() {
        return None;
    }
    let git = |args: &[&str]| {
        let mut all = vec!["-C", cwd, "rev-parse"];
        all.extend_from_slice(args);
        process::run("git", &all, GIT_TIMEOUT).ok()
    };
    let out = git(&[
        "--path-format=absolute",
        "--git-common-dir",
        "--is-bare-repository",
    ])?;
    let mut lines = out.lines();
    let common = lines.next()?;
    let bare = lines.next() == Some("true");
    tree::repo_root(common, bare, || git(&["--show-toplevel"]))
}

/// Print the whole tree in one write. A closed pipe, as with `| head`, is fine.
fn print(rows: &[Row]) {
    let mut out = String::new();
    for row in rows {
        for s in &row.spans {
            let text = s.text.as_str();
            let colored = match s.tone {
                Tone::Plain => text.normal(),
                Tone::Bold => text.bold(),
                // By hand, so a pipe gets plain text like the other tones.
                Tone::Dim if colored::control::SHOULD_COLORIZE.should_colorize() => {
                    bar::muted(text).normal()
                }
                Tone::Dim => text.normal(),
                Tone::Red => text.red(),
                Tone::RedBold => text.red().bold(),
                Tone::Green => text.green(),
                Tone::Yellow => text.yellow(),
                Tone::Cyan => text.cyan(),
                Tone::Magenta => text.magenta(),
                Tone::MagentaBold => text.magenta().bold(),
            };
            out.push_str(&colored.to_string());
        }
        out.push('\n');
    }
    let _ = std::io::stdout().write_all(out.as_bytes());
}

/// `--json` prints the tree once as JSON, see `export`. `--questions` also
/// reads the dialog of each pane that needs you. Returns the exit code, or
/// None without `--json`.
fn json_mode(args: &[String]) -> Option<i32> {
    let questions = args.iter().any(|a| a == "--questions");
    if !args.iter().any(|a| a == "--json") {
        if questions {
            eprintln!("cockpit-tree: --questions needs --json");
            return Some(2);
        }
        return None;
    }
    let (report, code) = json_report(questions);
    let mut out = serde_json::to_string_pretty(&report).unwrap_or_default();
    out.push('\n');
    // A closed pipe, as with `| head`, is fine.
    let _ = std::io::stdout().write_all(out.as_bytes());
    Some(code)
}

/// The report, and the exit code: 1 when nothing could be read.
fn json_report(questions: bool) -> (zellij_cockpit::export::Report, i32) {
    use zellij_cockpit::export;
    let snapshot = match Reader::default().read() {
        Ok(snapshot) => snapshot,
        Err(e) => return (export::failed(now_ms(), &chrono::Local, questions, e), 1),
    };
    let (dialogs, mut errors) = if questions {
        let (dialogs, errors) = waiting_dialogs(&snapshot.tree);
        (Some(dialogs), errors)
    } else {
        (None, Vec::new())
    };
    let input = export::Input {
        tree: &snapshot.tree,
        sessions: &snapshot.sessions,
        now_ms: snapshot.now,
        questions: dialogs.as_ref(),
    };
    let mut branches: HashMap<String, Option<String>> = HashMap::new();
    let mut report = export::report(
        &input,
        &chrono::Local,
        |p| own_pane(&p.session, p.id),
        |cwd| {
            branches
                .entry(cwd.to_owned())
                .or_insert_with(|| branch(cwd))
                .clone()
        },
    );
    report.errors.append(&mut errors);
    let code = if snapshot.none_read() { 1 } else { 0 };
    (report, code)
}

/// The dialog of each pane that needs you, read with `dump-screen`. A pane
/// that cannot be read is an error, not a failed report.
fn waiting_dialogs(tree: &Tree) -> (HashMap<PaneKey, Asked>, Vec<zellij_cockpit::export::Error>) {
    let mut dialogs = HashMap::new();
    let mut errors = Vec::new();
    for (_, pane) in tree.panes() {
        if pane.status != tree::Status::NeedsYou {
            continue;
        }
        let key = (pane.session.clone(), pane.id);
        match answer::read(&mut zellij_pane(&key)) {
            Ok(Some(asked)) => {
                dialogs.insert(key, asked);
            }
            Ok(None) => {}
            Err(e) => errors.push(zellij_cockpit::export::Error {
                session: Some(pane.session.clone()),
                pane_id: Some(pane.id),
                message: format!("cannot read pane {}: {e}", pane.id),
            }),
        }
    }
    (dialogs, errors)
}

/// The branch checked out in `cwd`, or None outside git or on a detached
/// HEAD.
fn branch(cwd: &str) -> Option<String> {
    if cwd.is_empty() {
        return None;
    }
    let out = process::run("git", &["-C", cwd, "branch", "--show-current"], GIT_TIMEOUT).ok()?;
    Some(out.trim().to_owned()).filter(|b| !b.is_empty())
}

#[derive(Default)]
struct App {
    /// The last read, kept to show or hide the folded panes at once.
    snapshot: Option<Snapshot>,
    /// List the panes idle for more than a day under their row.
    show_folded: bool,
    rows: Vec<Row>,
    list: ListState,
    /// Shown in the footer until the next key: what a jump did, or why not.
    message: Option<String>,
    /// Shown in the footer until a read works again: why it failed.
    trouble: Option<String>,
    loaded: bool,
    /// Quit after a jump: the tree runs in a floating pane opened by a shortcut.
    popup: bool,
    /// A jump is running. Only one runs at a time: a second one could land
    /// after the first and leave you on the wrong pane.
    jumping: bool,
    /// Show the preview of the selected pane.
    preview_on: bool,
    /// The pane the preview thread was last asked to read.
    previewing: Option<PaneKey>,
    /// The last read of a pane, or why it failed.
    preview: Option<(PaneKey, Result<PaneRead, String>)>,
    /// "tab · repo" for each pane, as the preview's title.
    about: HashMap<PaneKey, String>,
    /// Choosing an answer to the selected pane's question.
    answering: Option<Answer>,
    /// An answer is being pressed. Only one at a time.
    pressing: bool,
    /// `→` came before this pane was read: answer once it is, if it is
    /// still the selected one.
    answer_wanted: Option<PaneKey>,
    /// The past conversations `R` lists, in place of the tree.
    resume: Option<Resume>,
    /// A new tab is being opened. Only one at a time.
    opening: bool,
    /// `x` asks in the footer whether to close this pane.
    closing: Option<Closing>,
    /// The pane being closed. Only one at a time.
    closing_now: Option<PaneKey>,
    /// Show only the panes that match this text. Empty: show them all.
    filter: String,
    /// The filter is being typed: every key goes to it.
    typing: bool,
    /// How many panes and open PRs without a pane match the filter, and
    /// how many there are.
    matched: (usize, usize),
    /// Show only the panes with a PR ready to merge, and only those PRs.
    ready_only: bool,
    /// The URL of the last PR `O` opened. The next `O` opens the one after.
    last_ready: Option<String>,
    /// `--open-ready`: open the ready PR once the first read is in.
    ready_at_start: bool,
    /// `--open-ready`: quit once a PR opens, so the popup closes.
    close_on_open: bool,
    /// `map_url` from config.kdl: `m` opens the PR's map page. None: `m`
    /// does nothing, and the footer leaves it out.
    map: Option<Map>,
    /// How many keys were pressed so far.
    keys: u64,
    /// Why config.kdl could not be read. `m` says it again, since the first
    /// key clears the footer.
    map_error: Option<String>,
}

/// A repo, as `n` and `R` use it.
#[derive(Clone)]
struct RepoAt {
    name: String,
    path: String,
}

/// The past conversations of a repo, to resume one.
struct Resume {
    /// Kept here: a refresh can move the selection in the tree meanwhile.
    repo: RepoAt,
    /// None while they are read.
    list: Option<Result<Vec<Conversation>, String>>,
    chosen: ListState,
}

/// What the preview read from a pane.
struct PaneRead {
    /// The useful lines, to show.
    lines: Vec<String>,
    /// The dialog or the form it waits on, if any.
    asked: Option<Asked>,
}

/// Answering a pane's question from the tree.
struct Answer {
    pane: PaneKey,
    /// The question as you saw it. The key is pressed only if the pane
    /// still shows this same question.
    asked: Asked,
    /// The highlighted row, from 0: a choice, or a form's button after them.
    choice: usize,
    /// The text typed for "Type something else", while it is typed.
    typing: Option<String>,
}

/// A pane in a zellij session.
type PaneKey = (String, u32);

/// What a jump or an open reports back to the screen. A close gives the
/// pane too, when it is gone.
enum Done {
    Jump {
        worked: bool,
        message: String,
    },
    /// A PR opened in a browser, or why not.
    Open {
        worked: bool,
        message: String,
    },
    /// A PR's map page or a repo's board page opened in a browser, or why
    /// not. `asked`: the number of keys pressed when `m` or `b` asked for
    /// it, see `App::keys`.
    Link {
        asked: u64,
        message: String,
    },
    /// What a step of an answer did in `pane`.
    Answer(PaneKey, Box<Outcome>),
    /// A new tab opened, or why not.
    Tab {
        worked: bool,
        message: String,
    },
    /// The past conversations of the repo at `path`.
    Past {
        path: String,
        list: Result<Vec<Conversation>, String>,
    },
    Close(Option<PaneKey>, String),
}

impl App {
    fn run(mut self, mut terminal: DefaultTerminal) -> std::io::Result<()> {
        // Read the sessions on a thread: a slow `zellij` or `git` call must
        // never freeze the keys.
        let (tx, rx) = mpsc::channel::<Result<Snapshot, String>>();
        let (wake, woken) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let mut reader = Reader {
                refresh_list: true,
                ..Reader::default()
            };
            loop {
                if tx.send(reader.read()).is_err() {
                    return;
                }
                // Refresh on time, or right away when asked.
                match woken.recv_timeout(REFRESH_EVERY) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        });

        // Jumping and opening a PR run on threads too, and report back here.
        let (done, results) = mpsc::channel::<Done>();

        // The preview reads the selected pane at once when the selection
        // moves, and again on each refresh. Each read runs on its own thread,
        // so a slow pane never holds back the next one. A pane is read once
        // at a time, so a stuck zellij cannot pile reads up.
        let (want, wanted) = mpsc::channel::<Option<PaneKey>>();
        let (read_tx, reads) = mpsc::channel::<(PaneKey, Result<PaneRead, String>)>();
        std::thread::spawn(move || {
            let reading = Arc::new(Mutex::new(HashSet::<PaneKey>::new()));
            let mut current: Option<PaneKey> = None;
            loop {
                match wanted.recv_timeout(REFRESH_EVERY) {
                    Ok(pane) => current = pane,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
                // Only the latest selection matters.
                while let Ok(pane) = wanted.try_recv() {
                    current = pane;
                }
                let Some(pane) = current.clone() else {
                    continue;
                };
                if !reading.lock().is_ok_and(|mut r| r.insert(pane.clone())) {
                    continue;
                }
                let (reading, read_tx) = (reading.clone(), read_tx.clone());
                std::thread::spawn(move || {
                    let read = read_pane(&pane);
                    if let Ok(mut r) = reading.lock() {
                        r.remove(&pane);
                    }
                    let _ = read_tx.send((pane, read));
                });
            }
        });

        loop {
            while let Ok(read) = rx.try_recv() {
                match read {
                    Ok(snapshot) => {
                        self.trouble = snapshot.errors.first().cloned();
                        self.about = about(&snapshot.tree);
                        // Wait for a read that worked: an empty tree would
                        // say that no PR is ready, which nobody knows.
                        let start = self.ready_at_start && !snapshot.none_read();
                        self.snapshot = Some(snapshot);
                        self.show();
                        if start {
                            self.ready_at_start = false;
                            self.start_ready(&done);
                        }
                    }
                    // Keep the last rows: they are better than nothing.
                    Err(e) => self.trouble = Some(e),
                }
            }
            while let Ok((pane, read)) = reads.try_recv() {
                if self.previewing.as_ref() == Some(&pane) {
                    let wanted = self.answer_wanted.as_ref() == Some(&pane);
                    self.preview = Some((pane, read));
                    if wanted {
                        self.answer_wanted = None;
                        self.start_answer();
                    }
                }
            }
            let selected = self.selected_pane().filter(|_| self.preview_on);
            // A `→` or an open answer belongs to one pane. When a refresh
            // moves the selection away from it, drop it: the key must never
            // go to a pane you do not see.
            let selected_key = self.selected_pane();
            if self.answer_wanted.is_some() && self.answer_wanted != selected_key {
                self.answer_wanted = None;
            }
            if !self.pressing
                && let Some(answer) = &self.answering
                && selected_key.as_ref() != Some(&answer.pane)
            {
                self.answering = None;
                self.message = Some("the pane moved or closed, answer it again".to_owned());
            }
            if let Some(c) = &self.closing
                && selected_key != Some((c.session.clone(), c.pane))
            {
                self.closing = None;
                self.message = Some("the pane moved or closed, press x again".to_owned());
            }
            if selected != self.previewing {
                self.previewing = selected.clone();
                let _ = want.send(selected);
            }
            while let Ok(result) = results.try_recv() {
                match result {
                    Done::Jump { worked, message } => {
                        self.jumping = false;
                        // The pane has focus now, so the popup has nothing left to do.
                        if worked && self.popup {
                            return Ok(());
                        }
                        self.message = Some(message);
                    }
                    Done::Open { worked, message } => {
                        // The PR is open, so the popup has nothing left to do.
                        if worked && self.close_on_open {
                            return Ok(());
                        }
                        self.message = Some(message);
                    }
                    // The popup stays: you may still want to open the PR.
                    Done::Link { asked, message } => self.link_done(asked, message),
                    Done::Answer(pane, outcome) => self.answered(pane, *outcome),
                    Done::Tab { worked, message } => {
                        self.opening = false;
                        // The new tab has focus, so the popup has nothing left to do.
                        if worked && self.popup {
                            return Ok(());
                        }
                        if worked {
                            self.resume = None;
                        }
                        self.message = Some(message);
                    }
                    Done::Past { path, list } => {
                        if let Some(resume) = self.resume.as_mut()
                            && resume.repo.path == path
                        {
                            let any = list.as_ref().is_ok_and(|l| !l.is_empty());
                            resume.chosen.select(any.then_some(0));
                            resume.list = Some(list);
                        }
                    }
                    Done::Close(closed, message) => {
                        self.closing_now = None;
                        self.message = Some(message);
                        // Stay where you were: on the next pane, not on
                        // the first row the next refresh would pick. When
                        // a refresh came first, `show` did it already.
                        let selected = self.selected_pane();
                        if closed.is_some()
                            && closed == selected
                            && let Some(at) = self.list.selected()
                        {
                            self.select(close::neighbour(&self.rows, at));
                        }
                        let _ = wake.send(());
                    }
                }
            }
            terminal.draw(|frame| self.draw(frame))?;
            let deadline = Instant::now() + Duration::from_millis(200);
            while Instant::now() < deadline {
                if !event::poll(deadline - Instant::now())? {
                    break;
                }
                let Event::Key(key) = event::read()? else {
                    continue;
                };
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                self.message = None;
                self.keys += 1;
                // Only `y` closes. Any other key keeps the pane.
                if let Some(closing) = self.closing.take() {
                    if key.code == KeyCode::Char('y') {
                        self.close(closing, &done);
                    } else {
                        self.message = Some(format!("kept {}", closing.name()));
                    }
                    break;
                }
                if self.answering.is_some() {
                    self.answer_key(key, &done);
                    break;
                }
                if self.resume.is_some() {
                    self.resume_key(key.code, &done);
                    break;
                }
                if self.typing {
                    if key.code == KeyCode::Char('c')
                        && key.modifiers.contains(KeyModifiers::CONTROL)
                    {
                        return Ok(());
                    }
                    self.filter_key(key);
                    break;
                }
                match key.code {
                    KeyCode::Esc if !self.filter.is_empty() => {
                        self.filter.clear();
                        self.show();
                    }
                    KeyCode::Esc if self.ready_only => {
                        self.ready_only = false;
                        self.show();
                    }
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        return Ok(());
                    }
                    KeyCode::Down | KeyCode::Char('j') => self.step(true),
                    KeyCode::Up | KeyCode::Char('k') => self.step(false),
                    KeyCode::Home | KeyCode::Char('g') => {
                        self.select(tree::step(&self.rows, None, true));
                    }
                    KeyCode::End | KeyCode::Char('G') => {
                        self.select(tree::step(&self.rows, None, false));
                    }
                    KeyCode::Enter => self.jump(&done),
                    KeyCode::Char('n') => self.new_conversation(&done),
                    KeyCode::Char('R') => self.list_past(&done),
                    KeyCode::Char('o') => self.open_pr(&done),
                    KeyCode::Char('m') if self.map.is_some() => self.open_map(&done),
                    KeyCode::Char('m') if self.map_error.is_some() => {
                        self.message = self.map_error.clone();
                    }
                    KeyCode::Char('b') if self.board_on() => self.open_board(&done),
                    KeyCode::Char('O') => self.open_next_ready(&done),
                    KeyCode::Char('y') => self.copy_link(),
                    KeyCode::Char('x') => self.ask_close(),
                    KeyCode::Char('p') => self.preview_on = !self.preview_on,
                    KeyCode::Char('z') => {
                        self.show_folded = !self.show_folded;
                        self.show();
                    }
                    KeyCode::Right | KeyCode::Char('l') => self.start_answer(),
                    KeyCode::Char('/') => {
                        // A `→` still waiting for its read would start an
                        // answer while you type, and a digit would answer.
                        self.answer_wanted = None;
                        self.typing = true;
                    }
                    KeyCode::Char('r') => {
                        let _ = wake.send(());
                    }
                    _ => {}
                }
                break;
            }
        }
    }

    /// Build the rows from the last read, and keep the selection on the same
    /// pane or PR.
    fn show(&mut self) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let rows = if self.ready_only {
            tree::rows_ready(
                &snapshot.tree,
                &self.filter,
                snapshot.many_sessions,
                snapshot.now,
            )
        } else {
            tree::rows_matching(
                &snapshot.tree,
                &self.filter,
                self.show_folded,
                snapshot.many_sessions,
                snapshot.now,
            )
        };
        // Panes, and open PRs without a pane.
        let items = |tree: &Tree| tree.panes().count() + tree.paneless.all().count();
        let count = |tree: &Tree| (items(&tree::filter(tree, &self.filter)), items(tree));
        self.matched = if self.ready_only {
            count(&tree::only_ready(&snapshot.tree))
        } else {
            count(&snapshot.tree)
        };
        let mut previous = self.target().cloned();
        // The pane being closed is gone: go on to the next pane, as when
        // the close reports back first.
        if let (Some(p), Some(at)) = (&previous, self.list.selected())
            && self.closing_now.is_some()
            && self.closing_now == p.pane
            && !rows.iter().any(|r| r.target.as_ref() == Some(p))
        {
            previous = close::neighbour(&self.rows, at)
                .and_then(|i| self.rows.get(i))
                .and_then(|r| r.target.clone());
        }
        let at = tree::reselect(&rows, previous.as_ref());
        self.rows = rows;
        self.loaded = true;
        self.list.select(at);
    }

    /// Keys while typing the filter. Every letter is text, never a command:
    /// `q` or `o` must not quit or open anything here.
    fn filter_key(&mut self, key: KeyEvent) {
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Enter => self.typing = false,
            KeyCode::Esc => {
                self.typing = false;
                self.filter.clear();
            }
            KeyCode::Backspace => {
                self.filter.pop();
            }
            KeyCode::Char(c) if plain => self.filter.push(c),
            _ => return,
        }
        self.show();
    }

    fn target(&self) -> Option<&Target> {
        self.list
            .selected()
            .and_then(|i| self.rows.get(i))
            .and_then(|r| r.target.as_ref())
    }

    /// The pane of the selected row. None on the row of an open PR without
    /// a pane.
    fn selected_pane(&self) -> Option<PaneKey> {
        self.target().and_then(|t| t.pane.clone())
    }

    /// The selected row is an open PR without a pane: a key that needs a
    /// pane says so.
    fn on_paneless_pr(&mut self) -> bool {
        let paneless = self.target().is_some_and(|t| t.pane.is_none());
        if paneless {
            self.message = Some(NO_PANE.to_owned());
        }
        paneless
    }

    fn step(&mut self, forward: bool) {
        self.select(tree::step(&self.rows, self.list.selected(), forward));
    }

    fn select(&mut self, at: Option<usize>) {
        if at.is_some() {
            self.list.select(at);
        }
    }

    fn jump(&mut self, done: &mpsc::Sender<Done>) {
        if self.jumping {
            self.message = Some("still jumping to the last pane".to_owned());
            return;
        }
        if self.on_paneless_pr() {
            return;
        }
        let Some(target) = self.selected_pane() else {
            return;
        };
        self.jumping = true;
        let done = done.clone();
        std::thread::spawn(move || {
            let _ = done.send(match jump(&target) {
                Ok(()) => Done::Jump {
                    worked: true,
                    message: format!("jumped to {} pane {}", target.0, target.1),
                },
                Err(e) => Done::Jump {
                    worked: false,
                    message: format!("cannot jump: {e}"),
                },
            });
        });
    }

    /// `→` on a pane that waits on a numbered choice: show its choices.
    fn start_answer(&mut self) {
        if self.on_paneless_pr() {
            return;
        }
        let read = match (&self.previewing, &self.preview) {
            (Some(want), Some((pane, read))) if pane == want => Some(read),
            _ => None,
        };
        if read.is_none() {
            // Still reading the pane, or the preview is hidden: show it, and
            // answer when the read arrives.
            if let Some(pane) = self.selected_pane() {
                self.answer_wanted = Some(pane);
                self.preview_on = true;
            }
            return;
        }
        let asked = match read {
            Some(Err(e)) => {
                self.message = Some(preview::printable(&format!("cannot read the pane: {e}")));
                return;
            }
            Some(Ok(r)) => r.asked.clone(),
            None => None,
        };
        let choice = match &asked {
            Some(Asked::Dialog(dialog)) if !dialog.choices.is_empty() => 0,
            Some(Asked::Form(form)) => form_row(form),
            Some(Asked::UnknownForm) => {
                self.message = Some("cockpit cannot read this form, open the pane".to_owned());
                return;
            }
            _ => {
                self.message = Some("this pane does not wait on a choice".to_owned());
                return;
            }
        };
        if let (Some(pane), Some(asked)) = (self.previewing.clone(), asked) {
            self.preview_on = true;
            self.answering = Some(Answer {
                pane,
                asked,
                choice,
                typing: None,
            });
        }
    }

    /// Keys while answering: move, press, type, or go back.
    fn answer_key(&mut self, key: KeyEvent, done: &mpsc::Sender<Done>) {
        let pressing = self.pressing;
        let Some(answer) = self.answering.as_mut() else {
            return;
        };
        // The text for "Type something else". Every key goes to it, and
        // nothing reaches the pane before Enter.
        if let Some(text) = answer.typing.as_mut() {
            match key.code {
                KeyCode::Enter if !text.trim().is_empty() => {
                    let step = Step::Text(text.clone());
                    self.press(step, done);
                }
                KeyCode::Esc => answer.typing = None,
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && text.chars().count() < answer::MAX_TEXT =>
                {
                    text.push(c)
                }
                _ => {}
            }
            return;
        }
        // A digit picks a choice, never the button after them.
        let choices = match &answer.asked {
            Asked::Form(form) => form.choices.len(),
            Asked::Dialog(dialog) => dialog.choices.len(),
            Asked::UnknownForm => 0,
        };
        let rows = match &answer.asked {
            Asked::Form(form) => form.choices.len() + usize::from(form.button.is_some()),
            Asked::Dialog(dialog) => dialog.choices.len(),
            Asked::UnknownForm => 0,
        };
        let digit = match key.code {
            KeyCode::Char(c) => c
                .to_digit(10)
                .map(|d| d as usize)
                .filter(|d| (1..=choices.min(9)).contains(d)),
            _ => None,
        };
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                answer.choice = (answer.choice + 1).min(rows.saturating_sub(1))
            }
            KeyCode::Up | KeyCode::Char('k') => answer.choice = answer.choice.saturating_sub(1),
            KeyCode::Char(_) if digit.is_some() => {
                answer.choice = digit.unwrap_or(1) - 1;
                self.act(done);
            }
            KeyCode::Enter => self.act(done),
            KeyCode::Right | KeyCode::Char('l') if matches!(&answer.asked, Asked::Form(f) if f.button.is_some()) => {
                self.press(Step::Next, done)
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Esc | KeyCode::Char('q') if !pressing => {
                self.answering = None;
            }
            _ => {}
        }
    }

    /// Do what the highlighted row says: press a choice, check a box, press
    /// the button, or start typing for "Type something else".
    fn act(&mut self, done: &mpsc::Sender<Done>) {
        let Some(answer) = self.answering.as_mut() else {
            return;
        };
        let step = match &answer.asked {
            Asked::Form(form) if answer.choice == form.choices.len() => Step::Next,
            Asked::Form(form) if form.other == Some(answer.choice) => {
                answer.typing = Some(String::new());
                return;
            }
            Asked::Form(form)
                if form.multi && form.choices[answer.choice].text == preview::OTHER =>
            {
                self.message = Some("open the pane to type an answer here".to_owned());
                return;
            }
            _ => Step::Choice(answer.choice + 1),
        };
        self.press(step, done);
    }

    /// A step of the answer is over. Answered or not, the question you saw
    /// is gone or out of date: read the pane again now, and show it. A form
    /// stays open, read again from the screen. On the same question, the
    /// highlight stays where it was: a box pressed does not move Claude's
    /// cursor. A new question starts at Claude's cursor.
    fn answered(&mut self, pane: PaneKey, outcome: Outcome) {
        self.pressing = false;
        let old = self.answering.take().filter(|a| a.pane == pane);
        self.answering = match (outcome.now, old) {
            (Some(Asked::Form(form)), Some(old)) => {
                let rows = form.choices.len() + usize::from(form.button.is_some());
                let choice = match &old.asked {
                    Asked::Form(seen) if seen.same_question(&form) => {
                        old.choice.min(rows.saturating_sub(1))
                    }
                    _ => form_row(&form),
                };
                Some(Answer {
                    pane,
                    choice,
                    asked: Asked::Form(form),
                    typing: None,
                })
            }
            _ => None,
        };
        self.previewing = None;
        self.message = Some(outcome.message);
    }

    /// Do one step of the answer in the pane, on a thread.
    fn press(&mut self, step: Step, done: &mpsc::Sender<Done>) {
        let Some(answer) = &self.answering else {
            return;
        };
        if self.pressing {
            self.message = Some("still answering".to_owned());
            return;
        }
        self.pressing = true;
        let (pane, asked) = (answer.pane.clone(), answer.asked.clone());
        let done = done.clone();
        std::thread::spawn(move || {
            let outcome = answer::answer(&mut zellij_pane(&pane), &asked, &step);
            let _ = done.send(Done::Answer(pane, Box::new(outcome)));
        });
    }

    /// The repo of the selected pane or PR row, or why there is none.
    fn selected_repo(&self) -> Result<RepoAt, String> {
        let target = self.target().ok_or("select a pane or PR row first")?;
        let (session, pane) = target.pane.clone().ok_or(NO_PANE)?;
        self.snapshot
            .as_ref()
            .and_then(|s| {
                s.tree
                    .panes()
                    .find(|(_, p)| p.session == session && p.id == pane)
            })
            .map(|(repo, _)| RepoAt {
                name: repo.name.clone(),
                path: repo.path.clone(),
            })
            .ok_or_else(|| "this pane is gone, select another one".to_owned())
    }

    /// `n`: a new tab with Claude Code in the selected row's repo.
    fn new_conversation(&mut self, done: &mpsc::Sender<Done>) {
        let repo = match self.selected_repo() {
            Ok(repo) => repo,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        let command = restart::start_command(restart::DEFAULT_PROGRAM);
        let message = format!("opened a new Claude Code in {}", repo.name);
        self.open_tab(repo, command, message, done);
    }

    /// `R`: list the past conversations of the selected row's repo.
    fn list_past(&mut self, done: &mpsc::Sender<Done>) {
        // Resuming one needs a tab in this session: say so now, not after
        // the list is read.
        if let Err(e) = here() {
            self.message = Some(e);
            return;
        }
        let repo = match self.selected_repo() {
            Ok(repo) => repo,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        // A `→` still waiting on its read must not open the answer view
        // behind the list: the list's keys would go to a pane you do not see.
        self.answer_wanted = None;
        let path = repo.path.clone();
        self.resume = Some(Resume {
            repo,
            list: None,
            chosen: ListState::default(),
        });
        let done = done.clone();
        std::thread::spawn(move || {
            let list = past(&path);
            let _ = done.send(Done::Past { path, list });
        });
    }

    /// Keys while the past conversations show: move, resume, or go back.
    fn resume_key(&mut self, code: KeyCode, done: &mpsc::Sender<Done>) {
        let Some(resume) = self.resume.as_mut() else {
            return;
        };
        let count = match &resume.list {
            Some(Ok(list)) => list.len(),
            _ => 0,
        };
        let at = resume.chosen.selected();
        match code {
            KeyCode::Down | KeyCode::Char('j') if count > 0 => {
                let next = at.map_or(0, |i| (i + 1).min(count - 1));
                resume.chosen.select(Some(next));
            }
            KeyCode::Up | KeyCode::Char('k') if count > 0 => {
                resume
                    .chosen
                    .select(Some(at.map_or(0, |i| i.saturating_sub(1))));
            }
            KeyCode::Home | KeyCode::Char('g') if count > 0 => resume.chosen.select(Some(0)),
            KeyCode::End | KeyCode::Char('G') if count > 0 => {
                resume.chosen.select(Some(count - 1));
            }
            KeyCode::Enter => {
                let chosen = match (&resume.list, at) {
                    (Some(Ok(list)), Some(i)) => list.get(i).cloned(),
                    _ => None,
                };
                if let Some(chosen) = chosen {
                    let command = restart::command(restart::DEFAULT_PROGRAM, &chosen.id);
                    let message = resumed_message(&chosen, &resume.repo.name);
                    // The tab keeps the repo's name. It runs in the folder
                    // the conversation started in, while that folder exists.
                    let path = conversations::resume_in(&chosen, &resume.repo.path);
                    let repo = RepoAt {
                        name: resume.repo.name.clone(),
                        path: path.to_owned(),
                    };
                    self.open_tab(repo, command, message, done);
                }
            }
            KeyCode::Esc | KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('q') => {
                self.resume = None;
            }
            _ => {}
        }
    }

    /// Open a tab named after `repo`, in its folder, that runs `command`,
    /// in the session the tree runs in. On a thread, like a jump.
    fn open_tab(
        &mut self,
        repo: RepoAt,
        command: Vec<String>,
        message: String,
        done: &mpsc::Sender<Done>,
    ) {
        let session = match here() {
            Ok(session) => session,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        if self.opening {
            self.message = Some("still opening the last tab".to_owned());
            return;
        }
        self.opening = true;
        let done = done.clone();
        std::thread::spawn(move || {
            let _ = done.send(match open_tab(&session, &repo, &command) {
                Ok(()) => Done::Tab {
                    worked: true,
                    message,
                },
                Err(e) => Done::Tab {
                    worked: false,
                    message: format!("cannot open a tab: {e}"),
                },
            });
        });
    }

    /// `x`: ask in the footer whether to close the selected pane. On a PR
    /// row, that is the pane the PR belongs to.
    fn ask_close(&mut self) {
        if self.closing_now.is_some() {
            self.message = Some("still closing the last pane".to_owned());
            return;
        }
        if self.on_paneless_pr() {
            return;
        }
        let Some((session, id)) = self.selected_pane() else {
            return;
        };
        if own_pane(&session, id) {
            self.message = Some("this is the pane the tree runs in, q quits the tree".to_owned());
            return;
        }
        let pane = self.snapshot.as_ref().and_then(|s| {
            s.tree
                .panes()
                .find(|(_, p)| p.session == session && p.id == id)
        });
        if let Some((_, pane)) = pane {
            self.closing = Some(Closing::of(pane));
        }
    }

    /// Close the pane you said yes to, on a thread.
    fn close(&mut self, closing: Closing, done: &mpsc::Sender<Done>) {
        self.closing_now = Some((closing.session.clone(), closing.pane));
        let done = done.clone();
        std::thread::spawn(move || {
            let _ = done.send(match close_pane(&closing) {
                Ok(message) => Done::Close(Some((closing.session.clone(), closing.pane)), message),
                Err(message) => Done::Close(None, message),
            });
        });
    }

    /// The selected PR's URL, or why there is none.
    fn pr_url(&self) -> Result<String, String> {
        let url = self
            .target()
            .and_then(|t| t.url.clone())
            .ok_or("select a PR row first")?;
        link::safe_url(&url)
            .map(str::to_owned)
            .ok_or_else(|| "this PR link is not a plain https link".to_owned())
    }

    /// Open the selected PR in a browser, and copy its link.
    ///
    /// The copy reaches the clipboard of the computer you type on, also over
    /// SSH. The browser opens on the computer you are attached from when
    /// every terminal attached to this session came over SSH from it, and on
    /// this computer otherwise. See `opener`.
    fn open_pr(&mut self, done: &mpsc::Sender<Done>) {
        let url = match self.pr_url() {
            Ok(url) => url,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        let copied = match copy(&url) {
            Ok(()) => "copied the link",
            Err(_) => "cannot copy the link",
        };
        let done = done.clone();
        std::thread::spawn(move || {
            let (worked, message) = match open_here_or_there(&url) {
                Ok(None) => (true, format!("opened {url} and {copied}")),
                Ok(Some(ip)) => (true, format!("opened {url} on {ip} and {copied}")),
                Err(e) => (false, format!("{copied}, {e}")),
            };
            let _ = done.send(Done::Open { worked, message });
        });
    }

    /// `m`: open the selected PR's map page, where `o` opens the PR. The
    /// link comes from `map_url`, see `map`. Only the browser gets it:
    /// cockpit never fetches it.
    fn open_map(&mut self, done: &mpsc::Sender<Done>) {
        let Some(map) = &self.map else {
            return;
        };
        let url = match self.pr_url().and_then(|pr| map.url(&pr)) {
            Ok(url) => url,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        let done = done.clone();
        let asked = self.keys;
        std::thread::spawn(move || {
            let message = match open_here_or_there(&url) {
                Ok(None) => format!("opened {url}"),
                Ok(Some(ip)) => format!("opened {url} on {ip}"),
                Err(e) => format!("map: {e}"),
            };
            let _ = done.send(Done::Link { asked, message });
        });
    }

    /// What `m` or `b` asked for is done. `asked`: `keys` when it asked. A key
    /// pressed since then may have put its own message in the footer: that
    /// newer one stays.
    fn link_done(&mut self, asked: u64, message: String) {
        if asked == self.keys || self.message.is_none() {
            self.message = Some(message);
        }
    }

    /// The status file shows, so `b` does something.
    fn board_on(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| s.board)
    }

    /// `b`: open the board page of the selected row's repo, from the status
    /// file. Like `o`, it opens here or on the computer you are attached
    /// from. See `status`.
    fn open_board(&mut self, done: &mpsc::Sender<Done>) {
        let repo = match self.selected_repo() {
            Ok(repo) => repo,
            Err(e) => {
                self.message = Some(e);
                return;
            }
        };
        let url = self.snapshot.as_ref().and_then(|s| {
            s.tree
                .repos
                .iter()
                .chain(&s.tree.folded)
                .find(|r| r.path == repo.path)
                .and_then(|r| r.board.as_ref())
                .and_then(|note| note.url.clone())
        });
        let Some(url) = url else {
            self.message = Some(preview::printable(&format!(
                "no board link for {}",
                repo.name
            )));
            return;
        };
        let done = done.clone();
        let asked = self.keys;
        std::thread::spawn(move || {
            let message = match open_here_or_there(&url) {
                Ok(None) => format!("opened {url}"),
                Ok(Some(ip)) => format!("opened {url} on {ip}"),
                Err(e) => format!("board: {e}"),
            };
            let _ = done.send(Done::Link { asked, message });
        });
    }

    /// `O`: open the next PR that is ready to merge, without moving to it.
    /// Each press opens the next one in tree order, and the first again
    /// after the last. It looks at the whole tree: folded panes, and panes
    /// the filter hides, count too. Like `o`, it also copies the link.
    fn open_next_ready(&mut self, done: &mpsc::Sender<Done>) {
        let Some(snapshot) = self.snapshot.as_ref().filter(|_| self.loaded) else {
            self.message = Some("still reading the zellij sessions".to_owned());
            return;
        };
        let ready = tree::ready_prs(&snapshot.tree);
        let Some(at) = tree::next_ready(&ready, self.last_ready.as_deref()) else {
            self.message = Some("no PR is ready to merge".to_owned());
            return;
        };
        let pr = &ready[at];
        self.last_ready = Some(pr.url.clone());
        let what = preview::printable(&format!("#{} {}", pr.number, pr.repo));
        let Some(url) = link::safe_url(&pr.url).map(str::to_owned) else {
            self.message = Some(format!("{what}: its link is not a plain https link"));
            return;
        };
        let count = format!("{} of {} ready", at + 1, ready.len());
        let copied = copy(&url).is_ok();
        self.message = Some(format!("opening {what}…"));
        let done = done.clone();
        std::thread::spawn(move || {
            let (worked, message) = match open_here_or_there(&url) {
                Ok(None) => (true, format!("opened {what}, {count}")),
                Ok(Some(ip)) => (true, format!("opened {what} on {ip}, {count}")),
                Err(e) if copied => (false, format!("{what}: {e}, copied its link")),
                Err(e) => (false, format!("{what}: {e}")),
            };
            let _ = done.send(Done::Open { worked, message });
        });
    }

    /// `--open-ready`, once the first read is in. One ready PR opens at
    /// once, and the popup closes once it did. Several show alone, to pick
    /// one with `o`. With none, the whole tree shows, and the footer says so.
    fn start_ready(&mut self, done: &mpsc::Sender<Done>) {
        let count = self
            .snapshot
            .as_ref()
            .map_or(0, |s| tree::ready_prs(&s.tree).len());
        match count {
            0 => self.message = Some("no PR is ready to merge".to_owned()),
            1 => self.open_next_ready(done),
            _ => {
                self.ready_only = true;
                self.show();
                let first = self
                    .rows
                    .iter()
                    .position(|r| r.target.as_ref().is_some_and(|t| t.url.is_some()));
                self.select(first);
            }
        }
    }

    /// Copy the selected PR's link to the clipboard of the terminal.
    fn copy_link(&mut self) {
        let message = match self.pr_url() {
            Ok(url) => match copy(&url) {
                Ok(()) => format!("copied {url}"),
                Err(e) => format!("cannot copy the link: {e}"),
            },
            Err(e) => e,
        };
        self.message = Some(message);
    }

    fn draw(&mut self, frame: &mut Frame) {
        // The close question takes as many rows as it needs, so its warning
        // and its y/n are never cut, even in a narrow popup.
        let many = self.snapshot.as_ref().is_some_and(|s| s.many_sessions);
        let question = self.closing.as_ref().map(|c| {
            preview::wrap(&[c.question(many)], frame.area().width as usize)
                .into_iter()
                .map(|row| row.text)
                .collect::<Vec<_>>()
        });
        let footer_rows = question.as_ref().map_or(1, |q| q.len().clamp(1, 4) as u16);
        let [body, footer] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(footer_rows)])
                .areas(frame.area());
        let failing = self.failing();
        if let Some(resume) = self.resume.as_mut() {
            draw_past(frame, body, resume, now_ms());
        } else if let Some(trouble) = &failing {
            draw_trouble(frame, body, trouble);
        } else if !self.loaded {
            frame.render_widget(Paragraph::new("reading the zellij sessions…"), body);
        } else {
            let body = if self.preview_on {
                // Beside the tree when there is room, under it otherwise.
                let (tree, side, borders) = if body.width >= 110 {
                    let [tree, side] = Layout::horizontal([
                        Constraint::Percentage(55),
                        Constraint::Percentage(45),
                    ])
                    .areas(body);
                    // Leave a blank column before the border. Text that runs
                    // into the border looks cramped, and zellij would take
                    // the `│` for the end of a cut URL and link it wrongly.
                    let tree = Rect {
                        width: tree.width.saturating_sub(1),
                        ..tree
                    };
                    (tree, side, Borders::LEFT)
                } else {
                    let [tree, side] =
                        Layout::vertical([Constraint::Percentage(55), Constraint::Percentage(45)])
                            .areas(body);
                    (tree, side, Borders::TOP)
                };
                self.draw_preview(frame, side, borders);
                tree
            } else {
                body
            };
            let items: Vec<ListItem> = self
                .rows
                .iter()
                .map(|row| {
                    ListItem::new(Line::from(
                        row.spans
                            .iter()
                            .map(|s| Span::styled(s.text.clone(), style(s.tone)))
                            .collect::<Vec<_>>(),
                    ))
                })
                .collect();
            let list = List::new(items).highlight_style(Style::new().bg(Color::DarkGray));
            *self.list.offset_mut() = tree::offset(
                &self.rows,
                self.list.selected(),
                self.list.offset(),
                body.height as usize,
            );
            frame.render_stateful_widget(list, body, &mut self.list);
            self.link_rows(frame.buffer_mut(), body);
        }
        if let Some(question) = question {
            let red = Style::new().fg(Color::Red).add_modifier(Modifier::BOLD);
            let lines: Vec<Line> = question
                .into_iter()
                .map(|row| Line::from(Span::styled(row, red)))
                .collect();
            frame.render_widget(Paragraph::new(lines), footer);
            return;
        }
        let mut spans = Vec::new();
        if let Some(m) = &self.message {
            spans.push(Span::styled(
                format!("{m}   "),
                Style::new().fg(Color::Yellow),
            ));
        }
        // The body shows it already, in full.
        if let Some(t) = self.trouble.as_ref().filter(|_| failing.is_none()) {
            spans.push(Span::styled(
                format!("{}   ", one_line(t)),
                Style::new().fg(Color::Red),
            ));
        }
        if let Some(e) = self.snapshot.as_ref().and_then(|s| s.status_error.as_ref()) {
            spans.push(Span::styled(
                format!("{}   ", one_line(e)),
                Style::new().fg(Color::Red),
            ));
        }
        if self.ready_only {
            let count = self
                .snapshot
                .as_ref()
                .map_or(0, |s| tree::ready_prs(&s.tree).len());
            spans.extend(ready_spans(count));
        }
        if self.typing || !self.filter.is_empty() {
            spans.extend(self.filter_spans(footer.width as usize / 2));
        }
        // The short help still fits a floating pane in an 80-column terminal.
        // The shortest one leaves room for a filter.
        let room = (footer.width as usize).saturating_sub(Line::from(spans.clone()).width());
        let board = self.snapshot.as_ref().is_some_and(|s| s.board_links);
        let keys = key_helps(self.ready_only, self.map.is_some(), board);
        let helps: &[&str] = if self.resume.is_some() {
            &["↑↓ choose · enter resume in a new tab · esc back"]
        } else if self.typing {
            &["enter keep · esc clear"]
        } else if failing.is_some() {
            // No pane to act on: only these keys do something.
            &["r try now · q quit"]
        } else {
            &keys
        };
        spans.push(Span::styled(fit_help(helps, room), muted()));
        let text = Line::from(spans);
        frame.render_widget(Paragraph::new(text), footer);
    }
}

impl App {
    /// Why the tree has nothing to show: a read failed, and there is no
    /// pane to show. The body then says why, not "reading" or "no agent".
    fn failing(&self) -> Option<String> {
        let nothing = self
            .snapshot
            .as_ref()
            .is_none_or(|s| s.tree.panes().next().is_none());
        self.trouble.clone().filter(|_| nothing)
    }

    /// "/zen  3 of 9", with a cursor while you type it. A filter wider than
    /// `max` columns shows only its end, which is what you type.
    fn filter_spans(&self, max: usize) -> Vec<Span<'static>> {
        let text = preview::printable(&self.filter);
        let mut shown: String = text.chars().rev().take(max.max(2) - 1).collect();
        shown = shown.chars().rev().collect();
        if shown.len() < text.len() {
            shown.replace_range(..shown.chars().next().map_or(0, char::len_utf8), "…");
        }
        let (count, all) = self.matched;
        let mut spans = vec![Span::styled(
            format!("/{shown}"),
            Style::new().add_modifier(Modifier::BOLD),
        )];
        if self.typing {
            spans.push(Span::styled(
                " ",
                Style::new().add_modifier(Modifier::REVERSED),
            ));
        }
        let count_style = if count == 0 {
            Style::new().fg(Color::Red)
        } else {
            Style::new()
        };
        // Before the first read, there is nothing to count yet.
        if self.loaded {
            spans.push(Span::styled(format!("  {count} of {all}"), count_style));
        }
        if !self.typing {
            spans.push(Span::styled(" · esc clear", muted()));
        }
        spans.push(Span::raw("   "));
        spans
    }

    /// The open PR without a pane on the selected row, if it is one.
    fn paneless_pr(&self) -> Option<&pr::OpenPr> {
        let url = self.target().filter(|t| t.pane.is_none())?.url.as_ref()?;
        self.snapshot
            .as_ref()?
            .tree
            .paneless
            .all()
            .find(|p| &p.pr.url == url)
    }

    /// The last lines of the selected pane, with "tab · repo" on top. On an
    /// open PR without a pane, its title and its URL.
    fn draw_preview(&self, frame: &mut Frame, area: ratatui::layout::Rect, borders: Borders) {
        let dim = muted();
        if self.answering.is_none()
            && let Some(open) = self.paneless_pr()
        {
            let block = Block::new()
                .borders(borders)
                .border_style(dim)
                .title(Span::styled(
                    preview::printable(&format!(" {} ", open.repo)),
                    Style::new().add_modifier(Modifier::BOLD),
                ));
            let inner = block.inner(area);
            frame.render_widget(block, area);
            let inner = ratatui::layout::Rect {
                x: inner.x + 1,
                width: inner.width.saturating_sub(1),
                ..inner
            };
            let lines = [
                preview::printable(&open.title),
                String::new(),
                open.pr.url.clone(),
            ];
            // At the top: `draw_lines` puts the lines at the bottom.
            let rows = preview::wrap(&lines, inner.width as usize).len();
            let top = ratatui::layout::Rect {
                height: inner.height.min(u16::try_from(rows).unwrap_or(u16::MAX)),
                ..inner
            };
            return draw_lines(frame.buffer_mut(), top, &lines);
        }
        let asks = matches!(
            (&self.previewing, &self.preview),
            (Some(want), Some((pane, Ok(read))))
                if pane == want && matches!(read.asked, Some(Asked::Dialog(_) | Asked::Form(_)))
        );
        // The answer view is about its own pane, whatever is selected.
        let shown = self
            .answering
            .as_ref()
            .map(|a| &a.pane)
            .or(self.previewing.as_ref());
        let title = shown
            .and_then(|pane| self.about.get(pane))
            .map(|about| match (&self.answering, asks) {
                (Some(_), _) => format!(" answer · {about} "),
                (None, true) => format!(" {about} · → answer "),
                (None, false) => format!(" {about} "),
            })
            .unwrap_or_default();
        let block = Block::new()
            .borders(borders)
            .border_style(dim)
            .title(Span::styled(
                title,
                Style::new().add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        // Leave a column between the border and the text.
        let inner = ratatui::layout::Rect {
            x: inner.x + 1,
            width: inner.width.saturating_sub(1),
            ..inner
        };
        if let Some(answer) = &self.answering {
            self.draw_answer(frame, inner, answer);
            return;
        }
        let text = match (&self.previewing, &self.preview) {
            (None, _) => Paragraph::new("select a pane to see its last lines").style(dim),
            (Some(want), Some((pane, read))) if pane == want => match read {
                Ok(read) => return draw_lines(frame.buffer_mut(), inner, &read.lines),
                Err(e) => Paragraph::new(preview::printable(&format!("cannot read the pane: {e}")))
                    .style(Style::new().fg(Color::Red)),
            },
            _ => Paragraph::new("reading the pane…").style(dim),
        };
        frame.render_widget(text, inner);
    }

    /// Make the PR URLs of the tree's visible rows clickable. `area` is where
    /// the list was just drawn.
    fn link_rows(&self, buf: &mut Buffer, area: Rect) {
        let offset = self.list.offset();
        let visible = self.rows.iter().skip(offset).zip(area.y..area.bottom());
        for (row, y) in visible {
            if row.spans.iter().all(|s| s.link.is_none()) {
                continue;
            }
            // The list moves on to each span by the span's width.
            let mut x = area.x;
            for span in &row.spans {
                let width = Span::raw(span.text.as_str()).width();
                let end = x.saturating_add(u16::try_from(width).unwrap_or(u16::MAX));
                if let Some(url) = &span.link {
                    link::link_cells(buf, area, y, x, end, url);
                }
                x = end;
            }
        }
    }
}

/// The keys of the tree, longest first. `fit_help` shows the first one that
/// fits.
const TREE_HELPS: &[&str] = &[
    "↑↓ move · enter jump · → answer · n new Claude · R resume · o open PR · O next ready · y copy link · x close · p preview · z folded · / filter · r refresh · q quit",
    "↑↓ move · enter jump · → answer · n new · R resume · o open · O ready · y copy · x close · / filter · q quit",
    "↑↓ move · enter · → answer · n new · R resume · x close · / filter · q quit",
    "↑↓ move · enter jump · / filter · q quit",
];

/// `TREE_HELPS` with `m`, when `map_url` is set.
const TREE_HELPS_MAP: &[&str] = &[
    "↑↓ move · enter jump · → answer · n new Claude · R resume · o open PR · m map · O next ready · y copy link · x close · p preview · z folded · / filter · r refresh · q quit",
    "↑↓ move · enter jump · → answer · n new · R resume · o open · m map · O ready · y copy · x close · / filter · q quit",
    // As long as the second of `TREE_HELPS`, so `m` never costs o, O or y.
    "↑↓ move · enter · → answer · n new · o open · m map · O ready · y copy · x close · / filter · q quit",
    "↑↓ move · enter · → answer · n new · R resume · x close · / filter · q quit",
    "↑↓ move · enter jump · / filter · q quit",
];

/// The longest of `TREE_HELPS` with `b`, when the status file has a board
/// link. It comes on top of the others, so `b` never costs a help a key.
const TREE_HELP_BOARD: &str = "↑↓ move · enter jump · → answer · n new Claude · R resume · o open PR · b board · O next ready · y copy link · x close · p preview · z folded · / filter · r refresh · q quit";

/// The longest of `TREE_HELPS_MAP` with `b`.
const TREE_HELP_MAP_BOARD: &str = "↑↓ move · enter jump · → answer · n new Claude · R resume · o open PR · m map · b board · O next ready · y copy link · x close · p preview · z folded · / filter · r refresh · q quit";

/// The keys of the tree, or of the view with only the ready PRs, longest
/// first: with `m` when `map_url` is set, and with `b` on top when the
/// status file has a board link.
fn key_helps(ready: bool, map: bool, board: bool) -> Vec<&'static str> {
    let (helps, with_b) = match (ready, map) {
        (false, false) => (TREE_HELPS, TREE_HELP_BOARD),
        (false, true) => (TREE_HELPS_MAP, TREE_HELP_MAP_BOARD),
        (true, false) => (READY_HELPS, READY_HELP_BOARD),
        (true, true) => (READY_HELPS_MAP, READY_HELP_MAP_BOARD),
    };
    let mut helps = helps.to_vec();
    if board {
        helps.insert(0, with_b);
    }
    helps
}

/// The keys of the view with only the ready PRs. `esc` goes back to the
/// whole tree.
const READY_HELPS: &[&str] = &[
    "↑↓ move · o open PR · O next ready · y copy · enter jump · / filter · q quit",
    "↑↓ move · o open · O next · enter jump · q quit",
];

/// `READY_HELPS` with `m`, when `map_url` is set.
const READY_HELPS_MAP: &[&str] = &[
    "↑↓ move · o open PR · m map · O next ready · y copy · enter jump · / filter · q quit",
    "↑↓ move · o open · m map · O next · enter jump · q quit",
];

/// The longest of `READY_HELPS` with `b`, on top of the others.
const READY_HELP_BOARD: &str =
    "↑↓ move · o open PR · b board · O next ready · y copy · enter jump · / filter · q quit";

/// The longest of `READY_HELPS_MAP` with `b`.
const READY_HELP_MAP_BOARD: &str = "↑↓ move · o open PR · m map · b board · O next ready · y copy · enter jump · / filter · q quit";

/// "2 ready PRs · esc all", in the footer of the view with only the ready
/// PRs.
fn ready_spans(count: usize) -> Vec<Span<'static>> {
    let prs = if count == 1 { "PR" } else { "PRs" };
    vec![
        Span::styled(
            format!("{count} ready {prs}"),
            Style::new().add_modifier(Modifier::BOLD),
        ),
        Span::styled(" · esc all", Style::new().add_modifier(Modifier::DIM)),
        Span::raw("   "),
    ]
}

/// The first help that fits in `room` columns. When none does, the first
/// keys of the last one that fit: a key is never cut in half.
fn fit_help(helps: &[&str], room: usize) -> String {
    if let Some(help) = helps.iter().find(|h| Line::from(**h).width() <= room) {
        return (*help).to_owned();
    }
    let mut help = String::new();
    for key in helps.last().into_iter().flat_map(|h| h.split(" · ")) {
        let longer = if help.is_empty() {
            key.to_owned()
        } else {
            format!("{help} · {key}")
        };
        if Line::from(longer.as_str()).width() > room {
            break;
        }
        help = longer;
    }
    help
}

/// The pane's lines at the bottom of `area`, wrapped to its width, with
/// their URLs clickable.
fn draw_lines(buf: &mut Buffer, area: Rect, lines: &[String]) {
    let rows = preview::bottom(
        preview::wrap(lines, area.width as usize),
        area.height as usize,
    );
    for (row, y) in rows.iter().zip(area.y..area.bottom()) {
        buf.set_line(area.x, y, &Line::from(row.text.as_str()), area.width);
        for (range, url) in &row.links {
            let x = area.x.saturating_add(drawn_width(&row.text[..range.start]));
            let end = x.saturating_add(drawn_width(&row.text[range.clone()]));
            link::link_cells(buf, area, y, x, end, url);
        }
    }
}

/// How many columns `set_line` takes to draw `text`, counted by drawing it,
/// so wide characters count the same as in the preview.
fn drawn_width(text: &str) -> u16 {
    let width = u16::try_from(text.len()).unwrap_or(u16::MAX).max(1);
    let mut scratch = Buffer::empty(Rect::new(0, 0, width, 1));
    scratch
        .set_stringn(0, 0, text, width as usize, Style::new())
        .0
}

impl App {
    /// The question, its numbered choices with the highlighted one, and the keys.
    fn draw_answer(&self, frame: &mut Frame, area: ratatui::layout::Rect, answer: &Answer) {
        let dialog = match &answer.asked {
            Asked::Dialog(dialog) => dialog,
            Asked::Form(form) => return self.draw_form(frame, area, answer, form),
            Asked::UnknownForm => return,
        };
        let width = area.width as usize;
        let mut lines: Vec<Line> = preview::wrap(&dialog.lines, width)
            .into_iter()
            .map(|row| Line::from(row.text))
            .collect();
        lines.push(Line::from(""));
        let mut selected = 0..0;
        for (i, choice) in dialog.choices.iter().enumerate() {
            if i == answer.choice {
                selected.start = lines.len();
            }
            let text = format!(
                "{} {}. {choice}",
                if i == answer.choice { "❯" } else { " " },
                i + 1
            );
            let style = if i == answer.choice {
                Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::new()
            };
            for row in preview::wrap(&[text], width) {
                lines.push(Line::from(Span::styled(row.text, style)));
            }
            if i == answer.choice {
                selected.end = lines.len();
            }
        }
        lines.push(Line::from(""));
        let keys = if self.pressing {
            "answering…"
        } else {
            "↑↓ choose · enter or 1-9 answer · ← back"
        };
        lines.push(Line::from(Span::styled(keys, muted())));
        // When it is too long, drop lines from the top, but always keep the
        // highlighted choice in view: Enter sends that one.
        let height = area.height as usize;
        let mut skip = lines.len().saturating_sub(height);
        if selected.start < skip {
            skip = selected.start;
        }
        if selected.end > skip + height {
            skip = selected.end.saturating_sub(height);
        }
        let mut lines = lines.split_off(skip.min(lines.len()));
        lines.truncate(height);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

impl App {
    /// A question of a form: where it is in the form, the question, the
    /// choices with their boxes and descriptions, the button, and the keys.
    fn draw_form(&self, frame: &mut Frame, area: Rect, answer: &Answer, form: &preview::Form) {
        let width = area.width as usize;
        let head = match (form.review, form.number(), form.tab_name()) {
            (true, _, _) => "Your answers".to_owned(),
            (_, Some((n, of)), Some(name)) => format!("Question {n} of {of} · {name}"),
            _ => "Question".to_owned(),
        };
        let mut lines: Vec<Line> = preview::wrap(&[head], width)
            .into_iter()
            .map(|row| Line::from(Span::styled(row.text, muted())))
            .collect();
        lines.extend(
            preview::wrap(&form.question, width)
                .into_iter()
                .map(|row| Line::from(row.text)),
        );
        lines.push(Line::from(""));
        let mut selected = 0..0;
        let rows = form.choices.len() + usize::from(form.button.is_some());
        for i in 0..rows {
            let on = i == answer.choice;
            if on {
                selected.start = lines.len();
            }
            let mark = if on { "❯" } else { " " };
            let (text, detail) = match form.choices.get(i) {
                Some(choice) => {
                    let label = match (&answer.typing, form.other == Some(i)) {
                        (Some(typed), true) => format!("{typed}▏"),
                        _ => choice.text.clone(),
                    };
                    let boxed = match choice.checked {
                        Some(true) => format!("[✔] {label}"),
                        Some(false) => format!("[ ] {label}"),
                        None => label,
                    };
                    (format!("{mark} {}. {boxed}", i + 1), choice.detail.clone())
                }
                None => (
                    format!("{mark} → {}", form.button.clone().unwrap_or_default()),
                    Vec::new(),
                ),
            };
            let style = if on {
                Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::new()
            };
            for row in preview::wrap(&[text], width) {
                lines.push(Line::from(Span::styled(row.text, style)));
            }
            let detail: Vec<String> = detail.iter().map(|d| format!("     {d}")).collect();
            for row in preview::wrap(&detail, width) {
                lines.push(Line::from(Span::styled(row.text, muted())));
            }
            if on {
                selected.end = lines.len();
            }
        }
        lines.push(Line::from(""));
        let keys = if self.pressing {
            "answering…"
        } else if answer.typing.is_some() {
            "type your answer · enter send · esc stop typing"
        } else if let Some(button) = form.button.as_deref().filter(|_| form.multi) {
            // "Submit" on a form with one question sends the answers at once.
            &format!(
                "↑↓ choose · enter or 1-9 check · → {} · ← back",
                button.to_lowercase()
            )
        } else {
            "↑↓ choose · enter or 1-9 answer · ← back"
        };
        lines.push(Line::from(Span::styled(keys, muted())));
        let height = area.height as usize;
        let mut skip = lines.len().saturating_sub(height);
        if selected.start < skip {
            skip = selected.start;
        }
        if selected.end > skip + height {
            skip = selected.end.saturating_sub(height);
        }
        let mut lines = lines.split_off(skip.min(lines.len()));
        lines.truncate(height);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

/// The row the tree highlights first on a form: where its cursor is.
fn form_row(form: &preview::Form) -> usize {
    match form.cursor {
        preview::FormCursor::Choice(i) => i,
        preview::FormCursor::Button => form.choices.len(),
        preview::FormCursor::None => 0,
    }
}

/// The real pane of `key`.
fn zellij_pane((session, pane): &PaneKey) -> ZellijPane {
    ZellijPane {
        session: session.clone(),
        pane: *pane,
    }
}

/// `cockpit-tree question <session> <pane>`: the question of one pane as
/// JSON, or null. Exit code 1 when the pane cannot be read, 2 on wrong
/// arguments.
fn question_command(args: &[String]) -> i32 {
    let [session, pane] = args else {
        eprintln!("usage: cockpit-tree question <session> <pane>");
        return 2;
    };
    let Some(key) = pane_key(session, pane) else {
        return 2;
    };
    match answer::read(&mut zellij_pane(&key)) {
        Ok(asked) => {
            if asked == Some(Asked::UnknownForm) {
                eprintln!("cockpit-tree: cockpit cannot read this form, open the pane");
            }
            print_json(&asked.as_ref().and_then(zellij_cockpit::export::question));
            0
        }
        Err(e) => {
            eprintln!("cockpit-tree: cannot read pane {pane}: {e}");
            1
        }
    }
}

/// `cockpit-tree answer <session> <pane> --seen <id> <number>`, or with
/// `--next` or `--text <text>` in place of the number: one step of the
/// answer, only while the pane shows question `id`. Prints what happened
/// and the next question as JSON. Exit code 0: done. 1: not pressed. 2:
/// wrong arguments. 3: a key was sent, but the result is not clear.
fn answer_command(args: &[String]) -> i32 {
    const USAGE: &str = "usage: cockpit-tree answer <session> <pane> --seen <id> \
                         (<number> | --next | --text <text>)";
    let (session, pane, seen, step) = match args {
        [session, pane, flag, seen, rest @ ..] if flag == "--seen" => {
            let step = match rest {
                [next] if next == "--next" => Some(Step::Next),
                [flag, text] if flag == "--text" => Some(Step::Text(text.clone())),
                [n] => n.parse().ok().map(Step::Choice),
                _ => None,
            };
            match step {
                Some(step) => (session, pane, seen, step),
                None => {
                    eprintln!("{USAGE}");
                    return 2;
                }
            }
        }
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    let Some(key) = pane_key(session, pane) else {
        return 2;
    };
    let mut zellij = zellij_pane(&key);
    let outcome = match answer::read(&mut zellij) {
        Err(e) => Outcome {
            pressed: false,
            clear: true,
            message: format!("not answered: cannot read the pane: {e}"),
            now: None,
        },
        Ok(now) if now.as_ref().and_then(Asked::id).as_deref() != Some(seen.as_str()) => Outcome {
            pressed: false,
            clear: true,
            message: "not answered: the question on screen changed, look again".to_owned(),
            now,
        },
        Ok(Some(now)) => answer::answer(&mut zellij, &now, &step),
        Ok(None) => unreachable!("an id was seen"),
    };
    print_json(&serde_json::json!({
        "pressed": outcome.pressed,
        "clear": outcome.clear,
        "message": outcome.message,
        "question": outcome.now.as_ref().and_then(zellij_cockpit::export::question),
    }));
    outcome.code()
}

/// The pane `pane` ("3" or "terminal_3") of `session`.
fn pane_key(session: &str, pane: &str) -> Option<PaneKey> {
    match pane.trim_start_matches("terminal_").parse() {
        Ok(id) => Some((session.to_owned(), id)),
        Err(_) => {
            eprintln!("cockpit-tree: {pane:?} is no terminal pane id");
            None
        }
    }
}

fn print_json(value: &impl serde::Serialize) {
    let mut out = serde_json::to_string_pretty(value).unwrap_or_default();
    out.push('\n');
    let _ = std::io::stdout().write_all(out.as_bytes());
}

/// "tab · repo" for each pane. Tab names can come from the programs in the
/// panes, so only printable text is kept.
fn about(tree: &Tree) -> HashMap<PaneKey, String> {
    tree.panes()
        .map(|(repo, pane)| {
            (
                (pane.session.clone(), pane.id),
                preview::printable(&format!("{} · {}", pane.tab, repo.name)),
            )
        })
        .collect()
}

/// The screen of a pane, cut to what is worth showing.
fn read_pane(pane: &PaneKey) -> Result<PaneRead, String> {
    let mut zellij = zellij_pane(pane);
    let screen = zellij.dump(false, false)?;
    Ok(PaneRead {
        lines: preview::screen_lines(&screen),
        asked: answer::read_from(&mut zellij, &screen)?,
    })
}

/// How long to wait for a closed pane to go.
const SETTLE: Duration = Duration::from_secs(5);

/// Whether `pane` of `session` is the pane the tree runs in.
fn own_pane(session: &str, pane: u32) -> bool {
    let here = std::env::var("ZELLIJ_SESSION_NAME").ok();
    let pane_id = std::env::var("ZELLIJ_PANE_ID").ok();
    close::own_pane(session, pane, here.as_deref(), pane_id.as_deref())
}

/// Close the pane, only if it is still the one you said yes to: read the
/// session again right before, since zellij cannot check and close in one
/// step. Then wait for the pane to go. Returns what happened, as a message.
fn close_pane(closing: &Closing) -> Result<String, String> {
    let session = closing.session.as_str();
    if own_pane(session, closing.pane) {
        return Err("this is the pane the tree runs in, q quits the tree".to_owned());
    }
    let list = list_panes(session).map_err(|e| format!("not closed: {e}"))?;
    closing.check(&tree::panes(session, &list, &tags(), now_ms()))?;
    let id = format!("terminal_{}", closing.pane);
    // Always name the session: the tree may run in another one.
    let args = [
        "--session",
        session,
        "action",
        "close-pane",
        "--pane-id",
        &id,
    ];
    process::run("zellij", &args, ZELLIJ_TIMEOUT)
        .map_err(|e| format!("cannot close {}: {e}", closing.name()))?;
    // zellij says nothing when it does not find the pane: look for it.
    let deadline = Instant::now() + SETTLE;
    loop {
        let read = list_panes(session);
        match &read {
            Ok(list) if !close::has_pane(list, closing.pane) => return Ok(closing.closed()),
            // The session ended with its last pane.
            Err(_) if closing.closes == Closes::Session => return Ok(closing.closed()),
            _ => {}
        }
        if Instant::now() >= deadline {
            return Err(match read {
                Ok(_) => format!(
                    "asked zellij to close {}, but it is still there",
                    closing.name()
                ),
                Err(e) => format!(
                    "asked zellij to close {}, but cannot read the session to check: {e}",
                    closing.name()
                ),
            });
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Secondary text: ages, paths, the help line. The light grey the bar uses.
const MUTED_COLOR: Color = Color::Rgb(MUTED.0, MUTED.1, MUTED.2);

fn muted() -> Style {
    Style::new().fg(MUTED_COLOR)
}

fn style(tone: Tone) -> Style {
    let s = Style::new();
    match tone {
        Tone::Plain => s,
        Tone::Bold => s.add_modifier(Modifier::BOLD),
        Tone::Dim => s.fg(MUTED_COLOR),
        Tone::Red => s.fg(Color::Red),
        Tone::RedBold => s.fg(Color::Red).add_modifier(Modifier::BOLD),
        Tone::Green => s.fg(Color::Green),
        Tone::Yellow => s.fg(Color::Yellow),
        Tone::Cyan => s.fg(Color::Cyan),
        Tone::Magenta => s.fg(Color::Magenta),
        Tone::MagentaBold => s.fg(Color::Magenta).add_modifier(Modifier::BOLD),
    }
}

/// Focus the target's pane. zellij switches to its tab, and to its session
/// when the tree runs in another one.
fn jump((session, id): &PaneKey) -> Result<(), String> {
    let pane = format!("terminal_{id}");
    let here = std::env::var("ZELLIJ_SESSION_NAME").ok();
    let args: Vec<&str> = match here.as_deref() {
        Some(here) if here == session => vec!["action", "focus-pane-id", &pane],
        Some(_) => vec!["action", "switch-session", session, "--pane-id", &pane],
        // Outside zellij: focus it for whoever is attached to that session.
        None => vec!["--session", session, "action", "focus-pane-id", &pane],
    };
    process::run("zellij", &args, ZELLIJ_TIMEOUT).map(|_| ())
}

/// The zellij session the tree runs in. New tabs open there.
fn here() -> Result<String, String> {
    std::env::var("ZELLIJ_SESSION_NAME")
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "n and R need zellij: run the tree inside a zellij session".to_owned())
}

/// Open a tab in `session`, named after the repo, in its folder, that runs
/// `command`. zellij gives the new tab the focus.
fn open_tab(session: &str, repo: &RepoAt, command: &[String]) -> Result<(), String> {
    if !std::path::Path::new(&repo.path).is_dir() {
        return Err(format!("{} is not a folder", repo.path));
    }
    let action = restart::new_tab_args(&repo.name, &repo.path, command);
    let mut args = vec!["--session", session, "action"];
    args.extend(action.iter().map(String::as_str));
    process::run("zellij", &args, ZELLIJ_TIMEOUT).map(|_| ())
}

/// The past Claude Code conversations of the repo at `path`, in its folder
/// and in its worktrees, without the ones that run now.
fn past(path: &str) -> Result<Vec<Conversation>, String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let home = std::path::Path::new(&home);
    let running = restart::running(home).into_iter().map(|f| f.id).collect();
    // No worktree list, as in a folder git cannot read: the repo folder and
    // what is inside it still count.
    let worktrees = process::run(
        "git",
        &["-C", path, "worktree", "list", "--porcelain"],
        GIT_TIMEOUT,
    )
    .map(|out| conversations::worktree_paths(&out))
    .unwrap_or_default();
    let projects = home.join(".claude/projects");
    let list = conversations::read(&projects, path, &worktrees, &running)?;
    // Each folder is asked once. A folder that is gone is asked about the
    // nearest folder above it that still exists.
    let mut roots: HashMap<std::path::PathBuf, Option<String>> = HashMap::new();
    let root_of = |cwd: &str| {
        let there = std::path::Path::new(cwd)
            .ancestors()
            .find(|p| p.is_dir())?
            .to_path_buf();
        roots
            .entry(there)
            .or_insert_with_key(|p| repo_root(&p.to_string_lossy()))
            .clone()
    };
    Ok(conversations::without_inner_repos(
        list, path, &worktrees, root_of,
    ))
}

/// One row of the past conversations: how long ago, where it started when
/// that is not the repo folder, and the title.
fn past_spans(c: &Conversation, now: u64) -> Vec<Span<'static>> {
    let dim = muted();
    let mut spans = vec![Span::styled(
        format!("{:>4}  ", tree::ago(now, c.modified_ms)),
        dim,
    )];
    if let Some(place) = &c.place {
        spans.push(Span::styled(place.clone(), Style::new().fg(Color::Cyan)));
        if c.gone {
            spans.push(Span::styled(" (gone)", dim));
        }
        spans.push(Span::raw("  "));
    }
    spans.push(Span::raw(preview::printable(&c.title)));
    spans
}

/// What the footer says once a conversation is resumed.
fn resumed_message(c: &Conversation, repo: &str) -> String {
    let title = &c.title;
    match (&c.place, c.gone) {
        (Some(place), true) => {
            format!("resumed \"{title}\" in {repo}: {place} is gone, so it runs in the repo folder")
        }
        (Some(place), false) => format!("resumed \"{title}\" in {repo}, in {place}"),
        (None, _) => format!("resumed \"{title}\" in {repo}"),
    }
}

/// Why the sessions cannot be read, in full, in place of the tree. The
/// reader keeps trying, so the tree shows once zellij answers.
fn draw_trouble(frame: &mut Frame, area: Rect, trouble: &str) {
    let red = Style::new().fg(Color::Red);
    let mut lines: Vec<Line> = trouble
        .lines()
        .map(|l| Line::from(Span::styled(preview::printable(l), red)))
        .collect();
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        format!("trying again every {}s", REFRESH_EVERY.as_secs()),
        muted(),
    )));
    frame.render_widget(
        Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false }),
        area,
    );
}

/// `text` on one line, for the footer: a program's error can span several.
fn one_line(text: &str) -> String {
    preview::printable(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The past conversations of a repo, newest first, with how long ago each
/// one last changed.
fn draw_past(frame: &mut Frame, area: Rect, resume: &mut Resume, now: u64) {
    let dim = muted();
    let [head, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
    let repo = &resume.repo;
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw("resume a conversation of "),
            Span::styled(
                preview::printable(&repo.name),
                Style::new().add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(preview::printable(&tree::shown_path(&repo.path)), dim),
        ])),
        head,
    );
    let list = match &resume.list {
        None => {
            frame.render_widget(
                Paragraph::new("reading the conversations…").style(dim),
                body,
            );
            return;
        }
        Some(Err(e)) => {
            frame.render_widget(
                Paragraph::new(preview::printable(e)).style(Style::new().fg(Color::Red)),
                body,
            );
            return;
        }
        Some(Ok(list)) if list.is_empty() => {
            frame.render_widget(
                Paragraph::new("no past Claude Code conversation to resume here").style(dim),
                body,
            );
            return;
        }
        Some(Ok(list)) => list,
    };
    let items: Vec<ListItem> = list
        .iter()
        .map(|c| ListItem::new(Line::from(past_spans(c, now))))
        .collect();
    let list = List::new(items).highlight_style(Style::new().bg(Color::DarkGray));
    frame.render_stateful_widget(list, body, &mut resume.chosen);
}

/// Put `url` on the clipboard of the terminal with OSC 52. zellij sends it on
/// to the terminal of each attached client, unless its `copy_command` option
/// is set: then zellij runs that command here instead. Written between two
/// draws, so it never lands inside ratatui's output.
fn copy(url: &str) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(link::osc52(url).as_bytes())?;
    out.flush()
}

/// Open `url` on the computer you sit at, see `opener`. Ok: where it
/// opened, None for this computer. Err: why not, as "cannot open it: ...".
fn open_here_or_there(url: &str) -> Result<Option<std::net::IpAddr>, String> {
    match opener::find() {
        Opener::Here => open(url)
            .map(|()| None)
            .map_err(|e| format!("cannot open it: {e}")),
        Opener::Ssh(ip) => open_over_ssh(ip, url)
            .map(|()| Some(ip))
            .map_err(|e| format!("cannot open it on {ip}: {e}")),
    }
}

/// Open `url` in the browser. Not through `process::run`: the opener can
/// leave the browser running with its output, and `run` would wait for it,
/// then kill it. Its own process group keeps the browser alive after we quit.
fn open(url: &str) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut command = std::process::Command::new(opener);
    command.arg(url);
    launch(command, OPENER_WAIT)
}

/// How long `open` waits for the opener. One that fails, fails fast.
const OPENER_WAIT: Duration = Duration::from_secs(3);

/// Run `command` with no input or output, and wait for it, at most `wait`.
/// Ok: it ended well, or still runs after `wait`. When no browser runs yet,
/// xdg-open often runs the new browser in the foreground, and ends only
/// when the browser closes, so still running means the page opened.
/// Err: it ended with an error, or could not start.
fn launch(mut command: std::process::Command, wait: Duration) -> Result<(), String> {
    let opener = command.get_program().to_string_lossy().into_owned();
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().map_err(|e| format!("{opener}: {e}"))?;
    let deadline = Instant::now() + wait;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("{opener} {status}")),
            Ok(None) if Instant::now() >= deadline => {
                // It may run the browser itself now, so it is not killed.
                // A thread waits for its end, so it leaves no zombie.
                std::thread::spawn(move || child.wait());
                return Ok(());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("{opener}: {e}")),
        }
    }
}

/// Open `url` on the computer at `ip`, a Mac, with `ssh <ip> open <url>`.
/// No prompt can show: the tree holds the terminal. So the desktop needs a
/// key the Mac accepts, and the Mac's host key known, from one earlier
/// `ssh <ip>` by hand. The user name comes from `~/.ssh/config`.
fn open_over_ssh(ip: std::net::IpAddr, url: &str) -> Result<(), String> {
    let host = ip.to_string();
    let url = opener::shell_word(url);
    let args = [
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=5",
        &host,
        "open",
        &url,
    ];
    // `process::run` puts the whole command in front of its error. Keep
    // only ssh's own words, which fit the footer.
    let command = format!("ssh {}: ", args.join(" "));
    process::run("ssh", &args, Duration::from_secs(10))
        .map(|_| ())
        .map_err(|e| {
            let said = e.strip_prefix(&command).unwrap_or(&e);
            said.lines().last().unwrap_or("ssh failed").to_owned()
        })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{
        Answer, App, Asked, KeyCode, KeyEvent, KeyModifiers, Outcome, READY_HELP_BOARD,
        READY_HELPS, READY_HELPS_MAP, TREE_HELP_BOARD, TREE_HELPS, TREE_HELPS_MAP, fit_help,
        key_helps, launch, mpsc, preview,
    };
    use ratatui::text::Line;
    use std::process::Command;
    use std::time::{Duration, Instant};

    /// A digit one past the last choice is not the button: on a form with
    /// one question, "Submit" would send the answers.
    #[test]
    fn a_digit_past_the_last_choice_does_nothing() {
        let screen = include_str!("../testdata/form3-checked-claude-2.1.354-title-rule.ansi");
        let form = preview::form(screen).unwrap();
        assert_eq!(
            (form.choices.len(), form.button.as_deref()),
            (4, Some("Next"))
        );
        let mut app = App {
            answering: Some(Answer {
                pane: ("s".to_owned(), 1),
                asked: Asked::Form(form),
                choice: 0,
                typing: None,
            }),
            ..App::default()
        };
        let (done, got) = mpsc::channel();
        app.answer_key(KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE), &done);
        assert!(!app.pressing);
        assert_eq!(app.answering.as_ref().map(|a| a.choice), Some(0));
        assert!(got.try_recv().is_err());
    }

    /// Down to Ham, then Enter checks it: Claude's cursor stays on the
    /// first box, but the highlight stays on Ham, so a second Enter does
    /// not check Cheese.
    #[test]
    fn the_highlight_stays_after_a_box_is_checked() {
        let screen = include_str!("../testdata/form3-checked-claude-2.1.354-title-rule.ansi");
        let before = screen.replacen("[✔]\u{1b}[m Ham", "[ ]\u{1b}[m Ham", 1);
        let (seen, now) = (
            preview::form(&before).unwrap(),
            preview::form(screen).unwrap(),
        );
        assert_eq!(now.cursor, preview::FormCursor::Choice(0));
        let pane = ("s".to_owned(), 1);
        let mut app = App {
            answering: Some(Answer {
                pane: pane.clone(),
                asked: Asked::Form(seen),
                choice: 0,
                typing: None,
            }),
            ..App::default()
        };
        let (done, _got) = mpsc::channel();
        for _ in 0..2 {
            app.answer_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &done);
        }
        app.pressing = true;
        app.answered(
            pane.clone(),
            Outcome {
                pressed: true,
                clear: true,
                message: "checked \"Ham\"".to_owned(),
                now: Some(Asked::Form(now.clone())),
            },
        );
        assert_eq!(app.answering.as_ref().map(|a| a.choice), Some(2));
        // A new question starts at Claude's cursor.
        let color = include_str!("../testdata/form3-color-claude-2.1.354-title-rule.ansi");
        app.answered(
            pane,
            Outcome {
                pressed: true,
                clear: true,
                message: String::new(),
                now: Some(Asked::Form(preview::form(color).unwrap())),
            },
        );
        assert_eq!(app.answering.as_ref().map(|a| a.choice), Some(0));
    }

    #[test]
    fn an_opener_that_still_runs_counts_as_opened() {
        // xdg-open can run the browser in the foreground, and end only when
        // the browser closes: still running after the wait means it opened.
        let start = Instant::now();
        let mut sleep = Command::new("sleep");
        sleep.arg("5");
        assert_eq!(launch(sleep, Duration::from_millis(200)), Ok(()));
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(200), "{took:?}");
        assert!(took < Duration::from_secs(2), "{took:?}");
        assert_eq!(launch(Command::new("true"), Duration::from_secs(5)), Ok(()));
        // An opener that fails, fails fast: that is an error.
        let start = Instant::now();
        let failed = launch(Command::new("false"), Duration::from_secs(5)).unwrap_err();
        assert!(failed.starts_with("false exit status: 1"), "{failed}");
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_late_map_result_keeps_a_newer_message() {
        let mut app = App {
            keys: 1,
            message: Some("copied the link".to_owned()),
            ..App::default()
        };
        // `m` was asked at key 0: a key came since, with its own message.
        app.link_done(0, "opened http://localhost:8080/map/w/1".to_owned());
        assert_eq!(app.message.as_deref(), Some("copied the link"));
        // A key came since, but the footer is empty: the result shows.
        app.message = None;
        app.link_done(0, "opened http://localhost:8080/map/w/1".to_owned());
        assert_eq!(
            app.message.as_deref(),
            Some("opened http://localhost:8080/map/w/1")
        );
        // No key since: the result shows, whatever the footer says.
        app.message = Some("still reading the zellij sessions".to_owned());
        app.link_done(1, "map: cannot open it: xdg-open exit status: 3".to_owned());
        assert_eq!(
            app.message.as_deref(),
            Some("map: cannot open it: xdg-open exit status: 3")
        );
    }

    #[test]
    fn a_short_help_fits_a_popup_in_80_columns() {
        // The popup takes 90% of 80 columns, less its frame.
        for helps in [TREE_HELPS, READY_HELPS, TREE_HELPS_MAP, READY_HELPS_MAP] {
            let shortest = helps.last().unwrap();
            assert!(Line::from(*shortest).width() <= 70, "{shortest}");
            assert_eq!(fit_help(helps, 70), *shortest);
        }
        // A whole 80-column terminal shows a longer one.
        assert!(fit_help(TREE_HELPS, 80).contains("R resume"));
        assert_eq!(fit_help(READY_HELPS, 80), READY_HELPS[0]);
        // With `m`, a whole 180-column terminal still shows the longest.
        assert_eq!(fit_help(TREE_HELPS_MAP, 180), TREE_HELPS_MAP[0]);
    }

    #[test]
    fn b_shows_only_in_the_longest_help() {
        for (ready, map) in [(false, false), (false, true), (true, false), (true, true)] {
            let with = key_helps(ready, map, true);
            let without = key_helps(ready, map, false);
            assert!(with[0].contains("b board"), "{}", with[0]);
            assert_eq!(with[1..], without[..]);
            assert!(without.iter().all(|h| !h.contains("b board")));
            // The 80-column help is the same with or without `b`.
            assert_eq!(fit_help(&with, 80), fit_help(&without, 80));
            assert_eq!(fit_help(&with, 70), fit_help(&without, 70));
            // Apart from `b`, the longest help is the one without it.
            assert_eq!(with[0].replace(" · b board", ""), without[0]);
        }
        // A whole 180-column terminal shows `b` without `m`.
        assert_eq!(
            fit_help(&key_helps(false, false, true), 180),
            TREE_HELP_BOARD
        );
        // The ready view shows `b` in a whole 100-column terminal.
        assert_eq!(
            fit_help(&key_helps(true, false, true), 100),
            READY_HELP_BOARD
        );
    }

    #[test]
    fn b_in_the_help_never_pushes_out_a_key() {
        // At any width, the help with `b` is the help without it, or the
        // same with `b` added.
        for (ready, map) in [(false, false), (false, true), (true, false), (true, true)] {
            let (with, without) = (key_helps(ready, map, true), key_helps(ready, map, false));
            for room in 0..=200 {
                let (a, b) = (fit_help(&with, room), fit_help(&without, room));
                assert!(
                    a == b || a.replace(" · b board", "") == b,
                    "{room} columns: {a} | {b}"
                );
            }
        }
    }

    #[test]
    fn m_in_the_help_never_pushes_out_the_pr_keys() {
        // Wherever a whole help without `m` shows `o`, the help with `m`
        // shows `o`, `O`, `y` and `m` too. Below the shortest help, both
        // are cut, and only keep their first keys.
        let shows_o = |helps: &[&str], room| {
            let help = fit_help(helps, room);
            helps.contains(&help.as_str()) && help.contains("o open")
        };
        for room in 0..=200 {
            let tree = fit_help(TREE_HELPS_MAP, room);
            if shows_o(TREE_HELPS, room) {
                for key in ["o open", "m map", "O ", "y copy"] {
                    assert!(tree.contains(key), "{room} columns: {tree}");
                }
            }
            let ready = fit_help(READY_HELPS_MAP, room);
            if shows_o(READY_HELPS, room) {
                for key in ["o open", "m map", "O next"] {
                    assert!(ready.contains(key), "{room} columns: {ready}");
                }
            }
        }
    }

    #[test]
    fn the_help_fits_without_cutting_a_key() {
        let helps = ["a long help · with keys", "short · help · q quit"];
        assert_eq!(fit_help(&helps, 40), "a long help · with keys");
        assert_eq!(fit_help(&helps, 21), "short · help · q quit");
        assert_eq!(fit_help(&helps, 20), "short · help");
        assert_eq!(fit_help(&helps, 4), "");
    }
}
