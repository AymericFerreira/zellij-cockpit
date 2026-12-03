//! Changes to zellij's KDL files.
//!
//! Each change is a text edit: it adds lines, or swaps one node for another, and keeps
//! everything else byte for byte, comments included.
//! The kdl crate finds where to edit. It is the parser zellij uses, at the same major
//! version, so a file it reads is a file zellij reads.
//! After each edit, the new text is parsed again and compared with the change we meant.
//! A wrong edit stops the plan before anything is written.

use kdl::{KdlDocument, KdlNode};

/// The file name of the bar plugin, as layouts name it.
pub const BAR_WASM: &str = "zellij-cockpit.wasm";

const THEME: &str = "\
// Added by cockpit-setup: readable pane titles. The theme is in themes/cockpit.kdl.
theme \"cockpit\"
";

const LAYOUT: &str = "\
// Added by cockpit-setup: the cockpit top bar. The layout is in layouts/cockpit.kdl.
default_layout \"cockpit\"
";

/// The key binding that opens the session tree, as a child of `keybinds`.
const TREE_BIND: &str = r#"// Added by cockpit-setup: Alt t opens cockpit-tree, the session tree.
shared_except "locked" {
    bind "Alt t" {
        Run "sh" "-c" "exec \"$HOME/.config/zellij/plugins/cockpit-tree\" --popup" {
            name "cockpit-tree"
            floating true
            close_on_exit true
            x "5%"
            y "5%"
            width "90%"
            height "90%"
        }
    }
}
"#;

/// The key binding that opens the PR ready to merge, as a child of
/// `keybinds`. One ready PR opens at once; with none or several, the tree
/// shows in the floating pane.
const READY_BIND: &str = r#"// Added by cockpit-setup: Alt r opens the PR that is ready to merge.
shared_except "locked" {
    bind "Alt r" {
        Run "sh" "-c" "exec \"$HOME/.config/zellij/plugins/cockpit-tree\" --open-ready" {
            name "cockpit-tree"
            floating true
            close_on_exit true
            x "5%"
            y "5%"
            width "90%"
            height "90%"
        }
    }
}
"#;

/// A key binding that setup adds.
struct Bind {
    /// The key, as zellij names it: "Alt t".
    key: &'static str,
    /// Text that only our binding of this key holds.
    ours: &'static str,
    /// The block to add to `keybinds`.
    snippet: &'static str,
    /// What the key does: "open cockpit-tree".
    does: &'static str,
    /// What setup says when the key is set up already.
    done: &'static str,
}

const TREE_KEY: Bind = Bind {
    key: "Alt t",
    ours: "cockpit-tree",
    snippet: TREE_BIND,
    does: "open cockpit-tree",
    done: "Alt t opens cockpit-tree",
};

const READY_KEY: Bind = Bind {
    key: "Alt r",
    ours: "--open-ready",
    snippet: READY_BIND,
    does: "open the PR ready to merge",
    done: "Alt r opens the PR ready to merge",
};

/// The result of one step on the config.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Already set up. The text says what is there.
    Done(String),
    /// The new text of the file, and what changed.
    Changed(String, String),
    /// Left alone on purpose. The text says why, and what to do by hand.
    Skipped(String),
}

/// What the plan does with the config file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigPlan {
    /// The new text. Equal to the old one when nothing changes.
    pub text: String,
    pub changes: Vec<String>,
    pub done: Vec<String>,
    pub notes: Vec<String>,
}

/// What `default_layout` names, when it is not "cockpit".
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OtherLayout {
    /// A layout file that already has the cockpit bar.
    HasBar,
    /// A layout file without the bar.
    NoBar,
    /// zellij's built-in "default" layout: the cockpit layout replaces it.
    BuiltIn,
    /// A built-in layout other than "default", a missing file, or a file we cannot read.
    Unknown,
}

