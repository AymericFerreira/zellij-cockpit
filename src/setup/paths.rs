//! Where zellij and Claude Code keep their files, found the way they find them.
//!
//! zellij 0.46 (zellij-utils `home.rs`, `input/config.rs`) looks for its config like this:
//!
//! 1. `ZELLIJ_CONFIG_FILE` (or `--config`) names the config file.
//! 2. `ZELLIJ_CONFIG_DIR` (or `--config-dir`) names the config folder.
//! 3. Else the first folder that exists: `~/.config/zellij`, then the platform folder
//!    (`$XDG_CONFIG_HOME/zellij` on Linux), then `/etc/zellij`.
//!    zellij creates `~/.config/zellij` when none exists.
//!
//! The layouts and themes folders sit in the config folder, even when
//! `ZELLIJ_CONFIG_FILE` points elsewhere. The `layout_dir` and `theme_dir` options
//! override them; [`super::zellij`] reads those from the config.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The environment the paths depend on.
/// Tests build one by hand, so they never read the real HOME.
#[derive(Debug, Clone, Default)]
pub struct Env {
    pub home: PathBuf,
    pub xdg_config_home: Option<PathBuf>,
    pub zellij_config_dir: Option<PathBuf>,
    pub zellij_config_file: Option<PathBuf>,
    /// Claude Code keeps its settings here instead of `~/.claude` when it is set.
    pub claude_config_dir: Option<PathBuf>,
    pub path: Option<OsString>,
    /// Relative paths in the variables above are relative to this folder.
    pub cwd: PathBuf,
    pub macos: bool,
    /// zellij's system-wide config folder, `/etc/zellij`. Empty in tests.
    pub system_config_dir: PathBuf,
}

impl Env {
    /// Read the environment of this process. An empty variable counts as unset.
    pub fn from_process() -> Result<Env, String> {
        let var = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let home = var("HOME").ok_or("HOME is not set")?;
        let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
        Ok(Env {
            home,
            xdg_config_home: var("XDG_CONFIG_HOME"),
            zellij_config_dir: var("ZELLIJ_CONFIG_DIR"),
            zellij_config_file: var("ZELLIJ_CONFIG_FILE"),
            claude_config_dir: var("CLAUDE_CONFIG_DIR"),
            path: std::env::var_os("PATH"),
            cwd,
            macos: cfg!(target_os = "macos"),
            system_config_dir: PathBuf::from("/etc/zellij"),
        })
    }

