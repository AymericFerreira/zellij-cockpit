//! The map page of a PR, for the `m` key of `cockpit-tree`.
//!
//! You may run a local tool that draws a picture of a PR. `map_url` in
//! `config.kdl` says where its page is, with the PR filled in, for example
//! `http://localhost:8080/map/{repo}/{number}`. `map_repos` can limit it to
//! the repos that have a map.
//!
//! cockpit never fetches that page: it only hands the link to the browser,
//! as `o` does with the PR. A GET on such a tool may change its state.

use std::path::{Path, PathBuf};

/// The `map_url` and `map_repos` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    template: String,
    /// `owner/name` of each repo with a map, in lower case. Empty: all repos.
    repos: Vec<String>,
}

/// The settings file: `config.kdl` in `pr::config_dir`.
pub fn config_file() -> Option<PathBuf> {
    Some(crate::pr::config_dir()?.join("config.kdl"))
}

/// Read the map settings from the file at `path`. Ok(None): no file, or no
/// `map_url` in it.
pub fn load(path: &Path) -> Result<Option<Map>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Map::parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

impl Map {
    /// Read the map settings from the text of `config.kdl`:
    ///
    /// ```kdl
    /// map_url "http://localhost:8080/map/{owner}/{repo}/{number}"
    /// map_repos "acme/widgets" "acme/gears"
    /// ```
    pub fn parse(text: &str) -> Result<Option<Map>, String> {
        let doc: kdl::KdlDocument = text.parse().map_err(|e: kdl::KdlError| {
            let why = e.to_string();
            format!("not valid KDL: {}", why.lines().next().unwrap_or(""))
        })?;
        let mut template = None;
        let mut repos = Vec::new();
        for node in doc.nodes() {
            let key = node.name().value();
            if node.children().is_some() {
                return Err(format!("{key} takes no {{ }} block"));
            }
            let values = node
                .entries()
                .iter()
                .map(|e| match (e.name(), e.value().as_string()) {
                    (None, Some(text)) => Ok(text),
                    _ => Err(format!("{key} takes only text in quotes")),
                })
                .collect::<Result<Vec<&str>, String>>()?;
            match key {
                "map_url" => {
                    let [url] = values[..] else {
                        return Err("map_url takes one link".to_owned());
                    };
                    if template.replace(url.to_owned()).is_some() {
                        return Err("map_url is set twice".to_owned());
                    }
                }
                "map_repos" => {
                    if values.is_empty() {
                        return Err("map_repos takes one or more owner/name".to_owned());
                    }
                    for repo in values {
                        let parts: Vec<&str> = repo.split('/').collect();
                        if parts.len() != 2 || parts.iter().any(|p| p.is_empty()) {
                            return Err(format!("map_repos takes owner/name, not {repo:?}"));
                        }
                        repos.push(repo.to_lowercase());
                    }
                }
                other => return Err(format!("unknown key {other}")),
            }
        }
        let Some(template) = template else {
            if repos.is_empty() {
                return Ok(None);
            }
            return Err("map_repos needs map_url".to_owned());
        };
        // Try it on a made-up PR, so a wrong link shows at start, not on `m`.
        let sample = fill(&template, |key| value(key, "owner", "repo", 1, "https://x"))?;
        if !plain_link(&sample) {
            return Err("map_url must be a plain http or https link".to_owned());
        }
        Ok(Some(Map { template, repos }))
    }

    /// The map page of the PR at `pr_url`. Each value is encoded, so a
    /// crafted owner or repo name cannot change the link's shape.
    pub fn url(&self, pr_url: &str) -> Result<String, String> {
        let pr = crate::pr::parse_pr_url(pr_url).ok_or("this is not a link to a PR")?;
        // `parse_pr_url` gives back `https://<host>/<owner>/<repo>/pull/<n>`.
        let mut parts = pr.url.trim_start_matches("https://").split('/');
        let host = parts.next().unwrap_or_default();
        let owner = parts.next().unwrap_or_default();
        let repo = parts.next().unwrap_or_default();
        if [owner, repo].iter().any(|p| matches!(*p, "." | "..")) {
            return Err("this PR link has no real repo name".to_owned());
        }
        let name = format!("{owner}/{repo}");
        // `map_repos` names GitHub repos: the same name on another host is
        // another repo.
        let listed =
            host.eq_ignore_ascii_case("github.com") && self.repos.contains(&name.to_lowercase());
        if !self.repos.is_empty() && !listed {
            return Err(format!("no map for {}", crate::preview::printable(&name)));
        }
        let url = fill(&self.template, |key| {
            value(key, owner, repo, pr.number, &pr.url)
        })?;
        if !plain_link(&url) {
            return Err("the map link is not a plain http or https link".to_owned());
        }
        Ok(url)
    }
}

