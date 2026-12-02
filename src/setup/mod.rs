//! `cockpit-setup`: the setup steps of the README, done for you.
//!
//! [`plan`] reads the files and works out every change, without writing anything.
//! [`apply`] backs up and writes them.
//! The layout, the theme and the hooks are built into the binary, so it works from a
//! release download, with no checkout of the repo.

pub mod apply;
pub mod claude;
pub mod paths;
pub mod zellij;

use std::path::{Path, PathBuf};

use paths::Env;
use zellij::OtherLayout;

/// The cockpit layout, `assets/layout.kdl`.
pub const LAYOUT: &str = include_str!("../../assets/layout.kdl");
/// The cockpit theme, `assets/themes/cockpit.kdl`.
pub const THEME: &str = include_str!("../../assets/themes/cockpit.kdl");
/// The Claude Code hooks of the PR tags, `assets/cockpit-hooks.json`.
pub const HOOKS: &str = include_str!("../../assets/cockpit-hooks.json");

/// What `just install` puts in the plugins folder.
pub const BINARIES: [&str; 5] = [
    "zellij-cockpit.wasm",
    "cockpit-helper",
    "cockpit-pr",
    "cockpit-tree",
    "cockpit-restart",
];

/// The commands you run by name, linked into `~/.local/bin`.
pub const LINKED: [&str; 2] = ["cockpit-tree", "cockpit-restart"];

/// A file to create or change.
#[derive(Debug, Clone, PartialEq)]
pub struct FileChange {
    pub path: PathBuf,
    /// The text the plan read. `None` when the file does not exist yet.
    pub before: Option<String>,
    pub after: String,
    /// What changes, one short line each.
    pub what: Vec<String>,
}

/// A symbolic link to create.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkChange {
    pub link: PathBuf,
    pub target: PathBuf,
}

/// Everything setup would do, and what it leaves to you.
#[derive(Debug, Default)]
pub struct Plan {
    pub zellij_config: Option<PathBuf>,
    pub claude_settings: Option<PathBuf>,
    pub files: Vec<FileChange>,
    pub links: Vec<LinkChange>,
    /// What is already set up.
    pub done: Vec<String>,
    /// Steps left alone on purpose, with what to do by hand.
    pub notes: Vec<String>,
    /// Steps that could not run, such as a file that does not parse.
    pub refused: Vec<String>,
    /// Binaries missing from the plugins folder.
    pub missing_binaries: Vec<PathBuf>,
}

impl Plan {
    /// True when there is nothing to write.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.links.is_empty()
    }
}