/// Parse a zellij KDL file.
/// Errors when the text is not valid KDL, or when the parser would not write it back
/// the same way: then its positions cannot be trusted for an edit.
pub fn parse(text: &str) -> Result<KdlDocument, String> {
    let doc: KdlDocument = text.parse().map_err(|e: kdl::KdlError| {
        let offset = e.span.offset().min(text.len());
        let before = &text[..offset];
        let line = before.matches('\n').count() + 1;
        let column = before.len() - before.rfind('\n').map_or(0, |i| i + 1) + 1;
        let why = e.help.or(e.label).unwrap_or("syntax error");
        format!("it is not valid KDL: line {line}, column {column}: {why}")
    })?;
    if doc.to_string() != text {
        return Err("the KDL parser does not read it back the same way".to_string());
    }
    Ok(doc)
}

/// The first plain argument of a node, when it is a string: `theme "cockpit"` gives "cockpit".
fn first_string(node: &KdlNode) -> Option<&str> {
    node.entries()
        .iter()
        .find(|e| e.name().is_none())
        .and_then(|e| e.value().as_string())
}

fn top<'a>(doc: &'a KdlDocument, name: &str) -> Vec<(usize, &'a KdlNode)> {
    doc.nodes()
        .iter()
        .enumerate()
        .filter(|(_, n)| n.name().value() == name)
        .collect()
}

/// The value of a top-level string option, such as `layout_dir "/path"`.
pub fn string_option(doc: &KdlDocument, name: &str) -> Option<String> {
    top(doc, name)
        .first()
        .and_then(|(_, n)| first_string(n))
        .map(str::to_string)
}

/// Every node of a document, children included, depth first.
fn walk<'a>(doc: &'a KdlDocument, out: &mut Vec<&'a KdlNode>) {
    for node in doc.nodes() {
        out.push(node);
        if let Some(children) = node.children() {
            walk(children, out);
        }
    }
}

/// Whether a layout file has the cockpit bar: a `plugin` whose location ends with the wasm name.
pub fn has_cockpit_bar(text: &str) -> Result<bool, String> {
    let doc = parse(text)?;
    let mut nodes = Vec::new();
    walk(&doc, &mut nodes);
    Ok(nodes.iter().any(|n| {
        n.name().value() == "plugin"
            && n.get("location")
                .and_then(|e| e.value().as_string())
                .is_some_and(|l| l.ends_with(BAR_WASM))
    }))
}

fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// `snippet` with each line indented, in the file's line ending.
fn lines(snippet: &str, indent: &str, nl: &str) -> String {
    let mut out = String::new();
    for line in snippet.lines() {
        if !line.is_empty() {
            out.push_str(indent);
        }
        out.push_str(line);
        out.push_str(nl);
    }
    out
}

/// Add `snippet` at the end of the file, after a blank line.
fn append(text: &str, snippet: &str) -> String {
    let nl = newline_of(text);
    let mut out = text.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(nl);
    }
    if !out.trim().is_empty() && !out.ends_with(&format!("{nl}{nl}")) {
        out.push_str(nl);
    }
    out.push_str(&lines(snippet, "", nl));
    out
}

fn snippet_nodes(snippet: &str) -> Vec<KdlNode> {
    let doc: KdlDocument = snippet
        .parse()
        .expect("cockpit-setup's own KDL snippets parse");
    doc.nodes().to_vec()
}

/// Check that `new_text` holds exactly the document we meant to make.
fn verify(new_text: &str, mut expected: KdlDocument) -> Result<(), String> {
    let mut got = parse(new_text).map_err(|e| format!("the edited config does not parse: {e}"))?;
    got.clear_fmt_recursive();
    expected.clear_fmt_recursive();
    if got.to_string() == expected.to_string() {
        Ok(())
    } else {
        Err("the edit did not give the expected config. Nothing was written.".to_string())
    }
}

