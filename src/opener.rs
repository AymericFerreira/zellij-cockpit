//! Where `cockpit-tree` opens a link: on this computer, or on the Mac you are
//! attached from over SSH.
//!
//! cockpit-tree runs where zellij runs. When you sit at a Mac and reach zellij
//! over SSH, a browser opened here is of no use to you. So it looks at the
//! terminals attached to its zellij session:
//! - It finds the session's zellij server among its own parent processes:
//!   zellij starts every pane, and the server's command names its socket.
//! - `ss` lists the client processes connected to that socket. This follows
//!   a client that switched sessions, where its command line would not.
//! - A client started from SSH has `SSH_CONNECTION` in its environment, which
//!   names the computer it came from.
//!
//! When every attached client came over SSH from the same computer, the link
//! opens there, with `ssh <ip> open <url>`. In every other case it opens here:
//! nothing tells which of several clients pressed the key.

use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

/// Where to open a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opener {
    /// On this computer.
    Here,
    /// On the computer at this address, reached with SSH.
    Ssh(IpAddr),
}

/// Where to open a link, from the clients attached to this zellij session.
/// Here when cockpit-tree runs outside zellij, or anything cannot be read.
pub fn find() -> Opener {
    let Some(socket) = server_socket(std::process::id()) else {
        return Opener::Here;
    };
    let Ok(ss) = crate::process::run("ss", &["-xpn"], Duration::from_secs(3)) else {
        return Opener::Here;
    };
    let clients: Vec<Option<IpAddr>> = client_pids(&ss, &socket)
        .into_iter()
        .map(|pid| {
            std::fs::read(format!("/proc/{pid}/environ"))
                .ok()
                .and_then(|env| ssh_origin(&env))
        })
        .collect();
    choose(&clients)
}

/// The socket of the zellij server among the parents of process `pid`.
fn server_socket(pid: u32) -> Option<String> {
    let mut pid = pid;
    // A pane's program is a few levels under the server at most.
    for _ in 0..16 {
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        if let Some(socket) = socket_in(&cmdline) {
            return Some(socket);
        }
        pid = parent(pid)?;
    }
    None
}

/// The socket path in a zellij server's command line
/// (`zellij --server <socket>`, NUL-separated).
fn socket_in(cmdline: &[u8]) -> Option<String> {
    let args: Vec<&[u8]> = cmdline.split(|&b| b == 0).collect();
    let program = Path::new(std::str::from_utf8(args.first()?).ok()?);
    if program.file_name()? != "zellij" {
        return None;
    }
    let at = args.iter().position(|a| *a == b"--server")?;
    let socket = std::str::from_utf8(args.get(at + 1)?).ok()?;
    (!socket.is_empty()).then(|| socket.to_owned())
}

/// The parent of process `pid`, from `/proc/<pid>/stat`.
fn parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // "pid (name) state ppid ...": the name can hold spaces and `)`.
    let after_name = &stat[stat.rfind(')')? + 1..];
    let ppid: u32 = after_name.split_whitespace().nth(1)?.parse().ok()?;
    (ppid > 1).then_some(ppid)
}