/// Read a text file. `None` when it does not exist.
pub fn read(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| "it is not UTF-8 text".to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Work out every change. Reads files, writes nothing.
pub fn plan(env: &Env) -> Plan {
    let mut plan = Plan::default();
    plan_zellij(env, &mut plan);
    plan_claude(env, &mut plan);
    plan_links(env, &mut plan);
    plan.missing_binaries = BINARIES
        .iter()
        .map(|b| env.plugins_dir().join(b))
        .filter(|p| !p.exists())
        .collect();
    plan
}

/// Plan an installed copy of one of our files: create it, or update it when it differs.
fn plan_own_file(env: &Env, plan: &mut Plan, path: PathBuf, content: &str, name: &str) -> bool {
    match read(&path) {
        Ok(None) => {
            plan.files.push(FileChange {
                path,
                before: None,
                after: content.to_string(),
                what: vec![format!("add {name}")],
            });
            true
        }
        Ok(Some(text)) if text == content => {
            plan.done.push(format!("{name} is in {}", env.show(&path)));
            true
        }
        Ok(Some(text)) => {
            plan.files.push(FileChange {
                path,
                before: Some(text),
                after: content.to_string(),
                what: vec![format!("update {name} to this version")],
            });
            true
        }
        Err(e) => {
            plan.refused
                .push(format!("Cannot read {}: {e}.", env.show(&path)));
            false
        }
    }
}

fn plan_zellij(env: &Env, plan: &mut Plan) {
    let dir = match env.zellij_config_dir() {
        Ok(dir) => dir,
        Err(e) => {
            plan.refused.push(e);
            return;
        }
    };
    let file = env.zellij_config_file(&dir);
    plan.zellij_config = Some(file.clone());
    let before = match read(&file) {
        Ok(text) => text,
        Err(e) => {
            plan.refused
                .push(format!("Cannot read {}: {e}.", env.show(&file)));
            return;
        }
    };
    let text = before.clone().unwrap_or_default();
    let doc = match zellij::parse(&text) {
        Ok(doc) => doc,
        Err(e) => {
            plan.refused.push(format!(
                "Left the zellij setup alone: {} cannot be changed safely, because {e}. \
                 Fix it, or follow the README by hand.",
                env.show(&file)
            ));
            return;
        }
    };

    // zellij reads `layout_dir` and `theme_dir` as given. A relative one depends on the
    // folder zellij starts in, so we cannot know where it points.
    let mut folder = |option: &str, default: &str| match zellij::string_option(&doc, option) {
        None => Some(dir.join(default)),
        Some(p) if Path::new(&p).is_absolute() => Some(PathBuf::from(p)),
        Some(p) => {
            plan.refused.push(format!(
                "Your zellij config sets {option} \"{p}\", a relative path. \
                 cockpit-setup only uses absolute paths, so it left the {default} alone."
            ));
            None
        }
    };
    let layout_dir = folder("layout_dir", "layouts");
    let theme_dir = folder("theme_dir", "themes");

    let theme_ok = match theme_dir {
        Some(theme_dir) => plan_own_file(
            env,
            plan,
            theme_dir.join("cockpit.kdl"),
            THEME,
            "the cockpit theme",
        ),
        None => false,
    };

    let layout_ok = match &layout_dir {
        Some(layout_dir) => {
            let path = layout_dir.join("cockpit.kdl");
            match read(&path) {
                Ok(None) => {
                    plan.files.push(FileChange {
                        path,
                        before: None,
                        after: LAYOUT.to_string(),
                        what: vec!["add the cockpit layout, with the bar on top".to_string()],
                    });
                    true
                }
                Ok(Some(existing)) => match zellij::has_cockpit_bar(&existing) {
                    Ok(true) => {
                        plan.done
                            .push(format!("{} has the cockpit bar", env.show(&path)));
                        true
                    }
                    Ok(false) => {
                        plan.notes.push(format!(
                            "{} exists, without the cockpit bar. Kept it, and did not set \
                             default_layout. Copy into it the default_tab_template block of \
                             assets/layout.kdl, in the zellij-cockpit repo.",
                            env.show(&path)
                        ));
                        false
                    }
                    Err(e) => {
                        plan.refused
                            .push(format!("Left {} alone, because {e}.", env.show(&path)));
                        false
                    }
                },
                Err(e) => {
                    plan.refused
                        .push(format!("Cannot read {}: {e}.", env.show(&path)));
                    false
                }
            }
        }
        None => false,
    };

    let other = |name: &str| match &layout_dir {
        Some(layout_dir) => other_layout(layout_dir, name),
        None => OtherLayout::Unknown,
    };
    let wants = zellij::Wants {
        layout: layout_ok,
        theme: theme_ok,
    };
    match zellij::plan_config(&text, wants, other) {
        Ok(config) => {
            plan.done.extend(config.done);
            plan.notes.extend(config.notes);
            if config.text != text {
                plan.files.push(FileChange {
                    path: file,
                    before,
                    after: config.text,
                    what: config.changes,
                });
            }
        }
        Err(e) => plan
            .refused
            .push(format!("Left {} alone, because {e}.", env.show(&file))),
    }
}

/// What a `default_layout` other than "cockpit" names.
/// zellij reads a name as `<layout_dir>/<name>.kdl`, and a path ending in `.kdl` as a file.
fn other_layout(layout_dir: &Path, name: &str) -> OtherLayout {
    let path = if name.ends_with(".kdl") || name.contains('/') {
        layout_dir.join(name)
    } else {
        layout_dir.join(format!("{name}.kdl"))
    };
    match read(&path) {
        Ok(Some(text)) => match zellij::has_cockpit_bar(&text) {
            Ok(true) => OtherLayout::HasBar,
            Ok(false) => OtherLayout::NoBar,
            Err(_) => OtherLayout::Unknown,
        },
        Ok(None) if name == "default" => OtherLayout::BuiltIn,
        _ => OtherLayout::Unknown,
    }
}

fn plan_claude(env: &Env, plan: &mut Plan) {
    let dir = env.claude_dir();
    if !dir.is_dir() {
        plan.notes.push(format!(
            "Claude Code not found: {} does not exist. Skipped the hooks of the PR tags. \
             Run cockpit-setup again once Claude Code is installed.",
            env.show(&dir)
        ));
        return;
    }
    let file = dir.join("settings.json");
    plan.claude_settings = Some(file.clone());
    let before = match read(&file) {
        Ok(text) => text,
        Err(e) => {
            plan.refused
                .push(format!("Cannot read {}: {e}.", env.show(&file)));
            return;
        }
    };
    let text = before.clone().unwrap_or_default();
    let wanted = serde_json::from_str(HOOKS).expect("assets/cockpit-hooks.json is valid JSON");
    match claude::plan_hooks(&text, &wanted) {
        Ok(hooks) => {
            plan.done.extend(hooks.done);
            plan.notes.extend(hooks.notes);
            if hooks.text != text {
                plan.files.push(FileChange {
                    path: file,
                    before,
                    after: hooks.text,
                    what: hooks.changes,
                });
            }
        }
        Err(e) => plan.refused.push(format!(
            "Left {} alone, because {e}. Fix it, or merge the hooks of the README by hand.",
            env.show(&file)
        )),
    }
}

fn plan_links(env: &Env, plan: &mut Plan) {
    let bin = env.bin_dir();
    for name in LINKED {
        let link = bin.join(name);
        let target = env.plugins_dir().join(name);
        match std::fs::symlink_metadata(&link) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                plan.links.push(LinkChange { link, target });
            }
            Ok(meta)
                if meta.file_type().is_symlink()
                    && std::fs::read_link(&link).is_ok_and(|t| t == target) =>
            {
                plan.done
                    .push(format!("{} links to {name}", env.show(&link)));
            }
            Ok(_) => plan.notes.push(format!(
                "{} exists and is not a link to cockpit's {name}. Kept it.",
                env.show(&link)
            )),
            Err(e) => plan
                .refused
                .push(format!("Cannot check {}: {e}.", env.show(&link))),
        }
    }
    if !env.on_path(&bin) {
        plan.notes.push(format!(
            "{} is not in your PATH. Add it to run cockpit-tree and cockpit-restart by name.",
            env.show(&bin)
        ));
    }
}