/// `theme "cockpit"`.
pub fn ensure_theme(text: &str, doc: &KdlDocument) -> Result<Step, String> {
    let themes = top(doc, "theme");
    match themes.as_slice() {
        [] => {
            let new = append(text, THEME);
            let mut expected = doc.clone();
            expected.nodes_mut().extend(snippet_nodes(THEME));
            verify(&new, expected)?;
            Ok(Step::Changed(new, "set theme \"cockpit\"".to_string()))
        }
        [(_, node)] => match first_string(node) {
            Some("cockpit") => Ok(Step::Done("theme \"cockpit\" is set".to_string())),
            Some(other) => Ok(Step::Skipped(format!(
                "Your zellij config uses theme \"{other}\". Kept it. \
                 For pane titles in your terminal's colors, change it to theme \"cockpit\"."
            ))),
            None => Ok(Step::Skipped(
                "The theme line of your zellij config has no name. Kept it.".to_string(),
            )),
        },
        _ => Ok(Step::Skipped(
            "Your zellij config has several theme lines. Kept them. \
             Keep one: theme \"cockpit\"."
                .to_string(),
        )),
    }
}

/// Notes about `theme_dark` and `theme_light`: zellij picks them over `theme`
/// when the terminal reports its mode.
pub fn theme_mode_notes(doc: &KdlDocument) -> Vec<String> {
    ["theme_dark", "theme_light"]
        .iter()
        .filter(|name| !top(doc, name).is_empty())
        .map(|name| {
            format!(
                "Your zellij config sets {name}. When the terminal reports its light or dark mode, \
                 zellij uses that instead of theme \"cockpit\". \
                 Remove {name} to always get the cockpit theme."
            )
        })
        .collect()
}

/// `default_layout "cockpit"`. `other` says what a different value names.
pub fn ensure_default_layout(
    text: &str,
    doc: &KdlDocument,
    other: impl Fn(&str) -> OtherLayout,
) -> Result<Step, String> {
    let layouts = top(doc, "default_layout");
    match layouts.as_slice() {
        [] => {
            let new = append(text, LAYOUT);
            let mut expected = doc.clone();
            expected.nodes_mut().extend(snippet_nodes(LAYOUT));
            verify(&new, expected)?;
            Ok(Step::Changed(
                new,
                "set default_layout \"cockpit\"".to_string(),
            ))
        }
        [(index, node)] => {
            let Some(name) = first_string(node) else {
                return Ok(Step::Skipped(
                    "The default_layout line of your zellij config has no name. Kept it."
                        .to_string(),
                ));
            };
            if name == "cockpit" {
                return Ok(Step::Done("default_layout \"cockpit\" is set".to_string()));
            }
            match other(name) {
                OtherLayout::HasBar => Ok(Step::Done(format!(
                    "your default layout \"{name}\" has the cockpit bar"
                ))),
                OtherLayout::BuiltIn => {
                    let line = "default_layout \"cockpit\"";
                    let start = node.span().offset();
                    let end = start + node.span().len();
                    let new = format!("{}{line}{}", &text[..start], &text[end..]);
                    let mut expected = doc.clone();
                    expected.nodes_mut()[*index] = snippet_nodes(line).remove(0);
                    verify(&new, expected)?;
                    Ok(Step::Changed(
                        new,
                        format!("set default_layout \"cockpit\" (it was \"{name}\")"),
                    ))
                }
                OtherLayout::NoBar | OtherLayout::Unknown => Ok(Step::Skipped(format!(
                    "Your zellij config uses default_layout \"{name}\". Kept it. \
                     Either set default_layout \"cockpit\", \
                     or copy the default_tab_template block of layouts/cockpit.kdl into your layout."
                ))),
            }
        }
        _ => Ok(Step::Skipped(
            "Your zellij config has several default_layout lines. Kept them. \
             Keep one: default_layout \"cockpit\"."
                .to_string(),
        )),
    }
}