/// The processes connected to the server at `socket`, from `ss -xpn`.
///
/// Each connection shows twice: the server's end, with the socket path as its
/// local address and the client end's inode as its peer, and the client's end,
/// with that inode as its local port and the processes that hold it.
fn client_pids(ss: &str, socket: &str) -> Vec<u32> {
    let rows: Vec<Vec<&str>> = ss
        .lines()
        .map(|l| l.split_whitespace().collect())
        .filter(|f: &Vec<&str>| f.len() >= 8 && f[0] == "u_str")
        .collect();
    // Netid State Recv-Q Send-Q Local Port Peer Port Process
    let peers: Vec<&str> = rows
        .iter()
        .filter(|f| f[4] == socket)
        .map(|f| f[7])
        .collect();
    let mut pids: Vec<u32> = rows
        .iter()
        .filter(|f| f[4] == "*" && peers.contains(&f[5]))
        .flat_map(|f| f[8..].iter().flat_map(|p| pids_in(p)))
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// The pids in `users:(("zellij",pid=12,fd=6),("zellij",pid=12,fd=5))`.
fn pids_in(users: &str) -> Vec<u32> {
    users
        .split("pid=")
        .skip(1)
        .filter_map(|rest| {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        })
        .collect()
}

/// The computer a process came from over SSH: the first field of
/// `SSH_CONNECTION` in its environment (NUL-separated `KEY=value`).
fn ssh_origin(environ: &[u8]) -> Option<IpAddr> {
    let value = environ
        .split(|&b| b == 0)
        .find_map(|kv| kv.strip_prefix(b"SSH_CONNECTION="))?;
    let first = std::str::from_utf8(value).ok()?.split_whitespace().next()?;
    // Parsed, so only an address reaches the ssh command line.
    first.parse().ok()
}

/// Open over SSH only when every client came from the same computer.
fn choose(clients: &[Option<IpAddr>]) -> Opener {
    match clients.first() {
        Some(Some(ip)) if clients.iter().all(|c| *c == Some(*ip)) => Opener::Ssh(*ip),
        _ => Opener::Here,
    }
}

/// `text` as one word for a POSIX shell: in single quotes, each `'` written
/// as `'\''`. `ssh` hands its command to the remote shell as text.
pub fn shell_word(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOCKET: &str = "/run/user/1000/zellij/contract_version_1/69454b658808";

    fn ss() -> String {
        format!(
            "Netid State  Recv-Q Send-Q Local Address:Port  Peer Address:Port Process\n\
             u_str ESTAB 0 0 * 174024496 * 174028825 users:((\"zellij\",pid=2540278,fd=6),(\"zellij\",pid=2540278,fd=5))\n\
             u_str ESTAB 0 0 * 174024497 * 174024498 users:((\"zellij\",pid=2540278,fd=7))\n\
             u_str ESTAB 0 0 {SOCKET} 174028825 * 174024496 users:((\"zellij\",pid=2540341,fd=9))\n\
             u_str ESTAB 0 0 * 500 * 600 users:((\"zellij\",pid=777,fd=6))\n\
             u_str ESTAB 0 0 /run/user/1000/zellij/contract_version_1/other 600 * 500 users:((\"zellij\",pid=888,fd=9))\n\
             u_str ESTAB 0 0 * 900 * 901\n"
        )
    }

    #[test]
    fn finds_the_clients_of_this_server_only() {
        assert_eq!(client_pids(&ss(), SOCKET), vec![2540278]);
        assert_eq!(client_pids(&ss(), "/no/such/socket"), Vec::<u32>::new());
    }

    #[test]
    fn two_clients_on_one_server() {
        let ss = format!(
            "u_str ESTAB 0 0 {SOCKET} 10 * 11 users:((\"zellij\",pid=1,fd=9))\n\
             u_str ESTAB 0 0 {SOCKET} 20 * 21 users:((\"zellij\",pid=1,fd=10))\n\
             u_str ESTAB 0 0 * 11 * 10 users:((\"zellij\",pid=42,fd=6))\n\
             u_str ESTAB 0 0 * 21 * 20 users:((\"zellij\",pid=7,fd=6))\n"
        );
        assert_eq!(client_pids(&ss, SOCKET), vec![7, 42]);
    }

    #[test]
    fn reads_the_socket_of_a_zellij_server() {
        let cmdline = format!("/home/me/.local/bin/zellij\0--server\0{SOCKET}\0");
        assert_eq!(socket_in(cmdline.as_bytes()).as_deref(), Some(SOCKET));
        assert_eq!(socket_in(b"zellij\0attach\0--create\0cockpit\0"), None);
        assert_eq!(socket_in(b"notzellij\0--server\0/x\0"), None);
        assert_eq!(socket_in(b"zellij\0--server\0"), None);
    }

    #[test]
    fn reads_where_an_ssh_client_came_from() {
        let env = b"HOME=/home/me\0SSH_CONNECTION=100.85.200.106 60063 100.85.35.121 22\0SSH_TTY=/dev/pts/17\0";
        assert_eq!(ssh_origin(env), Some("100.85.200.106".parse().unwrap()));
        assert_eq!(
            ssh_origin(b"SSH_CONNECTION=fd00::1 1 fd00::2 22\0"),
            Some("fd00::1".parse().unwrap())
        );
        assert_eq!(ssh_origin(b"HOME=/home/me\0"), None);
        // Anything but an address stays off the ssh command line.
        assert_eq!(ssh_origin(b"SSH_CONNECTION=-oProxyCommand=x 1 2 3\0"), None);
    }

    #[test]
    fn opens_over_ssh_only_when_every_client_came_from_the_same_computer() {
        let mac: IpAddr = "100.85.200.106".parse().unwrap();
        let other: IpAddr = "100.85.1.2".parse().unwrap();
        assert_eq!(choose(&[Some(mac)]), Opener::Ssh(mac));
        assert_eq!(choose(&[Some(mac), Some(mac)]), Opener::Ssh(mac));
        assert_eq!(choose(&[Some(mac), None]), Opener::Here);
        assert_eq!(choose(&[Some(mac), Some(other)]), Opener::Here);
        assert_eq!(choose(&[None]), Opener::Here);
        assert_eq!(choose(&[]), Opener::Here);
    }

    #[test]
    fn a_shell_word_keeps_the_text_as_it_is() {
        assert_eq!(shell_word("https://x/a?b=1&c=2"), "'https://x/a?b=1&c=2'");
        assert_eq!(shell_word("it's $HOME `x`"), r"'it'\''s $HOME `x`'");
    }

    #[test]
    fn a_shell_word_survives_a_real_shell() {
        let text = "https://x/a?b=1&c=$(touch /tmp/no)'`x`'|;\"";
        let out = std::process::Command::new("sh")
            .args(["-c", &format!("printf %s {}", shell_word(text))])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), text);
    }

    #[test]
    fn finds_the_parent_of_this_process() {
        let me = std::process::id();
        assert_eq!(
            parent(me),
            Some(std::os::unix::process::parent_id()).filter(|&p| p > 1)
        );
    }
}
