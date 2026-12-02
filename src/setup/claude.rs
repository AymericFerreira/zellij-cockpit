//! Merging the cockpit hooks into Claude Code's `settings.json`.
//!
//! The merge only adds. It keeps every key, hook and setting, in their order
//! (serde_json is built with `preserve_order`).
//! A cockpit hook counts as present when any group of its event already runs the same
//! command, or another `cockpit-pr` command with the same verb, so a hand-made variant
//! is not doubled.

use serde_json::{Map, Value};

/// What the plan does with `settings.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HooksPlan {
    /// The new text. Equal to the old one when nothing changes.
    pub text: String,
    pub changes: Vec<String>,
    pub done: Vec<String>,
    pub notes: Vec<String>,
}

/// The `cockpit-pr` verb a hook command runs: "refresh" for
/// `"$HOME/.config/zellij/plugins/cockpit-pr" refresh`.
fn cockpit_pr_verb(command: &str) -> Option<&str> {
    command.match_indices("cockpit-pr").find_map(|(at, name)| {
        let rest = command[at + name.len()..].trim_start_matches(['"', '\'']);
        let rest = rest.trim_start();
        let word: &str = &rest[..rest
            .find(|c: char| !c.is_ascii_lowercase())
            .unwrap_or(rest.len())];
        (!word.is_empty()).then_some(word)
    })
}

/// Every hook command of an event's groups.
fn commands(groups: &[Value]) -> impl Iterator<Item = &str> {
    groups
        .iter()
        .filter_map(|g| g.get("hooks").and_then(Value::as_array))
        .flatten()
        .filter_map(|h| h.get("command").and_then(Value::as_str))
}

/// The indent of the first indented line, so the file keeps its style. Two spaces by default.
fn indent_of(text: &str) -> String {
    text.lines()
        .skip(1)
        .find_map(|l| {
            let indent: String = l.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            (!indent.is_empty()).then_some(indent)
        })
        .unwrap_or_else(|| "  ".to_string())
}

fn to_text(value: &Value, indent: &str, newline: bool) -> String {
    use serde::Serialize;
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    let mut ser = serde_json::Serializer::with_formatter(&mut out, formatter);
    value
        .serialize(&mut ser)
        .expect("a JSON value always serializes");
    let mut text = String::from_utf8(out).expect("serde_json writes UTF-8");
    if newline {
        text.push('\n');
    }
    text
}

/// Plan the merge of `wanted` (the content of `assets/cockpit-hooks.json`) into `text`.
pub fn plan_hooks(text: &str, wanted: &Value) -> Result<HooksPlan, String> {
    let mut plan = HooksPlan {
        text: text.to_string(),
        ..HooksPlan::default()
    };
    let original: Value = if text.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(text).map_err(|e| format!("it is not valid JSON: {e}"))?
    };
    let mut root = original.clone();
    let Some(root_map) = root.as_object_mut() else {
        return Err("it is not a JSON object".to_string());
    };
    let wanted_hooks = wanted
        .get("hooks")
        .and_then(Value::as_object)
        .expect("assets/cockpit-hooks.json has a hooks object");

    let hooks = root_map
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(hooks) = hooks.as_object_mut() else {
        return Err("its \"hooks\" is not a JSON object".to_string());
    };

    let mut changed = false;
    for (event, wanted_groups) in wanted_hooks {
        let groups = hooks
            .entry(event.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(groups) = groups.as_array_mut() else {
            return Err(format!("its hooks.{event} is not a JSON array"));
        };
        for wanted_group in wanted_groups.as_array().into_iter().flatten() {
            let mut missing = Vec::new();
            for hook in wanted_group["hooks"].as_array().into_iter().flatten() {
                let command = hook["command"].as_str().unwrap_or_default();
                let verb = cockpit_pr_verb(command);
                let what = format!("{event} hook: cockpit-pr {}", verb.unwrap_or("?"));
                if commands(groups).any(|c| c == command) {
                    plan.done.push(what);
                } else if verb.is_some() && commands(groups).any(|c| cockpit_pr_verb(c) == verb) {
                    plan.done.push(format!("{what} (your own command)"));
                } else {
                    missing.push(hook.clone());
                    plan.changes.push(format!("add the {what}"));
                }
            }
            if !missing.is_empty() {
                let mut group = wanted_group.clone();
                group["hooks"] = Value::Array(missing);
                groups.push(group);
                changed = true;
            }
        }
    }

    let old_hooks = original
        .get("hooks")
        .and_then(Value::as_object)
        .map(|h| {
            h.values()
                .filter_map(Value::as_array)
                .map(|groups| {
                    commands(groups)
                        .filter(|c| c.contains("cockpit::attention::"))
                        .count()
                })
                .sum::<usize>()
        })
        .unwrap_or(0);
    if old_hooks > 0 {
        let (count, them) = if old_hooks == 1 {
            ("1 old attention hook".to_string(), "it")
        } else {
            (format!("{old_hooks} old attention hooks"), "them")
        };
        plan.notes.push(format!(
            "settings.json has {count} (zellij pipe \"cockpit::attention::...\"). \
             zellij 0.46 does that job now. Kept {them}: no harm done, \
             but each one starts a zellij process for nothing. Remove {them} by hand."
        ));
    }

    if changed {
        let newline = text.trim().is_empty() || text.ends_with('\n');
        plan.text = to_text(&root, &indent_of(text), newline);
        verify(&plan.text, &original)?;
    }
    Ok(plan)
}