    fn absolute(&self, p: &Path) -> PathBuf {
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.cwd.join(p)
        }
    }

    /// The zellij config folder.
    /// Errors when zellij would read the system-wide config in `/etc`: cockpit-setup does
    /// not write there, and creating `~/.config/zellij` would hide that config from zellij.
    pub fn zellij_config_dir(&self) -> Result<PathBuf, String> {
        if let Some(dir) = &self.zellij_config_dir {
            return Ok(self.absolute(dir));
        }
        let home_dir = self.home.join(".config").join("zellij");
        let system = &self.system_config_dir;
        for dir in [home_dir.clone(), self.platform_config_dir(), system.clone()] {
            if !dir.as_os_str().is_empty() && dir.is_dir() {
                if &dir == system {
                    return Err(format!(
                        "zellij reads its config from {}, the system-wide folder. \
                         cockpit-setup only changes your own config. \
                         Copy that folder to {} first, or set ZELLIJ_CONFIG_DIR.",
                        system.display(),
                        home_dir.display()
                    ));
                }
                return Ok(dir);
            }
        }
        Ok(home_dir)
    }

    /// zellij's platform config folder, from the `directories` crate:
    /// `$XDG_CONFIG_HOME/zellij` on Linux (only when it is an absolute path),
    /// `~/Library/Application Support/org.Zellij-Contributors.Zellij` on macOS.
    fn platform_config_dir(&self) -> PathBuf {
        if self.macos {
            return self
                .home
                .join("Library/Application Support/org.Zellij-Contributors.Zellij");
        }
        match &self.xdg_config_home {
            Some(dir) if dir.is_absolute() => dir.join("zellij"),
            _ => self.home.join(".config").join("zellij"),
        }
    }

    /// The zellij config file: `ZELLIJ_CONFIG_FILE`, else `config.kdl` in the config folder.
    pub fn zellij_config_file(&self, config_dir: &Path) -> PathBuf {
        match &self.zellij_config_file {
            Some(file) => self.absolute(file),
            None => config_dir.join("config.kdl"),
        }
    }

    /// Where `just install` puts the binaries. The layout (`file:~/...`) and the
    /// Claude Code hooks (`$HOME/...`) name this folder, so it does not follow
    /// `XDG_CONFIG_HOME` or `ZELLIJ_CONFIG_DIR`.
    pub fn plugins_dir(&self) -> PathBuf {
        self.home.join(".config").join("zellij").join("plugins")
    }

    /// Claude Code's folder: `CLAUDE_CONFIG_DIR`, else `~/.claude`.
    pub fn claude_dir(&self) -> PathBuf {
        match &self.claude_config_dir {
            Some(dir) => self.absolute(dir),
            None => self.home.join(".claude"),
        }
    }

    /// The folder for the `cockpit-tree` and `cockpit-restart` links.
    pub fn bin_dir(&self) -> PathBuf {
        self.home.join(".local").join("bin")
    }

    /// Whether `dir` is one of the folders in PATH.
    pub fn on_path(&self, dir: &Path) -> bool {
        self.path
            .as_ref()
            .is_some_and(|p| std::env::split_paths(p).any(|d| d == dir))
    }

    /// `path` with the home folder written as `~`, for messages.
    pub fn show(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) if !self.home.as_os_str().is_empty() => {
                format!("~/{}", rest.display())
            }
            _ => path.display().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(home: &Path) -> Env {
        Env {
            home: home.to_path_buf(),
            cwd: home.to_path_buf(),
            ..Env::default()
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cockpit-setup-paths-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn config_dir_defaults_to_home_config_even_when_missing() {
        let home = tmp("missing");
        let e = env(&home);
        assert_eq!(e.zellij_config_dir().unwrap(), home.join(".config/zellij"));
    }

    #[test]
    fn config_dir_uses_xdg_only_when_home_config_is_missing() {
        let home = tmp("xdg");
        let xdg = home.join("xdg");
        std::fs::create_dir_all(xdg.join("zellij")).unwrap();
        let mut e = env(&home);
        e.xdg_config_home = Some(xdg.clone());
        assert_eq!(e.zellij_config_dir().unwrap(), xdg.join("zellij"));

        // zellij checks ~/.config/zellij first, whatever XDG_CONFIG_HOME says.
        std::fs::create_dir_all(home.join(".config/zellij")).unwrap();
        assert_eq!(e.zellij_config_dir().unwrap(), home.join(".config/zellij"));
    }

    #[test]
    fn relative_xdg_config_home_is_ignored() {
        let home = tmp("relxdg");
        std::fs::create_dir_all(home.join("rel/zellij")).unwrap();
        let mut e = env(&home);
        e.xdg_config_home = Some(PathBuf::from("rel"));
        assert_eq!(e.zellij_config_dir().unwrap(), home.join(".config/zellij"));
    }

    #[test]
    fn zellij_variables_win() {
        let home = tmp("vars");
        std::fs::create_dir_all(home.join(".config/zellij")).unwrap();
        let mut e = env(&home);
        e.zellij_config_dir = Some(PathBuf::from("/opt/zj"));
        assert_eq!(e.zellij_config_dir().unwrap(), PathBuf::from("/opt/zj"));
        let dir = e.zellij_config_dir().unwrap();
        assert_eq!(
            e.zellij_config_file(&dir),
            PathBuf::from("/opt/zj/config.kdl")
        );
        e.zellij_config_file = Some(PathBuf::from("my.kdl"));
        assert_eq!(e.zellij_config_file(&dir), home.join("my.kdl"));
    }

    #[test]
    fn claude_dir_follows_claude_config_dir() {
        let home = tmp("claude");
        let mut e = env(&home);
        assert_eq!(e.claude_dir(), home.join(".claude"));
        e.claude_config_dir = Some(PathBuf::from("/srv/claude"));
        assert_eq!(e.claude_dir(), PathBuf::from("/srv/claude"));
    }

    #[test]
    fn show_writes_home_as_tilde() {
        let e = env(Path::new("/home/me"));
        assert_eq!(
            e.show(Path::new("/home/me/.claude/settings.json")),
            "~/.claude/settings.json"
        );
        assert_eq!(e.show(Path::new("/etc/x")), "/etc/x");
    }
}
