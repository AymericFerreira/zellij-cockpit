//! PR tags on pane names.
//!
//! When a Claude session opens a pull request, `cockpit-pr opened` renames its
//! pane to `#438 · <title>`. `cockpit-pr refresh` asks `gh` for each tagged PR
//! and gives the pane its old name back once every PR on it is merged or closed.
//!
//! This module holds the pure parts (parsing and naming) and the state file.
//! The zellij and gh calls live in `src/bin/pr.rs`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Pr {
    pub url: String,
    pub number: u64,
}

/// One tagged pane. Saved as JSON in `tags_dir()`, see `tag_path`.
#[derive(Serialize, Deserialize, Debug, Default, Clone, PartialEq)]
pub struct PaneTag {
    pub session: String,
    pub pane: u32,
    /// The pane title before we tagged it.
    pub base: String,
    pub prs: Vec<Pr>,
    /// The name we gave the pane. If the pane shows something else, someone
    /// renamed it (or the pane id was reused), so we leave it alone.
    pub applied: String,
    /// Unix seconds of the last `gh` check.
    #[serde(default)]
    pub checked_at: u64,
}

impl Pr {
    /// `github.com` for `https://github.com/o/r/pull/1`.
    pub fn host(&self) -> &str {
        self.url
            .strip_prefix("https://")
            .and_then(|rest| rest.split('/').next())
            .unwrap_or("")
    }
}

impl PaneTag {
    pub fn name(&self) -> String {
        pane_name(&self.base, &self.prs)
    }

    /// Add a PR. Returns false if it was already there.
    pub fn add(&mut self, pr: Pr) -> bool {
        if self.prs.iter().any(|p| p.url == pr.url) {
            return false;
        }
        self.prs.push(pr);
        true
    }
}

/// True if a shell command runs `gh pr create`.
///
/// The words must be at a command position: at the start of the command, or
/// after `;`, `&&`, `|`, `(`, `$(`, `{` or a new line. Leading `VAR=value`
/// assignments and wrappers such as `env` or `timeout 60` are skipped.
/// So `echo "gh pr create"`, `grep 'gh pr create'` or a sentence in a commit
/// message do not count.
pub fn is_pr_create(command: &str) -> bool {
    const WRAPPERS: &[&str] = &[
        "env", "command", "exec", "nohup", "time", "timeout", "sudo", "if", "elif", "while",
        "until", "then", "do", "else", "!",
    ];
    // A backslash before a new line continues the same command.
    let joined = command.replace("\\\n", " ");
    let split = joined.replace([';', '&', '|', '(', ')', '{', '}'], "\n");
    split.lines().any(|segment| {
        let words: Vec<&str> = segment
            .split_whitespace()
            .skip_while(|w| {
                WRAPPERS.contains(w)
                    || w.starts_with(|c: char| c.is_ascii_digit())
                    || is_assignment(w)
            })
            .take(3)
            .collect();
        words == ["gh", "pr", "create"]
    })
}

/// `NAME=value`, where NAME is a shell variable name.
fn is_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit())
        }
        None => false,
    }
}

/// The last pull request URL in `text`, if any.
/// `gh pr create` prints the new PR URL as its last line, so the last match is the one.
pub fn last_pr_url(text: &str) -> Option<Pr> {
    let mut found = None;
    let mut from = 0;
    while let Some(i) = text[from..].find("https://") {
        let start = from + i;
        let rest = &text[start..];
        let end = rest
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | ')' | ']' | '>' | ',' | '`')
            })
            .unwrap_or(rest.len());
        if let Some(pr) = parse_pr_url(&rest[..end]) {
            found = Some(pr);
        }
        from = start + "https://".len();
    }
    found
}