/// The change as a unified diff. A new file shows every line as added.
pub fn diff(env: &Env, change: &FileChange) -> String {
    let label = env.show(&change.path);
    let old_label = if change.before.is_some() {
        label.clone()
    } else {
        "/dev/null".to_string()
    };
    similar::TextDiff::from_lines(change.before.as_deref().unwrap_or(""), &change.after)
        .unified_diff()
        .context_radius(3)
        .header(&old_label, &label)
        .to_string()
}

/// A fresh, empty folder under the temp folder, removed when the test ends.
#[cfg(test)]
pub(crate) struct TempDir(PathBuf);

#[cfg(test)]
impl TempDir {
    pub(crate) fn new(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("cockpit-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

#[cfg(test)]
impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh HOME, with nothing in it.
    fn home(name: &str) -> TempDir {
        TempDir::new(&format!("plan-{name}"))
    }

    fn env(home: &Path) -> Env {
        Env {
            home: home.to_path_buf(),
            cwd: home.to_path_buf(),
            path: Some(home.join(".local/bin").into_os_string()),
            ..Env::default()
        }
    }

    fn apply_all(plan: &Plan) {
        for change in &plan.files {
            apply::write_file(change, "20261202-120000").unwrap();
        }
        for link in &plan.links {
            apply::make_link(link).unwrap();
        }
    }

    #[test]
    fn an_empty_home_gets_everything_then_nothing() {
        let home = home("empty");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let e = env(&home);
        let plan = plan(&e);
        assert!(plan.refused.is_empty(), "{:?}", plan.refused);
        let paths: Vec<String> = plan.files.iter().map(|f| e.show(&f.path)).collect();
        assert_eq!(
            paths,
            [
                "~/.config/zellij/themes/cockpit.kdl",
                "~/.config/zellij/layouts/cockpit.kdl",
                "~/.config/zellij/config.kdl",
                "~/.claude/settings.json"
            ]
        );
        assert_eq!(plan.links.len(), 2);
        assert_eq!(plan.missing_binaries.len(), 5);
        apply_all(&plan);

        let again = super::plan(&e);
        assert!(again.is_empty(), "{:?} {:?}", again.files, again.links);
        assert!(again.refused.is_empty());
        let layout =
            std::fs::read_to_string(home.join(".config/zellij/layouts/cockpit.kdl")).unwrap();
        assert_eq!(layout, LAYOUT);
    }

    #[test]
    fn without_claude_code_the_hooks_are_skipped() {
        let home = home("noclaude");
        let plan = plan(&env(&home));
        assert!(plan.claude_settings.is_none());
        assert!(
            plan.notes
                .iter()
                .any(|n| n.contains("Claude Code not found"))
        );
        assert!(!home.join(".claude").exists());
    }

    #[test]
    fn a_broken_config_is_refused_and_left_alone() {
        let home = home("broken");
        let dir = home.join(".config/zellij");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.kdl"), "theme \"x\nkeybinds {").unwrap();
        let plan = plan(&env(&home));
        assert!(
            plan.refused[0].contains("cannot be changed safely"),
            "{:?}",
            plan.refused
        );
        assert!(plan.files.iter().all(|f| !f.path.starts_with(&dir)));
    }

    #[test]
    fn a_foreign_cockpit_layout_is_kept_and_default_layout_not_set() {
        let home = home("foreign");
        let dir = home.join(".config/zellij/layouts");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cockpit.kdl"), "layout {\n    pane\n}\n").unwrap();
        let plan = plan(&env(&home));
        assert!(
            plan.notes
                .iter()
                .any(|n| n.contains("without the cockpit bar"))
        );
        let config = plan
            .files
            .iter()
            .find(|f| f.path.ends_with("config.kdl"))
            .unwrap();
        assert!(!config.after.contains("default_layout"));
    }

    #[test]
    fn layout_and_theme_dir_options_are_followed() {
        let home = home("dirs");
        let dir = home.join(".config/zellij");
        std::fs::create_dir_all(&dir).unwrap();
        let config = format!(
            "layout_dir \"{0}/l\"\ntheme_dir \"{0}/t\"\n",
            home.display()
        );
        std::fs::write(dir.join("config.kdl"), config).unwrap();
        let plan = plan(&env(&home));
        let paths: Vec<&PathBuf> = plan.files.iter().map(|f| &f.path).collect();
        assert!(paths.contains(&&home.join("t/cockpit.kdl")));
        assert!(paths.contains(&&home.join("l/cockpit.kdl")));
    }

    #[test]
    fn a_built_in_default_layout_is_switched_but_a_custom_one_is_not() {
        let home = home("deflayout");
        let dir = home.join(".config/zellij");
        std::fs::create_dir_all(dir.join("layouts")).unwrap();
        std::fs::write(dir.join("config.kdl"), "default_layout \"default\"\n").unwrap();
        let p = plan(&env(&home));
        let config = p
            .files
            .iter()
            .find(|f| f.path.ends_with("config.kdl"))
            .unwrap();
        assert!(config.after.starts_with("default_layout \"cockpit\"\n"));

        std::fs::write(dir.join("layouts/default.kdl"), "layout {\n    pane\n}\n").unwrap();
        let p = plan(&env(&home));
        let config = p
            .files
            .iter()
            .find(|f| f.path.ends_with("config.kdl"))
            .unwrap();
        assert!(config.after.starts_with("default_layout \"default\"\n"));
        assert!(
            p.notes
                .iter()
                .any(|n| n.contains("default_layout \"default\""))
        );
    }

    #[test]
    fn diff_shows_new_files_in_full() {
        let e = env(Path::new("/home/me"));
        let change = FileChange {
            path: PathBuf::from("/home/me/a.kdl"),
            before: None,
            after: "one\ntwo\n".to_string(),
            what: vec![],
        };
        assert_eq!(
            diff(&e, &change),
            "--- /dev/null\n+++ ~/a.kdl\n@@ -0,0 +1,2 @@\n+one\n+two\n"
        );
    }
}
