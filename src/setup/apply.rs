//! Writing the planned changes: a backup first, then an atomic write.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::{FileChange, LinkChange, read};

/// A free backup name next to `path`: `<name>.cockpit-backup-<stamp>`, with `-2`, `-3`...
/// when it is taken.
/// It does not end in `.kdl`, so zellij never loads a backup as a layout or a theme.
pub fn backup_path(path: &Path, stamp: &str) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut candidate = path.with_file_name(format!("{name}.cockpit-backup-{stamp}"));
    let mut n = 2;
    while candidate.symlink_metadata().is_ok() {
        candidate = path.with_file_name(format!("{name}.cockpit-backup-{stamp}-{n}"));
        n += 1;
    }
    candidate
}

/// Check that the file still holds what the plan read.
pub fn check_unchanged(change: &FileChange) -> Result<(), String> {
    let now =
        read(&change.path).map_err(|e| format!("cannot read {}: {e}", change.path.display()))?;
    if now != change.before {
        return Err(format!(
            "{} changed since cockpit-setup read it. Run cockpit-setup again.",
            change.path.display()
        ));
    }
    Ok(())
}

/// Write one file. An existing file is copied to a backup first, and the path of the
/// backup is returned.
/// The new text goes to a temporary file in the same folder, which then replaces the
/// file in one step, so a crash never leaves half a file.
/// A symbolic link, as dotfile managers make, is followed: its target gets the new text.
pub fn write_file(change: &FileChange, stamp: &str) -> Result<Option<PathBuf>, String> {
    check_unchanged(change)?;
    let real = if change.before.is_some() {
        fs::canonicalize(&change.path)
            .map_err(|e| format!("cannot resolve {}: {e}", change.path.display()))?
    } else {
        change.path.clone()
    };
    let dir = real
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", real.display()))?;
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;

    let backup = if change.before.is_some() {
        let backup = backup_path(&real, stamp);
        fs::copy(&real, &backup).map_err(|e| {
            format!(
                "cannot back up {} to {}: {e}",
                real.display(),
                backup.display()
            )
        })?;
        Some(backup)
    } else {
        None
    };

    let name = real
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.cockpit-setup-{}.tmp", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(change.after.as_bytes())?;
        file.sync_all()?;
        if change.before.is_some() {
            fs::set_permissions(&tmp, fs::metadata(&real)?.permissions())?;
        }
        fs::rename(&tmp, &real)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {e}", real.display()));
    }
    Ok(backup)
}

/// Create one symbolic link, and its folder when needed.
pub fn make_link(change: &LinkChange) -> Result<(), String> {
    if change.link.symlink_metadata().is_ok() {
        return Err(format!(
            "{} appeared since cockpit-setup looked. Run cockpit-setup again.",
            change.link.display()
        ));
    }
    if let Some(dir) = change.link.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::os::unix::fs::symlink(&change.target, &change.link)
        .map_err(|e| format!("cannot create {}: {e}", change.link.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("cockpit-setup-apply-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn backs_up_then_writes_and_keeps_the_mode() {
        let d = dir("write");
        let path = d.join("settings.json");
        fs::write(&path, "{}").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let change = FileChange {
            path: path.clone(),
            before: Some("{}".to_string()),
            after: "{\"a\": 1}\n".to_string(),
            what: vec![],
        };
        let backup = write_file(&change, "20261202-120000").unwrap().unwrap();
        assert_eq!(
            backup,
            d.join("settings.json.cockpit-backup-20261202-120000")
        );
        assert_eq!(fs::read_to_string(&backup).unwrap(), "{}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"a\": 1}\n");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A second backup in the same second gets its own name.
        assert_eq!(
            backup_path(&path, "20261202-120000"),
            d.join("settings.json.cockpit-backup-20261202-120000-2")
        );
        // No temporary file is left.
        let names: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }

    #[test]
    fn refuses_a_file_that_changed_since_the_plan() {
        let d = dir("changed");
        let path = d.join("config.kdl");
        fs::write(&path, "theme \"x\"\n").unwrap();
        let change = FileChange {
            path: path.clone(),
            before: Some(String::new()),
            after: "new".to_string(),
            what: vec![],
        };
        assert!(
            write_file(&change, "s")
                .unwrap_err()
                .contains("changed since")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "theme \"x\"\n");
    }

    #[test]
    fn writes_through_a_symbolic_link() {
        let d = dir("link");
        let real = d.join("dotfiles-config.kdl");
        fs::write(&real, "a\n").unwrap();
        let link = d.join("config.kdl");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let change = FileChange {
            path: link.clone(),
            before: Some("a\n".to_string()),
            after: "b\n".to_string(),
            what: vec![],
        };
        let backup = write_file(&change, "s").unwrap().unwrap();
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "b\n");
        assert_eq!(backup, d.join("dotfiles-config.kdl.cockpit-backup-s"));
    }

    #[test]
    fn creates_new_files_and_links_with_their_folders() {
        let d = dir("new");
        let change = FileChange {
            path: d.join("a/b/cockpit.kdl"),
            before: None,
            after: "x\n".to_string(),
            what: vec![],
        };
        assert_eq!(write_file(&change, "s").unwrap(), None);
        assert_eq!(
            fs::read_to_string(d.join("a/b/cockpit.kdl")).unwrap(),
            "x\n"
        );
        let link = LinkChange {
            link: d.join("bin/cockpit-tree"),
            target: d.join("a/b/cockpit.kdl"),
        };
        make_link(&link).unwrap();
        assert_eq!(
            fs::read_link(d.join("bin/cockpit-tree")).unwrap(),
            link.target
        );
        assert!(make_link(&link).is_err());
    }
}