/// Parse `https://<host>/<owner>/<repo>/pull/<number>`, with an optional tail
/// such as `/files` or `#discussion`. Returns the clean URL.
pub fn parse_pr_url(url: &str) -> Option<Pr> {
    let path = url.strip_prefix("https://")?;
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 5 || parts[3] != "pull" || parts[..3].iter().any(|p| p.is_empty()) {
        return None;
    }
    let digits: String = parts[4]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let number: u64 = digits.parse().ok()?;
    Some(Pr {
        url: format!(
            "https://{}/{}/{}/pull/{}",
            parts[0], parts[1], parts[2], number
        ),
        number,
    })
}

/// `#438 · Fix camera timeout`, or `#438 #441 · ...` for several PRs.
pub fn pane_name(base: &str, prs: &[Pr]) -> String {
    let tags = prs
        .iter()
        .map(|p| format!("#{}", p.number))
        .collect::<Vec<_>>()
        .join(" ");
    let base = base.trim();
    if base.is_empty() {
        tags
    } else {
        format!("{tags} · {base}")
    }
}

/// True if `gh pr view --json state` says the PR no longer waits for review.
pub fn is_finished(state: &str) -> bool {
    matches!(state.trim(), "MERGED" | "CLOSED")
}

/// `$XDG_CACHE_HOME/zellij-cockpit`, else `$HOME/.cache/zellij-cockpit`.
/// None when neither is set: we never fall back to a shared folder like `/tmp`.
pub fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })?;
    Some(base.join("zellij-cockpit"))
}

/// The tag folder, created owner-only (0700): PR links can name private repos.
pub fn tags_dir() -> Option<PathBuf> {
    let dir = cache_dir()?.join("prs");
    create_private_dir(&dir).ok()?;
    Some(dir)
}

pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        // `mode` only applies to new folders. Fix one made by an older version.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    builder.create(dir)
}

/// `<hex of the session name>__<pane>.json`. Hex keeps every session name
/// distinct: `a b` and `a_b` get different files.
pub fn tag_path(dir: &Path, session: &str, pane: u32) -> PathBuf {
    let hex: String = session.bytes().map(|b| format!("{b:02x}")).collect();
    dir.join(format!("{hex}__{pane}.json"))
}

pub fn load(path: &Path) -> Option<PaneTag> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Write through a new temp file, then rename it over `path`, so a reader
/// never sees half a file. The temp file is created owner-only and must not
/// exist yet, so a planted file or symlink makes the save fail instead of
/// writing through it.
pub fn save(path: &Path, tag: &PaneTag) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);

    let tmp = path.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = private_file(fs::OpenOptions::new().write(true).create_new(true)).open(&tmp)?;
    let written = file
        .write_all(serde_json::to_string_pretty(tag)?.as_bytes())
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Open options that create the file as 0600 on Unix.
pub fn private_file(options: &mut fs::OpenOptions) -> &mut fs::OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// An exclusive lock over all tag files, held until it is dropped.
/// Every read-modify-write of a tag file runs under it, so two hooks never
/// overwrite each other. The kernel releases it if the process dies.
pub struct Lock {
    _file: fs::File,
}

