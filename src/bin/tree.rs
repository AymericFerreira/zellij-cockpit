//! cockpit-tree: every coding-agent pane in every zellij session, as a tree
//! grouped by repo.
//!
//! In a terminal it runs as a TUI that refreshes on its own: move with the
//! arrows or j/k, Enter jumps to the pane, o opens a PR, q quits. With
//! `--once`, or when its output is not a terminal, it prints the tree once.

use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use colored::Colorize;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use ratatui::{DefaultTerminal, Frame};
use serde_json::Value;

use zellij_cockpit::pr::{self, PaneTag};
use zellij_cockpit::process;
use zellij_cockpit::tree::{self, Repo, Row, Target, Tone};

const ZELLIJ_TIMEOUT: Duration = Duration::from_secs(5);
const GIT_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the TUI reads the sessions again.
const REFRESH_EVERY: Duration = Duration::from_secs(2);

fn main() {
    let once = std::env::args().skip(1).any(|a| a == "--once");
    if once || !std::io::stdout().is_terminal() {
        let mut roots = HashMap::new();
        let snapshot = Snapshot::read(&mut roots);
        print(&snapshot.rows());
        return;
    }
    let terminal = ratatui::init();
    let result = App::default().run(terminal);
    ratatui::restore();
    if let Err(e) = result {
        eprintln!("cockpit-tree: {e}");
        std::process::exit(1);
    }
}

/// Everything read in one refresh.
struct Snapshot {
    repos: Vec<Repo>,
    many_sessions: bool,
    now: u64,
}

