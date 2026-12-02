//! Closing a pane from `cockpit-tree` with `x`.
//!
//! Closing a pane kills the agent in it, so the tree asks first, and checks
//! again right before it closes. The zellij calls live in `src/bin/tree.rs`.

use crate::tree::{Closes, Pane, Row};

/// A pane `x` is about to close, as it was when you pressed `x`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closing {
    pub session: String,
    pub pane: u32,
    pub title: String,
    pub tab: String,
    pub app: String,
    pub closes: Closes,
}

/// Titles are cut to this in the question, so `y/n` stays in view.
const TITLE_CHARS: usize = 40;

impl Closing {
    pub fn of(pane: &Pane) -> Closing {
        Closing {
            session: pane.session.clone(),
            pane: pane.id,
            title: pane.title.clone(),
            tab: pane.tab.clone(),
            app: pane.app.clone(),
            closes: pane.closes,
        }
    }

    /// "\"API future-proofing\"", or "pane 12" for a pane without a title.
    /// Only printable text: titles come from the programs in the panes.
    pub fn name(&self) -> String {
        let title = crate::preview::printable(&self.title);
        let title = title.trim();
        if title.is_empty() {
            return format!("pane {}", self.pane);
        }
        let cut: String = title.chars().take(TITLE_CHARS).collect();
        if cut.chars().count() < title.chars().count() {
            format!("\"{}…\"", cut.trim_end())
        } else {
            format!("\"{cut}\"")
        }
    }

    /// The question the footer asks. `many_sessions` names the session too.
    pub fn question(&self, many_sessions: bool) -> String {
        let tab = crate::preview::printable(&self.tab);
        let place = if many_sessions {
            format!("tab {tab} of session {}", self.session)
        } else {
            format!("tab {tab}")
        };
        let name = self.name();
        let app = crate::preview::printable(&self.app);
        match self.closes {
            Closes::Pane => format!("close {name} in {place} and stop its {app}? y/n"),
            Closes::Tab { floating: 0 } => format!(
                "close {name} and stop its {app}? It is the last pane of {place}, so the tab closes too. y/n"
            ),
            Closes::Tab { floating } => format!(
                "close {name} and stop its {app}? It is the last pane of {place}, so the tab closes too, with {floating} floating {}. y/n",
                if floating == 1 { "pane" } else { "panes" }
            ),
            Closes::Session => format!(
                "close {name} and stop its {app}? It is the last pane of session {}, so the session ends. y/n",
                self.session
            ),
        }
    }

    /// Whether the agent panes read again right before closing, `now`, still
    /// hold this pane as you saw it. A pane that closed gives its id to no
    /// other pane in the same session, but its title, tab or neighbours can
    /// change, and then the question you said yes to is out of date.
    pub fn check(&self, now: &[Pane]) -> Result<(), String> {
        let Some(pane) = now
            .iter()
            .find(|p| p.session == self.session && p.id == self.pane)
        else {
            return Err(format!(
                "not closed: {} is gone, or its agent quit",
                self.name()
            ));
        };
        let seen = Closing::of(pane);
        if seen.title != self.title || seen.tab != self.tab {
            return Err(format!(
                "not closed: the pane is now {} in tab {}, look again",
                seen.name(),
                crate::preview::printable(&seen.tab)
            ));
        }
        if seen.closes != self.closes {
            return Err(format!(
                "not closed: the panes around {} changed, press x again",
                self.name()
            ));
        }
        Ok(())
    }

    /// What the footer says once the pane is gone.
    pub fn closed(&self) -> String {
        let tab = crate::preview::printable(&self.tab);
        match self.closes {
            Closes::Pane => format!("closed {}", self.name()),
            Closes::Tab { .. } => format!("closed {} and its tab {tab}", self.name()),
            Closes::Session => format!("closed {} and its session {}", self.name(), self.session),
        }
    }
}

/// Whether the pane `pane` of `session` is the one the tree runs in, from
/// the tree's `ZELLIJ_SESSION_NAME` and `ZELLIJ_PANE_ID`.
pub fn own_pane(
    session: &str,
    pane: u32,
    here_session: Option<&str>,
    here_pane: Option<&str>,
) -> bool {
    here_session == Some(session) && here_pane.and_then(|p| p.trim().parse().ok()) == Some(pane)
}