/// `url` is an http or https link with a host, and a port of digits if it
/// has one. Only printable ASCII, without quotes: the link goes to the shell
/// of `ssh <ip> open <url>`, in single quotes, and to the browser. Unlike
/// `link::safe_url`, a `;` is fine: the map link never goes in an OSC 8
/// sequence, where zellij would cut it there.
fn plain_link(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let bytes_ok = url
        .bytes()
        .all(|b| matches!(b, 0x21..=0x7e) && !b"'\"`".contains(&b));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // `[::1]:8080`: the port comes after the `]` of an IPv6 address.
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((addr, tail)) => (addr, tail.strip_prefix(':')),
            None => return false,
        },
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    let port_ok = port.is_none_or(|p| {
        p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n > 0)
    });
    bytes_ok && !host.is_empty() && port_ok
}

/// The text a placeholder stands for, encoded for a URL. None: no such
/// placeholder.
fn value(key: &str, owner: &str, repo: &str, number: u64, url: &str) -> Option<String> {
    match key {
        "owner" => Some(encode(owner)),
        "repo" => Some(encode(repo)),
        "number" => Some(number.to_string()),
        "url" => Some(encode(url)),
        _ => None,
    }
}

/// `template` with each `{key}` swapped for `value(key)`.
fn fill(template: &str, value: impl Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after.find('}').ok_or("map_url has a { without its }")?;
        let key = &after[..end];
        let text =
            value(key).ok_or_else(|| format!("map_url has an unknown placeholder {{{key}}}"))?;
        out.push_str(&text);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// `text` with each byte but `A-Z a-z 0-9 - . _ ~` written as `%XX`.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PR: &str = "https://github.com/acme/widgets/pull/42";

    fn map(text: &str) -> Map {
        Map::parse(text).unwrap().unwrap()
    }

    #[test]
    fn no_map_url_means_no_map() {
        assert_eq!(Map::parse(""), Ok(None));
        assert_eq!(Map::parse("// nothing set\n"), Ok(None));
        let missing = Path::new("/nonexistent/zellij-cockpit/config.kdl");
        assert_eq!(load(missing), Ok(None));
    }

    #[test]
    fn fills_each_placeholder() {
        let m = map(r#"map_url "http://localhost:8080/map/{owner}/{repo}/{number}""#);
        assert_eq!(
            m.url(PR).unwrap(),
            "http://localhost:8080/map/acme/widgets/42"
        );
        // A tail after the number, as a PR link can have, is left out.
        assert_eq!(
            m.url(&format!("{PR}/files")).unwrap(),
            "http://localhost:8080/map/acme/widgets/42"
        );
        let m = map(r#"map_url "http://localhost:9/view?pr={url}&n={number}""#);
        assert_eq!(
            m.url(PR).unwrap(),
            "http://localhost:9/view?pr=https%3A%2F%2Fgithub.com%2Facme%2Fwidgets%2Fpull%2F42&n=42"
        );
    }

    #[test]
    fn encodes_what_a_crafted_name_could_inject() {
        let m = map(r#"map_url "http://localhost:8080/map/{owner}/{repo}/{number}""#);
        // A quote for the shell of `ssh <ip> open <url>`, a `?`, `#`, `&`,
        // `%` and `/` for the URL: none gets through as it is.
        let url = m.url("https://github.com/a'b/w?x=1&y#z%2e/pull/7").unwrap();
        assert_eq!(
            url,
            "http://localhost:8080/map/a%27b/w%3Fx%3D1%26y%23z%252e/7"
        );
        // `..` would walk up the path of the tool's page.
        assert!(m.url("https://github.com/acme/../pull/7").is_err());
        assert!(m.url("https://github.com/./widgets/pull/7").is_err());
    }

    #[test]
    fn keeps_a_semicolon_and_checks_the_port() {
        // A `;` is fine in a link for the browser. Only an OSC 8 link on
        // screen cannot hold one, and the map link never goes there.
        let m = map(r#"map_url "http://localhost:8080/map;v=2/{number}""#);
        assert_eq!(m.url(PR).unwrap(), "http://localhost:8080/map;v=2/42");
        let m = map(r#"map_url "http://[::1]:8080/{number}""#);
        assert_eq!(m.url(PR).unwrap(), "http://[::1]:8080/42");
        let wrong = |text: &str| Map::parse(text).unwrap_err();
        let plain = "map_url must be a plain http or https link";
        assert_eq!(wrong(r#"map_url "http://localhost:bad/{number}""#), plain);
        assert_eq!(wrong(r#"map_url "http://localhost:/{number}""#), plain);
        assert_eq!(
            wrong(r#"map_url "http://localhost:123456/{number}""#),
            plain
        );
        assert_eq!(wrong(r#"map_url "http://[::1]:x/{number}""#), plain);
        assert_eq!(wrong(r#"map_url "http://localhost:+80/{number}""#), plain);
        // Quotes stay out, for the shell of `ssh <ip> open <url>`.
        assert_eq!(wrong(r#"map_url "http://localhost/'{number}""#), plain);
        assert_eq!(wrong(r#"map_url "http://localhost/\"{number}""#), plain);
        assert_eq!(wrong(r#"map_url "http://localhost/`{number}""#), plain);
    }

    #[test]
    fn needs_a_pr_link() {
        let m = map(r#"map_url "http://localhost:8080/map/{repo}/{number}""#);
        assert!(m.url("https://github.com/acme/widgets").is_err());
        assert!(m.url("https://github.com/acme/widgets/issues/4").is_err());
        assert!(m.url("http://github.com/acme/widgets/pull/4").is_err());
    }

    #[test]
    fn map_repos_limits_the_repos() {
        let m = map("map_url \"http://localhost:8080/map/{repo}/{number}\"\n\
             map_repos \"acme/widgets\" \"Acme/Gears\"\n\
             map_repos \"other/tool\"\n");
        assert_eq!(m.url(PR).unwrap(), "http://localhost:8080/map/widgets/42");
        // GitHub names do not care about case.
        assert!(m.url("https://github.com/ACME/gears/pull/1").is_ok());
        assert!(m.url("https://github.com/other/tool/pull/1").is_ok());
        assert_eq!(
            m.url("https://github.com/acme/bolts/pull/1"),
            Err("no map for acme/bolts".to_owned())
        );
        // The same name on another host is another repo.
        assert_eq!(
            m.url("https://git.example.com/acme/widgets/pull/1"),
            Err("no map for acme/widgets".to_owned())
        );
        // Without `map_repos`, any host works.
        let any = map(r#"map_url "http://localhost:8080/map/{repo}/{number}""#);
        assert!(
            any.url("https://git.example.com/acme/widgets/pull/1")
                .is_ok()
        );
    }

    #[test]
    fn says_what_is_wrong_in_the_settings() {
        let wrong = |text: &str| Map::parse(text).unwrap_err();
        let one = "map_url takes one link";
        assert_eq!(wrong("map_url"), one);
        assert_eq!(wrong(r#"map_url "a" "b""#), one);
        assert_eq!(wrong("map_url 8080"), "map_url takes only text in quotes");
        assert_eq!(
            wrong(r#"map_url link="http://host/{number}""#),
            "map_url takes only text in quotes"
        );
        let plain = "map_url must be a plain http or https link";
        assert_eq!(wrong(r#"map_url "ftp://host/{number}""#), plain);
        assert_eq!(wrong(r#"map_url "javascript:alert(1)""#), plain);
        assert_eq!(wrong(r#"map_url "http://host/a b""#), plain);
        assert_eq!(wrong(r#"map_url "http:///{number}""#), plain);
        assert_eq!(
            wrong(r#"map_url "http://host/{nmber}""#),
            "map_url has an unknown placeholder {nmber}"
        );
        assert_eq!(
            wrong(r#"map_url "http://host/{number""#),
            "map_url has a { without its }"
        );
        let twice = "map_url \"http://a/{number}\"\nmap_url \"http://b/{number}\"";
        assert_eq!(wrong(twice), "map_url is set twice");
        assert_eq!(
            wrong(r#"map_repos "acme/widgets""#),
            "map_repos needs map_url"
        );
        let url = r#"map_url "http://host/{number}""#;
        assert_eq!(
            wrong(&format!("{url}\nmap_repos")),
            "map_repos takes one or more owner/name"
        );
        assert_eq!(
            wrong(&format!("{url}\nmap_repos \"widgets\"")),
            r#"map_repos takes owner/name, not "widgets""#
        );
        assert_eq!(
            wrong(&format!("{url}\nmap_repos \"a/b/c\"")),
            r#"map_repos takes owner/name, not "a/b/c""#
        );
        assert_eq!(
            wrong(&format!("{url}\nmap_repos \"acme/\"")),
            r#"map_repos takes owner/name, not "acme/""#
        );
        assert_eq!(
            wrong(&format!("{url}\nmap-url \"x\"")),
            "unknown key map-url"
        );
        assert_eq!(
            wrong("map_url \"unclosed"),
            "not valid KDL: Expected valid node entry."
        );
        assert_eq!(
            wrong("map_url \"http://x/{number}\" { map_repos \"a/b\"; }"),
            "map_url takes no { } block"
        );
        assert_eq!(
            wrong(&format!("{url}\nmap_repos \"a/b\" {{ }}")),
            "map_repos takes no { } block"
        );
    }
}
