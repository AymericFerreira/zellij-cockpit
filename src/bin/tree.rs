//! cockpit-tree: every coding-agent pane in every zellij session, as a tree
//! grouped by repo.
//!
//! In a terminal it runs as a TUI that refreshes on its own: move with the
//! arrows or j/k, Enter jumps to the pane, o opens a PR, z shows the panes
//! idle for more than a day, q quits. With
//! `--once`, or when its output is not a terminal, it prints the tree once.
//! With `--popup`, a jump also quits, so a floating pane opened by a
//! shortcut closes once it has done its job.
//!
//! Beside the tree, a preview shows the last lines of the selected pane, so
//! you can read what an agent asks without jumping to it. `p` hides it.

use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use colored::Colorize;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};
use ratatui::{DefaultTerminal, Frame};
use serde_json::Value;

use zellij_cockpit::pr::{self, PaneTag};
use zellij_cockpit::preview;
use zellij_cockpit::process;
use zellij_cockpit::tree::{self, Pane, Row, Target, Tone, Tree};

const ZELLIJ_TIMEOUT: Duration = Duration::from_secs(5);
const GIT_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the TUI reads the sessions again.
const REFRESH_EVERY: Duration = Duration::from_secs(2);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let once = args.iter().any(|a| a == "--once");
    let popup = args.iter().any(|a| a == "--popup");
    if once || !std::io::stdout().is_terminal() {
        match Reader::default().read() {
            Ok(snapshot) => {
                for e in &snapshot.errors {
                    eprintln!("cockpit-tree: {e}");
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
    let terminal = ratatui::init();
    let app = App {
        popup,
        preview_on: true,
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
}

impl Snapshot {
    fn rows(&self, show_folded: bool) -> Vec<Row> {
        tree::rows(&self.tree, show_folded, self.many_sessions, self.now)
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
}

impl Reader {
    /// Fails only when the sessions cannot be listed at all.
    fn read(&mut self) -> Result<Snapshot, String> {
        let now = now_ms();
        let tags = tags();
        let sessions = sessions()?;
        let mut panes = Vec::new();
        let mut errors = Vec::new();
        for session in &sessions {
            match session_panes(session, &tags, now) {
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
        Ok(Snapshot {
            tree: tree::fold(repos, now, &chrono::Local),
            many_sessions: sessions.len() > 1,
            now,
            errors,
        })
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

fn session_panes(session: &str, tags: &[PaneTag], now: u64) -> Result<Vec<Pane>, String> {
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
    let json: Value =
        serde_json::from_str(&out).map_err(|e| format!("cannot read session {session}: {e}"))?;
    Ok(tree::panes(session, &json, tags, now))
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
    /// The last read of a pane: its useful lines, or why it failed.
    preview: Option<(PaneKey, Result<Vec<String>, String>)>,
    /// "tab · repo" for each pane, as the preview's title.
    about: HashMap<PaneKey, String>,
}

/// A pane in a zellij session.
type PaneKey = (String, u32);

/// What a jump or an open reports back to the screen.
enum Done {
    Jump { worked: bool, message: String },
    Open(String),
}

impl App {
    fn run(mut self, mut terminal: DefaultTerminal) -> std::io::Result<()> {
        // Read the sessions on a thread: a slow `zellij` or `git` call must
        // never freeze the keys.
        let (tx, rx) = mpsc::channel::<Result<Snapshot, String>>();
        let (wake, woken) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let mut reader = Reader::default();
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
        let (read_tx, reads) = mpsc::channel::<(PaneKey, Result<Vec<String>, String>)>();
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
                        self.snapshot = Some(snapshot);
                        self.show();
                    }
                    // Keep the last rows: they are better than nothing.
                    Err(e) => self.trouble = Some(e),
                }
            }
            while let Ok((pane, read)) = reads.try_recv() {
                if self.previewing.as_ref() == Some(&pane) {
                    self.preview = Some((pane, read));
                }
            }
            let selected = self
                .target()
                .filter(|_| self.preview_on)
                .map(|t| (t.session.clone(), t.pane));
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
                    Done::Open(message) => self.message = Some(message),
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
                    KeyCode::Enter => self.jump(&done),
                    KeyCode::Char('o') => self.open_pr(&done),
                    KeyCode::Char('p') => self.preview_on = !self.preview_on,
                    KeyCode::Char('z') => {
                        self.show_folded = !self.show_folded;
                        self.show();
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
        let rows = snapshot.rows(self.show_folded);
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

    fn jump(&mut self, done: &mpsc::Sender<Done>) {
        if self.jumping {
            self.message = Some("still jumping to the last pane".to_owned());
            return;
        }
        let Some(target) = self.target().cloned() else {
            return;
        };
        self.jumping = true;
        let done = done.clone();
        std::thread::spawn(move || {
            let _ = done.send(match jump(&target) {
                Ok(()) => Done::Jump {
                    worked: true,
                    message: format!("jumped to {} pane {}", target.session, target.pane),
                },
                Err(e) => Done::Jump {
                    worked: false,
                    message: format!("cannot jump: {e}"),
                },
            });
        });
    }

    fn open_pr(&mut self, done: &mpsc::Sender<Done>) {
        let Some(url) = self.target().and_then(|t| t.url.clone()) else {
            self.message = Some("select a PR row to open it".to_owned());
            return;
        };
        let done = done.clone();
        std::thread::spawn(move || {
            let message = match open(&url) {
                Ok(()) => format!("opened {url}"),
                Err(e) => format!("cannot open the PR: {e}"),
            };
            let _ = done.send(Done::Open(message));
        });
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [body, footer] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(frame.area());
        if !self.loaded {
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
        }
        let help = "↑↓ move · enter jump · o open PR · p preview · z folded · r refresh · q quit";
        let mut spans = Vec::new();
        if let Some(m) = &self.message {
            spans.push(Span::styled(
                format!("{m}   "),
                Style::new().fg(Color::Yellow),
            ));
        }
        if let Some(t) = &self.trouble {
            spans.push(Span::styled(format!("{t}   "), Style::new().fg(Color::Red)));
        }
        spans.push(Span::styled(help, Style::new().add_modifier(Modifier::DIM)));
        let text = Line::from(spans);
        frame.render_widget(Paragraph::new(text), footer);
    }
}

impl App {
    /// The last lines of the selected pane, with "tab · repo" on top.
    fn draw_preview(&self, frame: &mut Frame, area: ratatui::layout::Rect, borders: Borders) {
        let dim = Style::new().add_modifier(Modifier::DIM);
        let title = self
            .previewing
            .as_ref()
            .and_then(|pane| self.about.get(pane))
            .map(|about| format!(" {about} "))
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
        let text = match (&self.previewing, &self.preview) {
            (None, _) => Paragraph::new("select a pane to see its last lines").style(dim),
            (Some(want), Some((pane, read))) if pane == want => match read {
                Ok(lines) => {
                    let rows = preview::bottom(
                        preview::wrap(lines, inner.width as usize),
                        inner.height as usize,
                    );
                    Paragraph::new(rows.into_iter().map(Line::from).collect::<Vec<_>>())
                }
                Err(e) => Paragraph::new(preview::printable(&format!("cannot read the pane: {e}")))
                    .style(Style::new().fg(Color::Red)),
            },
            _ => Paragraph::new("reading the pane…").style(dim),
        };
        frame.render_widget(text, inner);
    }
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
fn read_pane((session, pane): &PaneKey) -> Result<Vec<String>, String> {
    let pane = format!("terminal_{pane}");
    let args = [
        "--session",
        session.as_str(),
        "action",
        "dump-screen",
        "--pane-id",
        pane.as_str(),
    ];
    process::run("zellij", &args, ZELLIJ_TIMEOUT).map(|screen| preview::screen_lines(&screen))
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
    command
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{opener} {status}")),
        Err(e) => Err(format!("{opener}: {e}")),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