impl Snapshot {
    /// Read every session. `roots` caches the repo root of each folder: a
    /// folder does not move to another repo while it is open.
    fn read(roots: &mut HashMap<String, Option<String>>) -> Snapshot {
        let now = now_ms();
        let tags = tags();
        let sessions = sessions();
        let mut panes = Vec::new();
        for session in &sessions {
            let json = process::run(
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
            .ok()
            .and_then(|out| serde_json::from_str::<Value>(&out).ok());
            if let Some(json) = json {
                panes.extend(tree::panes(session, &json, &tags, now));
            }
        }
        let repos = tree::group(panes, |cwd| {
            roots
                .entry(cwd.to_owned())
                .or_insert_with(|| repo_root(cwd))
                .clone()
        });
        Snapshot {
            repos,
            many_sessions: sessions.len() > 1,
            now,
        }
    }

    fn rows(&self) -> Vec<Row> {
        tree::rows(&self.repos, self.many_sessions, self.now)
    }
}

fn sessions() -> Vec<String> {
    process::run(
        "zellij",
        &["list-sessions", "--short", "--no-formatting"],
        ZELLIJ_TIMEOUT,
    )
    .map(|out| {
        out.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    })
    .unwrap_or_default()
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

/// The main checkout of the repo `cwd` is in, so worktrees group with it.
fn repo_root(cwd: &str) -> Option<String> {
    if cwd.is_empty() {
        return None;
    }
    let out = process::run(
        "git",
        &[
            "-C",
            cwd,
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
        ],
        GIT_TIMEOUT,
    )
    .ok()?;
    let common = Path::new(out.trim());
    let root = if common.file_name()? == ".git" {
        common.parent()?.to_path_buf()
    } else {
        // A bare repo, like `app.git`: name the group after it.
        common.with_extension("")
    };
    Some(root.to_string_lossy().into_owned())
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
                Tone::Dim => text.dimmed(),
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

#[derive(Default)]
struct App {
    rows: Vec<Row>,
    list: ListState,
    /// Shown in the footer until the next key: what a jump did, or why not.
    message: Option<String>,
    loaded: bool,
}

impl App {
    fn run(mut self, mut terminal: DefaultTerminal) -> std::io::Result<()> {
        // Read the sessions on a thread: a slow `zellij` or `git` call must
        // never freeze the keys.
        let (tx, rx) = mpsc::channel::<Snapshot>();
        let (wake, woken) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let mut roots = HashMap::new();
            loop {
                if tx.send(Snapshot::read(&mut roots)).is_err() {
                    return;
                }
                // Refresh on time, or right away when asked.
                match woken.recv_timeout(REFRESH_EVERY) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        });

        loop {
            while let Ok(snapshot) = rx.try_recv() {
                self.show(snapshot.rows());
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
                match key.code {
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
                    KeyCode::Enter => self.jump(),
                    KeyCode::Char('o') => self.open_pr(),
                    KeyCode::Char('r') => {
                        let _ = wake.send(());
                    }
                    _ => {}
                }
                break;
            }
        }
    }

    /// Take new rows, and keep the selection on the same pane or PR.
    fn show(&mut self, rows: Vec<Row>) {
        let previous = self.target().cloned();
        let at = tree::reselect(&rows, previous.as_ref());
        self.rows = rows;
        self.loaded = true;
        self.list.select(at);
    }

    fn target(&self) -> Option<&Target> {
        self.list
            .selected()
            .and_then(|i| self.rows.get(i))
            .and_then(|r| r.target.as_ref())
    }

    fn step(&mut self, forward: bool) {
        self.select(tree::step(&self.rows, self.list.selected(), forward));
    }

    fn select(&mut self, at: Option<usize>) {
        if at.is_some() {
            self.list.select(at);
        }
    }

    fn jump(&mut self) {
        let Some(target) = self.target().cloned() else {
            return;
        };
        self.message = Some(match jump(&target) {
            Ok(()) => format!("jumped to {} pane {}", target.session, target.pane),
            Err(e) => format!("cannot jump: {e}"),
        });
    }

    fn open_pr(&mut self) {
        let Some(url) = self.target().and_then(|t| t.url.clone()) else {
            self.message = Some("select a PR row to open it".to_owned());
            return;
        };
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        self.message = Some(match process::run(opener, &[&url], ZELLIJ_TIMEOUT) {
            Ok(_) => format!("opened {url}"),
            Err(e) => format!("cannot open the PR: {e}"),
        });
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [body, footer] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(frame.area());
        if !self.loaded {
            frame.render_widget(Paragraph::new("reading the zellij sessions…"), body);
        } else {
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
            frame.render_stateful_widget(list, body, &mut self.list);
        }
        let help = "↑↓ move · enter jump · o open PR · r refresh · q quit";
        let text = match &self.message {
            Some(m) => Line::from(vec![
                Span::styled(m.clone(), Style::new().fg(Color::Yellow)),
                Span::styled(
                    format!("   {help}"),
                    Style::new().add_modifier(Modifier::DIM),
                ),
            ]),
            None => Line::styled(help, Style::new().add_modifier(Modifier::DIM)),
        };
        frame.render_widget(Paragraph::new(text), footer);
    }
}

fn style(tone: Tone) -> Style {
    let s = Style::new();
    match tone {
        Tone::Plain => s,
        Tone::Bold => s.add_modifier(Modifier::BOLD),
        Tone::Dim => s.add_modifier(Modifier::DIM),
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
fn jump(target: &Target) -> Result<(), String> {
    let pane = format!("terminal_{}", target.pane);
    let here = std::env::var("ZELLIJ_SESSION_NAME").ok();
    let args: Vec<&str> = match here.as_deref() {
        Some(here) if here == target.session => vec!["action", "focus-pane-id", &pane],
        Some(_) => vec![
            "action",
            "switch-session",
            &target.session,
            "--pane-id",
            &pane,
        ],
        // Outside zellij: focus it for whoever is attached to that session.
        None => vec![
            "--session",
            &target.session,
            "action",
            "focus-pane-id",
            &pane,
        ],
    };
    process::run("zellij", &args, ZELLIJ_TIMEOUT).map(|_| ())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