impl Lock {
    pub fn acquire(dir: &Path) -> std::io::Result<Lock> {
        let file = private_file(
            fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true),
        )
        .open(dir.join(".lock"))?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            // SAFETY: flock only reads the descriptor, which `file` keeps open.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(Lock { _file: file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(n: u64) -> Pr {
        Pr {
            url: format!("https://github.com/o/r/pull/{n}"),
            number: n,
        }
    }

    #[test]
    fn detects_gh_pr_create() {
        assert!(is_pr_create("gh pr create --title x --assignee @me"));
        assert!(is_pr_create("cd repo && gh  pr \\\n  create --fill"));
        assert!(is_pr_create("url=$(gh pr create --fill)"));
        assert!(is_pr_create(
            "S=/tmp/x\ngit push -u origin fix\ngh pr create --body-file \"$S/body.md\""
        ));
        assert!(is_pr_create("GH_TOKEN=abc timeout 60 gh pr create --fill"));
        assert!(is_pr_create("git push && gh pr create --fill | tail -1"));
        assert!(is_pr_create("if gh pr create --fill; then echo ok; fi"));
        assert!(!is_pr_create("gh pr view 12"));
        assert!(!is_pr_create("gh pr list"));
    }

    #[test]
    fn ignores_gh_pr_create_as_text() {
        assert!(!is_pr_create("echo \"run gh pr create later\""));
        assert!(!is_pr_create("grep -rn 'gh pr create' ~/.claude"));
        assert!(!is_pr_create(
            "git commit -m \"docs: explain gh pr create hook\""
        ));
        assert!(!is_pr_create(
            "cat > README.md <<'EOF'\nIf the command ran `gh pr create`, it tags the pane.\nEOF"
        ));
        assert!(!is_pr_create(
            "python3 - <<'EOF'\nprint('gh pr create')\nEOF"
        ));
    }

    #[test]
    fn finds_last_pr_url_in_hook_json() {
        // tool_response as Claude Code sends it: JSON with escaped newlines.
        let resp = r#"{"stdout":"Warning: 2 uncommitted changes\nhttps://github.com/AymericFerreira/Zenith/pull/438\n","stderr":"\nCreating pull request for fix into main in AymericFerreira/Zenith\n\n"}"#;
        assert_eq!(
            last_pr_url(resp),
            Some(Pr {
                url: "https://github.com/AymericFerreira/Zenith/pull/438".into(),
                number: 438
            })
        );
    }

    #[test]
    fn existing_pr_message_still_tags() {
        let resp = "a pull request for branch \"fix\" into branch \"main\" already exists:\nhttps://github.com/o/r/pull/12";
        assert_eq!(last_pr_url(resp), Some(pr(12)));
    }

    #[test]
    fn ignores_urls_that_are_not_prs() {
        assert_eq!(
            last_pr_url("see https://github.com/o/r/issues/3 and https://github.com/o/r"),
            None
        );
        assert_eq!(last_pr_url("no url here"), None);
    }

    #[test]
    fn cleans_url_tail() {
        assert_eq!(
            parse_pr_url("https://github.com/o/r/pull/7/files"),
            Some(pr(7))
        );
        assert_eq!(
            parse_pr_url("https://github.com/o/r/pull/7#issuecomment-1"),
            Some(pr(7))
        );
        assert_eq!(parse_pr_url("https://github.com/o/r/pull/x"), None);
    }

    #[test]
    fn pr_host() {
        assert_eq!(pr(1).host(), "github.com");
    }

    #[test]
    fn names_the_pane() {
        assert_eq!(pane_name("Fix camera", &[pr(438)]), "#438 · Fix camera");
        assert_eq!(
            pane_name("Fix camera", &[pr(438), pr(441)]),
            "#438 #441 · Fix camera"
        );
        assert_eq!(pane_name("  ", &[pr(5)]), "#5");
    }

    #[test]
    fn add_skips_duplicates() {
        let mut tag = PaneTag::default();
        assert!(tag.add(pr(1)));
        assert!(!tag.add(pr(1)));
        assert!(tag.add(pr(2)));
        assert_eq!(tag.prs.len(), 2);
    }

    #[test]
    fn finished_states() {
        assert!(is_finished("MERGED\n"));
        assert!(is_finished("CLOSED"));
        assert!(!is_finished("OPEN"));
        assert!(!is_finished(""));
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("cockpit-pr-test-{}", std::process::id()));
        let path = tag_path(&dir, "a b", 64);
        assert!(path.ends_with("612062__64.json"));
        assert_ne!(path, tag_path(&dir, "a_b", 64));
        create_private_dir(&dir).unwrap();
        let mut tag = PaneTag {
            session: "a b".into(),
            pane: 64,
            base: "t".into(),
            ..Default::default()
        };
        tag.add(pr(3));
        tag.applied = tag.name();
        save(&path, &tag).unwrap();
        assert_eq!(load(&path), Some(tag));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&path), 0o600);
        }
        // Two locks in a row work: the first is released when dropped.
        drop(Lock::acquire(&dir).unwrap());
        drop(Lock::acquire(&dir).unwrap());
        let _ = fs::remove_dir_all(dir);
    }
}