/// A key as zellij reads it, for comparing: "alt t" for "Alt  t".
fn key(text: &str) -> String {
    text.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Bind Alt t to open cockpit-tree in a floating pane.
pub fn ensure_tree_key(text: &str, doc: &KdlDocument) -> Result<Step, String> {
    ensure_key(text, doc, &TREE_KEY)
}

/// Bind Alt r to open the PR ready to merge, see `cockpit-tree --open-ready`.
pub fn ensure_ready_key(text: &str, doc: &KdlDocument) -> Result<Step, String> {
    ensure_key(text, doc, &READY_KEY)
}

/// Add `bind` to the keybinds, unless its key is bound already.
fn ensure_key(text: &str, doc: &KdlDocument, bind: &Bind) -> Result<Step, String> {
    let Bind {
        key: name,
        ours,
        snippet,
        does,
        done,
    } = *bind;
    let keybinds = top(doc, "keybinds");
    let mut nodes = Vec::new();
    for (_, kb) in &keybinds {
        if let Some(children) = kb.children() {
            walk(children, &mut nodes);
        }
    }
    let wanted = key(name);
    let bound: Vec<&&KdlNode> = nodes
        .iter()
        .filter(|n| {
            n.name().value() == "bind"
                && n.entries()
                    .iter()
                    .filter(|e| e.name().is_none())
                    .filter_map(|e| e.value().as_string())
                    .any(|k| key(k) == wanted)
        })
        .collect();
    if !bound.is_empty() {
        let is_ours = bound.iter().any(|n| n.to_string().contains(ours));
        return Ok(if is_ours {
            Step::Done(done.to_string())
        } else {
            Step::Skipped(format!(
                "{name} is already bound in your zellij config. Kept it. \
                 To {does} with another key, see \"Session tree\" in the README."
            ))
        });
    }

    let bind_doc: KdlDocument = snippet.parse().expect("the key binding snippet parses");
    match keybinds.as_slice() {
        [] => {
            let block = format!("keybinds {{\n{}}}\n", lines(snippet, "    ", "\n"));
            let new = append(text, &block);
            let mut expected = doc.clone();
            let mut node = KdlNode::new("keybinds");
            node.set_children(bind_doc);
            expected.nodes_mut().push(node);
            verify(&new, expected)?;
            Ok(Step::Changed(new, format!("bind {name} to {does}")))
        }
        [(index, node)] => {
            let start = node.span().offset();
            let end = start + node.span().len();
            if !text[start..end].ends_with('}') {
                // `keybinds` with no block: an odd shape, leave it.
                return Ok(Step::Skipped(format!(
                    "The keybinds node of your zellij config has no {{ }} block. Kept it. \
                     See \"Session tree\" in the README to add the {name} key."
                )));
            }
            let brace = end - 1;
            let nl = newline_of(text);
            let line_start = |at: usize| text[..at].rfind('\n').map_or(0, |i| i + 1);
            let base = &text[line_start(start)..start];
            let base = if base.trim().is_empty() { base } else { "" };
            let indent = child_indent(text, node).unwrap_or_else(|| format!("{base}    "));
            let brace_line = line_start(brace);
            let new = if brace_line > start && text[brace_line..brace].trim().is_empty() {
                // The closing brace is on its own line: add the block above it.
                let block = lines(snippet, &indent, nl);
                format!("{}{block}{}", &text[..brace_line], &text[brace_line..])
            } else {
                // `keybinds { ... }` on one line: open it up.
                let block = lines(snippet, &indent, nl);
                format!("{}{nl}{block}{base}{}", &text[..brace], &text[brace..])
            };
            let mut expected = doc.clone();
            expected.nodes_mut()[*index]
                .ensure_children()
                .nodes_mut()
                .extend(bind_doc.nodes().iter().cloned());
            verify(&new, expected)?;
            Ok(Step::Changed(new, format!("bind {name} to {does}")))
        }
        _ => Ok(Step::Skipped(format!(
            "Your zellij config has several keybinds blocks. Kept them. \
             See \"Session tree\" in the README to add the {name} key."
        ))),
    }
}

/// The indent of the first child of `node`, when it starts its own line.
fn child_indent(text: &str, node: &KdlNode) -> Option<String> {
    let first = node.children()?.nodes().first()?;
    let at = first.span().offset();
    let line = &text[text[..at].rfind('\n').map_or(0, |i| i + 1)..at];
    (line.trim().is_empty() && !line.is_empty()).then(|| line.to_string())
}

/// Which config lines to set. A line is not set when the file it needs is missing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wants {
    /// `default_layout "cockpit"`: false when `layouts/cockpit.kdl` is not ours.
    pub layout: bool,
    /// `theme "cockpit"`: false when `themes/cockpit.kdl` cannot be written.
    pub theme: bool,
}