/// Check the new text: it parses, and holds the old settings with only hook groups added.
fn verify(new_text: &str, original: &Value) -> Result<(), String> {
    let new: Value = serde_json::from_str(new_text)
        .map_err(|e| format!("the merged settings do not parse: {e}"))?;
    let fail = || Err("the merge did not keep your settings. Nothing was written.".to_string());
    let (Some(old_map), Some(new_map)) = (original.as_object(), new.as_object()) else {
        return fail();
    };
    // The same keys, in the same order, with "hooks" added at the end when it was missing.
    let old_keys: Vec<&String> = old_map.keys().collect();
    let new_keys: Vec<&String> = new_map.keys().collect();
    let same_keys = new_keys == old_keys
        || (!old_map.contains_key("hooks")
            && new_keys.len() == old_keys.len() + 1
            && new_keys[..old_keys.len()] == old_keys[..]
            && new_keys[old_keys.len()] == "hooks");
    if !same_keys
        || old_map
            .iter()
            .any(|(k, v)| k != "hooks" && new_map[k] != *v)
    {
        return fail();
    }
    // Each old event keeps its groups first, in order.
    let empty = Map::new();
    let old_hooks = old_map
        .get("hooks")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let Some(new_hooks) = new_map.get("hooks").and_then(Value::as_object) else {
        return fail();
    };
    for (event, groups) in old_hooks {
        let (Some(old_groups), Some(new_groups)) = (
            groups.as_array(),
            new_hooks.get(event).and_then(Value::as_array),
        ) else {
            return fail();
        };
        if new_groups.len() < old_groups.len() || new_groups[..old_groups.len()] != old_groups[..] {
            return fail();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted() -> Value {
        serde_json::from_str(include_str!("../../assets/cockpit-hooks.json")).unwrap()
    }

    fn plan(text: &str) -> HooksPlan {
        plan_hooks(text, &wanted()).unwrap()
    }

    #[test]
    fn verbs_are_read_from_commands() {
        let w = wanted();
        let stop = w["hooks"]["Stop"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert_eq!(cockpit_pr_verb(stop), Some("refresh"));
        let post = w["hooks"]["PostToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert_eq!(cockpit_pr_verb(post), Some("opened"));
        assert_eq!(cockpit_pr_verb("~/bin/cockpit-pr opened"), Some("opened"));
        assert_eq!(cockpit_pr_verb("echo hi"), None);
    }

    #[test]
    fn empty_file_gets_the_hooks() {
        for text in ["", "  \n", "{}", "{}\n"] {
            let p = plan(text);
            assert_eq!(p.changes.len(), 3, "{text:?}");
            let got: Value = serde_json::from_str(&p.text).unwrap();
            assert_eq!(got, wanted(), "{text:?}");
            assert!(p.text.ends_with("}\n") || text == "{}", "{text:?}");
            assert!(plan(&p.text).changes.is_empty());
        }
    }

    #[test]
    fn other_hooks_and_settings_are_kept_in_order() {
        let text = r#"{
    "model": "opus",
    "hooks": {
        "Stop": [
            { "hooks": [ { "type": "command", "command": "notify-send done" } ] }
        ],
        "PreToolUse": [
            { "matcher": "Bash", "hooks": [ { "type": "command", "command": "check.sh" } ] }
        ]
    },
    "env": { "B": "1", "A": "2" }
}
"#;
        let p = plan(text);
        assert_eq!(p.changes.len(), 3);
        let got: Value = serde_json::from_str(&p.text).unwrap();
        let keys: Vec<&String> = got.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["model", "hooks", "env"]);
        let env_keys: Vec<&String> = got["env"].as_object().unwrap().keys().collect();
        assert_eq!(env_keys, ["B", "A"]);
        let stop = got["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[0]["hooks"][0]["command"], "notify-send done");
        assert_eq!(
            got["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            "check.sh"
        );
        assert_eq!(got["hooks"]["PostToolUse"][0]["matcher"], "Bash");
        // The file keeps its 4-space indent and its final newline.
        assert!(p.text.starts_with("{\n    \"model\": \"opus\",\n"));
        assert!(p.text.ends_with("}\n"));
        assert!(plan(&p.text).changes.is_empty());
    }

    #[test]
    fn hooks_already_present_change_nothing() {
        // The real shape: the cockpit command shares a group with other commands.
        let w = wanted();
        let mut settings = serde_json::json!({
            "hooks": {
                "Stop": [{ "hooks": [
                    { "type": "command", "command": "other.sh" },
                    w["hooks"]["Stop"][0]["hooks"][0].clone()
                ]}],
                "PostToolUse": w["hooks"]["PostToolUse"].clone(),
                "PostToolUseFailure": [{ "matcher": "Bash", "hooks": [
                    { "type": "command", "command": "$HOME/bin/cockpit-pr opened" }
                ]}]
            }
        });
        let text = serde_json::to_string_pretty(&settings).unwrap();
        let p = plan(&text);
        assert!(p.changes.is_empty(), "{:?}", p.changes);
        assert_eq!(p.text, text);
        assert!(p.done.iter().any(|d| d.contains("your own command")));

        // Drop one and only that one comes back.
        settings["hooks"]["PostToolUse"] = Value::Array(vec![]);
        let p = plan(&serde_json::to_string_pretty(&settings).unwrap());
        assert_eq!(p.changes, ["add the PostToolUse hook: cockpit-pr opened"]);
    }

    #[test]
    fn old_attention_hooks_get_a_note() {
        let text = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"zellij pipe --name \"cockpit::attention::done\""}]}]}}"#;
        let p = plan(text);
        assert!(
            p.notes[0].contains("has 1 old attention hook ("),
            "{}",
            p.notes[0]
        );
        // They are kept.
        assert!(p.text.contains("cockpit::attention::done"));
    }

    #[test]
    fn files_that_cannot_be_merged_are_refused() {
        let w = wanted();
        assert!(
            plan_hooks("{ \"a\": ", &w)
                .unwrap_err()
                .contains("not valid JSON")
        );
        assert!(
            plan_hooks("// comment\n{}", &w)
                .unwrap_err()
                .contains("not valid JSON")
        );
        assert!(
            plan_hooks("[]", &w)
                .unwrap_err()
                .contains("not a JSON object")
        );
        assert!(
            plan_hooks("{\"hooks\": []}", &w)
                .unwrap_err()
                .contains("\"hooks\"")
        );
        assert!(
            plan_hooks("{\"hooks\": {\"Stop\": {}}}", &w)
                .unwrap_err()
                .contains("hooks.Stop")
        );
    }

    #[test]
    fn verify_catches_a_merge_that_lost_something() {
        let old: Value =
            serde_json::from_str(r#"{"a": 1, "hooks": {"Stop": [{"hooks": []}]}, "b": 2}"#)
                .unwrap();
        let good = r#"{"a": 1, "hooks": {"Stop": [{"hooks": []}, {"hooks": [1]}]}, "b": 2}"#;
        assert!(verify(good, &old).is_ok());
        // A changed setting, a reordered key, or a lost hook group fails.
        assert!(
            verify(
                r#"{"a": 9, "hooks": {"Stop": [{"hooks": []}]}, "b": 2}"#,
                &old
            )
            .is_err()
        );
        assert!(
            verify(
                r#"{"b": 2, "a": 1, "hooks": {"Stop": [{"hooks": []}]}}"#,
                &old
            )
            .is_err()
        );
        assert!(verify(r#"{"a": 1, "hooks": {"Stop": []}, "b": 2}"#, &old).is_err());
        assert!(verify(r#"{"a": 1, "hooks": {}, "b": 2}"#, &old).is_err());
    }

    #[test]
    fn a_compact_file_is_rewritten_with_two_spaces() {
        let p = plan("{\"model\":\"opus\"}");
        assert!(
            p.text
                .starts_with("{\n  \"model\": \"opus\",\n  \"hooks\": {\n")
        );
        // It had no final newline, so it gets none.
        assert!(p.text.ends_with('}'));
    }
}
