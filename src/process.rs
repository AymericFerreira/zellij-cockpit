//! Run a program with a timeout. Shared by the native binaries.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Run `program` and return its stdout. Fails with a message when it cannot
/// start, exits non-zero, or runs past `timeout`: then its whole process group
/// is killed, so nothing it started is left behind.
///
/// The timeout also covers reading the output. A program can exit and leave
/// a child that keeps its output open (`xdg-open` leaves the browser): the
/// pipe then never closes, and waiting for it would never end.
pub fn run(program: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut command = Command::new(program);
    command.args(args);
    run_command(command, None, timeout)
}

/// Like `run`, for a `Command` the caller set up, for example with its own
/// environment. With `input`, the program reads it on stdin, then end of file.
/// Without, stdin is empty.
pub fn run_command(
    mut command: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<String, String> {
    let what = std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|a| a.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Its own process group, so a timeout also kills what it started.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return Err(format!(
                "{what}: cannot start: {}",
                start_error(&command, &e)
            ));
        }
    };
    // Write on a thread: a program that never reads would block a large write.
    // Dropping the pipe closes stdin. A program that exits without reading
    // makes the write fail, which is fine.
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    // Read both pipes on threads, so a chatty command cannot fill a pipe and block.
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(format!("{what}: no output pipes"));
    };
    let read_all = |mut pipe: Box<dyn Read + Send>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = pipe.read_to_string(&mut s);
            let _ = tx.send(s);
        });
        rx
    };
    let out = read_all(Box::new(stdout));
    let err = read_all(Box::new(stderr));
    let kill_group = |pid: u32| {
        #[cfg(unix)]
        // SAFETY: plain syscall. The child leads its own group, so -pid is that
        // group, which lives on while anything it started is still running.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    };

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                kill_group(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{what}: no answer after {}s, killed",
                    timeout.as_secs()
                ));
            }
            Err(e) => return Err(format!("{what}: {e}")),
        }
    };
    let left = |deadline: Instant| deadline.saturating_duration_since(Instant::now());
    let (Ok(stdout), Ok(stderr)) = (
        out.recv_timeout(left(deadline)),
        err.recv_timeout(left(deadline)),
    ) else {
        kill_group(child.id());
        return Err(format!(
            "{what}: exited, but something it started kept its output open, killed"
        ));
    };
    if !status.success() {
        let why = stderr.trim();
        // A program can fail without a word. The status still says how.
        if why.is_empty() {
            return Err(format!("{what}: failed with {status}"));
        }
        return Err(format!("{what}: {why}"));
    }
    Ok(stdout)
}

/// Why `command` could not start, in plain words. A program that is not
/// found says so, and says where it was looked for.
fn start_error(command: &Command, e: &std::io::Error) -> String {
    let program = command.get_program().to_string_lossy();
    match e.kind() {
        std::io::ErrorKind::NotFound if !program.contains('/') => {
            format!("{program} not found on PATH")
        }
        std::io::ErrorKind::NotFound => format!("{program} not found"),
        _ => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_stdout() {
        assert_eq!(
            run("sh", &["-c", "echo hi"], Duration::from_secs(5)).unwrap(),
            "hi\n"
        );
    }

    #[test]
    fn reports_a_failure_with_its_stderr() {
        let err = run(
            "sh",
            &["-c", "echo oops >&2; exit 3"],
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(err.ends_with(": oops"), "{err}");
    }

    #[test]
    fn a_silent_failure_gives_its_exit_status() {
        let err = run("sh", &["-c", "exit 3"], Duration::from_secs(5)).unwrap_err();
        assert!(err.ends_with(": failed with exit status: 3"), "{err}");
    }

    #[test]
    fn a_program_not_on_path_says_so() {
        let err = run(
            "zellij-cockpit-no-such-program",
            &["list-sessions"],
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(
            err,
            "zellij-cockpit-no-such-program list-sessions: cannot start: \
             zellij-cockpit-no-such-program not found on PATH"
        );
        let err = run("/no/such/dir/prog", &[], Duration::from_secs(5)).unwrap_err();
        assert!(
            err.ends_with("cannot start: /no/such/dir/prog not found"),
            "{err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_is_not_executable_says_permission_denied() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("zc-process-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("prog");
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = run(path.to_str().unwrap(), &[], Duration::from_secs(5)).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(err.contains("cannot start: Permission denied"), "{err}");
    }

    #[test]
    fn a_child_that_keeps_the_output_open_cannot_hang_it() {
        // `sh` exits at once, but the `sleep` it leaves behind holds stdout,
        // like a browser started by `xdg-open`.
        let started = Instant::now();
        let result = run(
            "sh",
            &["-c", "sleep 30 & echo started"],
            Duration::from_secs(1),
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "waited {:?}",
            started.elapsed()
        );
        assert!(result.is_err(), "{result:?}");
    }

    #[test]
    fn passes_input_on_stdin_then_closes_it() {
        let mut command = Command::new("sh");
        command.args(["-c", "cat; echo end"]);
        let out = run_command(command, Some(b"hello\n".to_vec()), Duration::from_secs(5));
        assert_eq!(out.unwrap(), "hello\nend\n");
    }

    #[test]
    fn a_program_that_ignores_its_input_still_succeeds() {
        // A large input the program never reads must not block the write.
        let command = Command::new("true");
        let out = run_command(command, Some(vec![b'x'; 1 << 20]), Duration::from_secs(5));
        assert_eq!(out.unwrap(), "");
    }

    #[test]
    fn a_slow_command_is_killed() {
        let started = Instant::now();
        let err = run("sleep", &["30"], Duration::from_millis(300)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(err.contains("killed"), "{err}");
    }
}