/// Plan every change to the zellij config.
pub fn plan_config(
    text: &str,
    wants: Wants,
    other: impl Fn(&str) -> OtherLayout,
) -> Result<ConfigPlan, String> {
    let mut plan = ConfigPlan {
        text: text.to_string(),
        ..ConfigPlan::default()
    };
    let doc = parse(text)?;
    plan.notes.extend(theme_mode_notes(&doc));
    if let Some(false) = top(&doc, "pane_frames")
        .first()
        .and_then(|(_, n)| n.entries().first())
        .and_then(|e| e.value().as_bool())
    {
        plan.notes.push(
            "Your zellij config sets pane_frames false. PR tags show in pane frames: \
             turn them on to see them (Ctrl p, then z)."
                .to_string(),
        );
    }

    let apply = |plan: &mut ConfigPlan, step: Step| match step {
        Step::Done(what) => plan.done.push(what),
        Step::Changed(new, what) => {
            plan.text = new;
            plan.changes.push(what);
        }
        Step::Skipped(why) => plan.notes.push(why),
    };

    if wants.layout {
        let doc = parse(&plan.text)?;
        let step = ensure_default_layout(&plan.text, &doc, &other)?;
        apply(&mut plan, step);
    }
    if wants.theme {
        let doc = parse(&plan.text)?;
        let step = ensure_theme(&plan.text, &doc)?;
        apply(&mut plan, step);
    }
    let doc = parse(&plan.text)?;
    let step = ensure_tree_key(&plan.text, &doc)?;
    apply(&mut plan, step);
    let doc = parse(&plan.text)?;
    let step = ensure_ready_key(&plan.text, &doc)?;
    apply(&mut plan, step);
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Wants = Wants {
        layout: true,
        theme: true,
    };

    fn plan(text: &str) -> ConfigPlan {
        plan_config(text, ALL, |_| OtherLayout::Unknown).unwrap()
    }

    /// Every line of `old` is in `new`, in the same order.
    fn keeps_lines(old: &str, new: &str) -> bool {
        let mut rest = new.lines();
        old.lines().all(|l| rest.any(|n| n == l))
    }

    #[test]
    fn empty_config_gets_all_four() {
        let p = plan("");
        assert_eq!(
            p.changes,
            [
                "set default_layout \"cockpit\"",
                "set theme \"cockpit\"",
                "bind Alt t to open cockpit-tree",
                "bind Alt r to open the PR ready to merge"
            ]
        );
        assert!(
            p.text
                .starts_with("// Added by cockpit-setup: the cockpit top bar.")
        );
        assert!(p.text.contains("\ndefault_layout \"cockpit\"\n"));
        assert!(p.text.contains("\ntheme \"cockpit\"\n"));
        assert!(
            p.text
                .contains("keybinds {\n    // Added by cockpit-setup: Alt t")
        );
        assert!(
            p.text
                .contains("\n    shared_except \"locked\" {\n        bind \"Alt t\" {\n")
        );
        assert!(p.text.contains(
            "    }\n    // Added by cockpit-setup: Alt r opens the PR that is ready to merge.\n    shared_except \"locked\" {\n        bind \"Alt r\" {\n"
        ), "{}", p.text);
        assert!(p.text.contains("cockpit-tree\\\" --open-ready\" {\n"));
        assert!(p.text.ends_with("}\n"));
        assert!(!p.text.contains("\n\n\n"));
        // It is valid KDL, and running the plan again changes nothing.
        let again = plan(&p.text);
        assert!(again.changes.is_empty(), "{:?}", again.changes);
        assert_eq!(again.text, p.text);
        assert_eq!(again.done.len(), 4);
        assert!(
            again
                .done
                .contains(&"Alt r opens the PR ready to merge".to_string())
        );
    }

    #[test]
    fn an_older_setup_gets_the_ready_key_only() {
        let text = r#"default_layout "cockpit"
theme "cockpit"
keybinds {
    shared_except "locked" {
        bind "Alt t" {
            Run "sh" "-c" "exec \"$HOME/.config/zellij/plugins/cockpit-tree\" --popup" {
                floating true
            }
        }
    }
}
"#;
        let p = plan(text);
        assert_eq!(p.changes, ["bind Alt r to open the PR ready to merge"]);
        assert!(keeps_lines(text, &p.text));
        assert!(p.text.contains("bind \"Alt r\""));
        assert!(plan(&p.text).changes.is_empty());
    }

    #[test]
    fn already_set_up_changes_nothing() {
        let text = r#"default_layout "cockpit"
theme "cockpit"
keybinds {
    shared_except "locked" {
        bind "Alt t" {
            Run "sh" "-c" "exec \"$HOME/.config/zellij/plugins/cockpit-tree\" --popup" {
                floating true
            }
        }
        bind "Alt r" {
            Run "sh" "-c" "exec \"$HOME/.config/zellij/plugins/cockpit-tree\" --open-ready" {
                floating true
            }
        }
    }
}
"#;
        let p = plan(text);
        assert!(p.changes.is_empty());
        assert_eq!(p.text, text);
        assert!(p.notes.is_empty(), "{:?}", p.notes);
    }

    #[test]
    fn comments_and_odd_formatting_are_kept() {
        let text = "// my config\r\n/* block\r\n   comment */\r\nmouse_mode   true // trailing\r\n/-theme \"old\"\r\nkeybinds clear-defaults=true {\r\n\tnormal { bind \"Ctrl a\" { NewTab; }; }\r\n\tlocked {\r\n\t}\r\n}\r\npane_frames false";
        let p = plan(text);
        assert_eq!(p.changes.len(), 4, "{:?}", p.changes);
        assert!(p.text.starts_with(
            "// my config\r\n/* block\r\n   comment */\r\nmouse_mode   true // trailing\r\n/-theme \"old\"\r\n"
        ));
        // The bind goes inside the existing keybinds block, with its tab indent and CRLF.
        assert!(p.text.contains(
            "\t}\r\n\t// Added by cockpit-setup: Alt t opens cockpit-tree, the session tree.\r\n\tshared_except \"locked\" {\r\n\t    bind \"Alt t\" {\r\n"
        ), "{}", p.text);
        assert!(keeps_lines(text, &p.text));
        // A missing final newline gets one before the new lines.
        assert!(
            p.text
                .contains("pane_frames false\r\n\r\n// Added by cockpit-setup")
        );
        assert!(p.notes.iter().any(|n| n.contains("pane_frames false")));
        assert!(plan(&p.text).changes.is_empty());
    }

    #[test]
    fn keybinds_on_one_line_is_opened_up() {
        let text = "keybinds { normal { bind \"Ctrl a\" { NewTab; }; }; }\n";
        let p = plan(text);
        assert!(p.text.starts_with(
            "keybinds { normal { bind \"Ctrl a\" { NewTab; }; }; \n    // Added by cockpit-setup"
        ), "{}", p.text);
        assert!(plan(&p.text).changes.is_empty());
        let empty = plan("keybinds {}\n");
        assert!(
            empty.text.starts_with("keybinds {\n    // Added"),
            "{}",
            empty.text
        );
        assert!(plan(&empty.text).changes.is_empty());
    }

    #[test]
    fn nested_keybinds_use_the_child_indent() {
        let text = "keybinds {\n  normal {\n  }\n}\n";
        let p = plan(text);
        assert!(
            p.text.contains("  }\n  // Added by cockpit-setup: Alt t"),
            "{}",
            p.text
        );
        assert!(
            p.text
                .contains("\n  shared_except \"locked\" {\n      bind"),
            "{}",
            p.text
        );
    }

    #[test]
    fn other_choices_are_kept_with_a_note() {
        let text = "theme \"dracula\"\ntheme_dark \"x\"\ndefault_layout \"compact\"\nkeybinds {\n    normal {\n        bind \"alt  T\" { NewTab; }\n        bind \"Alt r\" { NewPane; }\n    }\n}\n";
        let p = plan(text);
        assert!(p.changes.is_empty(), "{:?}", p.changes);
        assert_eq!(p.text, text);
        let notes = p.notes.join("\n");
        assert!(notes.contains("theme \"dracula\""));
        assert!(notes.contains("theme_dark"));
        assert!(notes.contains("default_layout \"compact\""));
        assert!(notes.contains("Alt t is already bound"));
        assert!(notes.contains(
            "Alt r is already bound in your zellij config. Kept it. \
             To open the PR ready to merge with another key"
        ));
    }

    #[test]
    fn built_in_default_layout_is_replaced_in_place() {
        let text = "default_layout \"default\" // was here\nmouse_mode true\n";
        let p = plan_config(text, ALL, |name| {
            assert_eq!(name, "default");
            OtherLayout::BuiltIn
        })
        .unwrap();
        assert!(
            p.text
                .starts_with("default_layout \"cockpit\" // was here\nmouse_mode true\n")
        );
        assert_eq!(
            p.changes[0],
            "set default_layout \"cockpit\" (it was \"default\")"
        );
    }

    #[test]
    fn a_layout_with_the_bar_counts_as_done() {
        let p = plan_config("default_layout \"mine\"\n", ALL, |_| OtherLayout::HasBar).unwrap();
        assert!(
            p.done
                .iter()
                .any(|d| d.contains("\"mine\" has the cockpit bar"))
        );
        assert!(!p.text.contains("default_layout \"cockpit\""));
    }

    #[test]
    fn no_layout_change_when_the_layout_file_was_refused() {
        let p = plan_config(
            "",
            Wants {
                layout: false,
                theme: true,
            },
            |_| OtherLayout::Unknown,
        )
        .unwrap();
        assert!(!p.text.contains("default_layout"));
    }

    #[test]
    fn a_file_that_does_not_parse_is_refused() {
        let err = plan_config("theme \"cockpit\"\nkeybinds {\n", ALL, |_| {
            OtherLayout::Unknown
        })
        .unwrap_err();
        assert!(err.contains("not valid KDL"), "{err}");
        assert!(err.contains("line"), "{err}");
        assert!(plan_config("theme \"x", ALL, |_| OtherLayout::Unknown).is_err());
    }

    #[test]
    fn verify_catches_an_edit_that_is_not_the_one_meant() {
        let doc = parse("theme \"x\" // mine\n").unwrap();
        // Formatting may differ, content may not.
        assert!(verify("theme   \"x\"\n", doc.clone()).is_ok());
        assert!(verify("theme \"y\"\n", doc.clone()).is_err());
        assert!(verify("theme \"x\"\nmouse_mode true\n", doc.clone()).is_err());
        assert!(verify("theme \"x", doc).is_err());
    }

    #[test]
    fn layout_options_are_read() {
        let doc = parse("layout_dir \"/x/layouts\"\ntheme_dir \"/x/themes\"\n").unwrap();
        assert_eq!(
            string_option(&doc, "layout_dir").as_deref(),
            Some("/x/layouts")
        );
        assert_eq!(
            string_option(&doc, "theme_dir").as_deref(),
            Some("/x/themes")
        );
        assert_eq!(string_option(&doc, "nope"), None);
    }

    #[test]
    fn finds_the_bar_in_a_layout() {
        assert!(has_cockpit_bar(include_str!("../../assets/layout.kdl")).unwrap());
        assert!(!has_cockpit_bar("layout {\n    pane\n}\n").unwrap());
        // A commented-out bar does not count.
        assert!(
            !has_cockpit_bar(
                "layout {\n    /-pane { plugin location=\"file:zellij-cockpit.wasm\"; }\n}\n"
            )
            .unwrap()
        );
        assert!(has_cockpit_bar("layout {").is_err());
    }

    #[test]
    fn the_real_shape_of_a_config_is_kept() {
        let text = include_str!("testdata/config.kdl");
        let p = plan(text);
        assert!(keeps_lines(text, &p.text));
        assert!(plan(&p.text).changes.is_empty());
    }
}