/// The row to select once the pane of row `at` closed: the nearest pane
/// below it, or above it at the bottom. It is the pane's own row, never one
/// of its PR rows. The closed pane's PR rows are skipped: they go with it.
pub fn neighbour(rows: &[Row], at: usize) -> Option<usize> {
    let pane = |i: usize| {
        rows.get(i)
            .and_then(|r| r.target.as_ref())
            .map(|t| (&t.session, t.pane))
    };
    let gone = pane(at);
    let other = |i: &usize| pane(*i).is_some_and(|p| Some(p) != gone);
    if let Some(below) = (at + 1..rows.len()).find(other) {
        return Some(below);
    }
    let above = (0..at.min(rows.len())).rev().find(other)?;
    // Up to the first row of that pane.
    let first = (0..above)
        .rev()
        .take_while(|&i| pane(i).is_none() || pane(i) == pane(above))
        .filter(|&i| pane(i) == pane(above))
        .last();
    Some(first.unwrap_or(above))
}

/// Whether `list`, from `list-panes --json`, still has the terminal pane `id`.
pub fn has_pane(list: &serde_json::Value, id: u32) -> bool {
    list.as_array()
        .into_iter()
        .flatten()
        .any(|p| p["is_plugin"].as_bool() != Some(true) && p["id"].as_u64() == Some(u64::from(id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const NOW: u64 = 1_796_166_433_558;

    fn pane(id: u32, tab: u64, title: &str) -> Value {
        json!({
            "id": id, "is_plugin": false, "exited": false, "is_selectable": true,
            "is_floating": false, "is_suppressed": false,
            "title": title, "tab_id": tab, "tab_name": format!("tab{tab}"),
            "pane_cwd": "/w/a", "pane_command": "claude",
            "attention": {"status": "Idle"}, "program_status": []
        })
    }

    fn read(list: &Value) -> Vec<Pane> {
        crate::tree::panes("s", list, &[], NOW)
    }

    fn closing(list: &Value, id: u32) -> Closing {
        Closing::of(read(list).iter().find(|p| p.id == id).unwrap())
    }

    /// A tab bar, a hidden background plugin, and a plain shell.
    fn chrome(tab: u64) -> Vec<Value> {
        vec![
            json!({"id": 100 + tab, "is_plugin": true, "is_selectable": false, "tab_id": tab}),
            json!({"id": 200 + tab, "is_plugin": true, "is_selectable": true,
                   "is_suppressed": true, "tab_id": tab}),
        ]
    }

    #[test]
    fn knows_when_the_tab_or_session_closes_too() {
        let mut list = vec![pane(1, 0, "a"), pane(2, 0, "b"), pane(3, 1, "c")];
        list.extend(chrome(0));
        list.extend(chrome(1));
        let list = Value::Array(list);
        assert_eq!(closing(&list, 1).closes, Closes::Pane);
        assert_eq!(closing(&list, 3).closes, Closes::Tab { floating: 0 });

        // A plain shell keeps the tab open too.
        let shell = json!({"id": 4, "is_plugin": false, "is_selectable": true,
                           "is_floating": false, "tab_id": 1, "pane_command": "zsh"});
        let mut with_shell = list.clone();
        with_shell.as_array_mut().unwrap().push(shell);
        assert_eq!(closing(&with_shell, 3).closes, Closes::Pane);

        // A floating pane does not, and closes with it.
        let mut floating = pane(5, 1, "float");
        floating["is_floating"] = json!(true);
        let mut with_float = list.clone();
        with_float.as_array_mut().unwrap().push(floating);
        assert_eq!(closing(&with_float, 3).closes, Closes::Tab { floating: 1 });
        // Closing the floating one never closes the tab.
        assert_eq!(closing(&with_float, 5).closes, Closes::Pane);

        let alone = Value::Array([vec![pane(1, 0, "a")], chrome(0)].concat());
        assert_eq!(closing(&alone, 1).closes, Closes::Session);
    }

    #[test]
    fn without_tab_ids_the_tab_stays() {
        let mut p = pane(1, 0, "a");
        p.as_object_mut().unwrap().remove("tab_id");
        assert_eq!(closing(&json!([p]), 1).closes, Closes::Pane);
    }

    #[test]
    fn asks_a_clear_question() {
        let list = json!([
            pane(1, 0, "API future-proofing"),
            pane(2, 0, "b"),
            pane(3, 1, "c")
        ]);
        let c = closing(&list, 1);
        assert_eq!(
            c.question(false),
            "close \"API future-proofing\" in tab tab0 and stop its claude? y/n"
        );
        assert_eq!(
            c.question(true),
            "close \"API future-proofing\" in tab tab0 of session s and stop its claude? y/n"
        );
        assert_eq!(
            closing(&list, 3).question(false),
            "close \"c\" and stop its claude? It is the last pane of tab tab1, so the tab closes too. y/n"
        );
        let session = closing(&json!([pane(1, 0, "a")]), 1);
        assert!(
            session
                .question(false)
                .ends_with("so the session ends. y/n")
        );
    }

    #[test]
    fn long_or_hostile_titles_are_cut_and_cleaned() {
        let long = "x".repeat(60);
        let c = closing(&json!([pane(1, 0, &long)]), 1);
        assert_eq!(c.name(), format!("\"{}…\"", "x".repeat(40)));
        let evil = closing(&json!([pane(1, 0, "a\u{1b}]0;b\u{7}")]), 1);
        assert!(!evil.question(false).contains('\u{1b}'));
        let blank = closing(&json!([pane(7, 0, "  ")]), 7);
        assert_eq!(blank.name(), "pane 7");
    }

    #[test]
    fn closes_only_the_pane_you_saw() {
        let list = json!([pane(1, 0, "a"), pane(2, 0, "b"), pane(3, 1, "c")]);
        let c = closing(&list, 1);
        assert_eq!(c.check(&read(&list)), Ok(()));

        let gone = json!([pane(2, 0, "b"), pane(3, 1, "c")]);
        assert!(c.check(&read(&gone)).unwrap_err().contains("is gone"));

        let renamed = json!([pane(1, 0, "other"), pane(2, 0, "b"), pane(3, 1, "c")]);
        assert!(
            c.check(&read(&renamed))
                .unwrap_err()
                .contains("now \"other\"")
        );

        // Its neighbour closed: now the tab would close too, which you did
        // not say yes to.
        let alone = json!([pane(1, 0, "a"), pane(3, 1, "c")]);
        assert!(
            c.check(&read(&alone))
                .unwrap_err()
                .contains("press x again")
        );

        // The same id in another session is another pane.
        let elsewhere = crate::tree::panes("t", &list, &[], NOW);
        assert!(c.check(&elsewhere).is_err());
    }

    #[test]
    fn knows_its_own_pane() {
        assert!(own_pane("s", 3, Some("s"), Some("3")));
        assert!(!own_pane("s", 3, Some("t"), Some("3")));
        assert!(!own_pane("s", 3, Some("s"), Some("4")));
        assert!(!own_pane("s", 3, None, None));
        assert!(!own_pane("s", 3, Some("s"), Some("x")));
    }

    #[test]
    fn after_a_close_the_selection_stays_close_by() {
        let row = |session: &str, pane: u32, url: Option<&str>| Row {
            spans: Vec::new(),
            target: Some(crate::tree::Target {
                session: session.to_owned(),
                pane,
                url: url.map(str::to_owned),
            }),
        };
        let blank = Row {
            spans: Vec::new(),
            target: None,
        };
        let rows = vec![
            blank.clone(),
            row("s", 1, None),
            blank.clone(),
            row("s", 2, None),
            row("s", 2, Some("https://pr")),
            blank.clone(),
            row("t", 2, None),
            blank,
        ];
        // The next pane down, past the closed pane's own PR row.
        assert_eq!(neighbour(&rows, 3), Some(6));
        assert_eq!(neighbour(&rows, 4), Some(6));
        assert_eq!(neighbour(&rows, 1), Some(3));
        // At the bottom, the pane above, on its own row.
        assert_eq!(neighbour(&rows, 6), Some(3));
        assert_eq!(neighbour(&rows[..2], 1), None);
    }

    #[test]
    fn has_pane_skips_plugins() {
        let list = json!([{"id": 3, "is_plugin": true}, {"id": 4, "is_plugin": false}]);
        assert!(!has_pane(&list, 3));
        assert!(has_pane(&list, 4));
    }
}
