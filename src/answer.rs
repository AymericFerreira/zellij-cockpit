//! Answering a pane's question from `cockpit-tree`: a permission dialog, or
//! a question form of Claude Code (the AskUserQuestion tool).
//!
//! The safety rule, for the tree and for `cockpit-tree answer`:
//! - Read the pane right before each key, and press only if it shows the
//!   exact question that was seen. zellij cannot read and press in one
//!   step, so a person can still answer by hand in between.
//! - One step per check: a digit, the moves to "Next" then Enter, or one
//!   line of text.
//! - Text is one line of printable characters, at most `MAX_TEXT`. It is
//!   typed only into the empty text field of that same question, and Enter
//!   is pressed only when the field shows that text.
//! - Only digits, Up, Down and Enter are ever pressed: never Esc. Nothing is
//!   submitted on our own: "Submit answers" is a choice like any other.
//! - After the key, watch the pane up to `SETTLE` and say what happened.

use std::time::{Duration, Instant};

use crate::preview::{self, Dialog, Field, Form, FormCursor};
use crate::process;

/// What a pane asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// A permission dialog, answered with one choice.
    Dialog(Dialog),
    /// A question form, answered one step at a time.
    Form(Form),
    /// A question form that `preview::form` does not fully know. Open the
    /// pane to answer it.
    UnknownForm,
}

impl Asked {
    /// The id a script gives back with `--seen`.
    pub fn id(&self) -> Option<String> {
        match self {
            Asked::Dialog(d) => Some(d.id()),
            Asked::Form(f) => Some(f.id.clone()),
            Asked::UnknownForm => None,
        }
    }
}

/// A pane to read and press keys in. `ZellijPane` is the real one. Tests use
/// a fake that plays screens and records the keys.
pub trait Pane {
    /// The screen, with the scrollback when `full`, and with the styles
    /// when `ansi`.
    fn dump(&mut self, full: bool, ansi: bool) -> Result<String, String>;
    /// Press keys. Only `send` calls this, after `check_keys`.
    fn send_keys(&mut self, keys: &[String]) -> Result<(), String>;
    /// Type text. Only `type_text` calls this, after `check_text`.
    fn write(&mut self, text: &str) -> Result<(), String>;
    /// Wait a moment before the next read.
    fn pause(&mut self, time: Duration);
    /// The time now. Tests use a fake clock.
    fn now(&mut self) -> Instant {
        Instant::now()
    }
}

/// The longest text that `Step::Text` types.
pub const MAX_TEXT: usize = 300;

/// How long to watch a pane after a key, with reads `POLL` apart. No read
/// starts after it, even when zellij is slow to answer.
const SETTLE: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(300);
/// How long a move of the cursor or typed text can take to show.
const SHOW_READS: usize = 7;

/// The keys that may reach a pane: a digit, Up, Down and Enter. Never Esc:
/// it cancels the whole form or dialog.
pub fn check_keys(keys: &[String]) -> Result<(), String> {
    match keys.iter().find(|k| {
        !(matches!(k.as_str(), "Up" | "Down" | "Enter")
            || (k.len() == 1 && k.chars().all(|c| ('1'..='9').contains(&c))))
    }) {
        Some(k) => Err(format!("refused to press {k:?}")),
        None => Ok(()),
    }
}

/// Text that may be typed: one line of printable characters, at most
/// `MAX_TEXT`, not empty.
pub fn check_text(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("the text is empty".to_owned());
    }
    if text.chars().count() > MAX_TEXT {
        return Err(format!("the text is longer than {MAX_TEXT} characters"));
    }
    if preview::printable(text) != text {
        return Err("the text must be one line of printable characters".to_owned());
    }
    Ok(())
}

fn send(pane: &mut impl Pane, keys: &[String]) -> Result<(), String> {
    check_keys(keys)?;
    pane.send_keys(keys)
}

fn type_text(pane: &mut impl Pane, text: &str) -> Result<(), String> {
    check_text(text)?;
    pane.write(text)
}

/// The real pane `pane` of zellij session `session`.
pub struct ZellijPane {
    pub session: String,
    pub pane: u32,
}

/// How long a `zellij` call may take.
const ZELLIJ_TIMEOUT: Duration = Duration::from_secs(5);

impl ZellijPane {
    fn action(&self, action: &str, rest: &[&str]) -> Result<String, String> {
        let id = format!("terminal_{}", self.pane);
        let mut args = vec![
            "--session",
            self.session.as_str(),
            "action",
            action,
            "--pane-id",
            id.as_str(),
        ];
        args.extend(rest);
        process::run("zellij", &args, ZELLIJ_TIMEOUT)
    }
}

impl Pane for ZellijPane {
    fn dump(&mut self, full: bool, ansi: bool) -> Result<String, String> {
        let mut rest = Vec::new();
        if full {
            rest.push("--full");
        }
        if ansi {
            rest.push("--ansi");
        }
        self.action("dump-screen", &rest)
    }

    fn send_keys(&mut self, keys: &[String]) -> Result<(), String> {
        check_keys(keys)?;
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        self.action("send-keys", &keys).map(drop)
    }

    fn write(&mut self, text: &str) -> Result<(), String> {
        check_text(text)?;
        // "--": text that starts with "-" is text, not an option.
        self.action("write-chars", &["--", text]).map(drop)
    }

    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// What the pane asks now, if anything.
pub fn read(pane: &mut impl Pane) -> Result<Option<Asked>, String> {
    let screen = pane.dump(false, false)?;
    read_from(pane, &screen)
}

/// What the pane asks, from `screen`, its screen read without styles.
pub fn read_from(pane: &mut impl Pane, screen: &str) -> Result<Option<Asked>, String> {
    if let Some(dialog) = dialog_in(pane, screen)? {
        return Ok(Some(Asked::Dialog(dialog)));
    }
    if preview::ends_like_a_form(screen) {
        // The open tab and an empty text field only show in the styles.
        let styled = pane.dump(false, true)?;
        return Ok(Some(
            preview::form(&styled).map_or(Asked::UnknownForm, Asked::Form),
        ));
    }
    Ok(None)
}

/// The dialog `screen` waits on. A long dialog in a short pane has its top
/// scrolled off the screen: then it is read from the scrollback.
fn dialog_in(pane: &mut impl Pane, screen: &str) -> Result<Option<Dialog>, String> {
    match preview::dialog(screen) {
        // Its top is off the screen: the scrollback may still hold it. A
        // program on the alternate screen, like Claude Code, leaves none, so
        // the cut dialog is all there is.
        Some(dialog) if dialog.cut => Ok(Some(
            preview::dialog(&pane.dump(true, false)?)
                .filter(|full| !full.cut)
                .unwrap_or(dialog),
        )),
        Some(dialog) => Ok(Some(dialog)),
        None if preview::ends_like_a_dialog(screen) => {
            Ok(preview::dialog(&pane.dump(true, false)?))
        }
        None => Ok(None),
    }
}

/// One step of an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Press choice `n`, from 1. On a question with boxes, it checks or
    /// unchecks it.
    Choice(usize),
    /// Move to the button under the boxes ("Next" or "Submit"), then press
    /// Enter.
    Next,
    /// Type this text into "Type something else", then press Enter.
    Text(String),
}

/// What a step did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// A key reached the pane, or may have.
    pub pressed: bool,
    /// The pane shows what the step should do. False when a key was sent
    /// but the result is not clear.
    pub clear: bool,
    pub message: String,
    /// What the pane asks after the step, when it could be read.
    pub now: Option<Asked>,
}

impl Outcome {
    fn not_pressed(message: impl Into<String>) -> Outcome {
        Outcome::refused(format!("not answered: {}", message.into()))
    }

    /// Nothing was pressed, and `message` says why, as it is.
    fn refused(message: String) -> Outcome {
        Outcome {
            pressed: false,
            clear: true,
            message,
            now: None,
        }
    }

    /// The same outcome, with what the pane asks now.
    fn with_now(mut self, now: Option<Asked>) -> Outcome {
        self.now = now;
        self
    }

    fn unclear(message: String, now: Option<Asked>) -> Outcome {
        Outcome {
            pressed: true,
            clear: false,
            message,
            now,
        }
    }

    /// The exit code of `cockpit-tree answer`: 0 done, 1 not pressed, 3 a
    /// key was sent but the result is not clear.
    pub fn code(&self) -> i32 {
        match (self.pressed, self.clear) {
            (false, _) => 1,
            (true, true) => 0,
            (true, false) => 3,
        }
    }
}

/// Do `step` on `seen`, only if the pane still shows it.
pub fn answer(pane: &mut impl Pane, seen: &Asked, step: &Step) -> Outcome {
    match (seen, step) {
        (Asked::Dialog(dialog), Step::Choice(n)) => press_choice(pane, dialog, *n),
        (Asked::Dialog(_), _) => {
            Outcome::not_pressed("a permission dialog takes a number").with_now(Some(seen.clone()))
        }
        (Asked::Form(form), step) => form_step(pane, form, step),
        (Asked::UnknownForm, _) => {
            Outcome::not_pressed("cockpit cannot read this form, open the pane")
        }
    }
}

/// Press choice `number` of a permission dialog, only if the pane still
/// shows `seen`: the question may have changed since it was read, and the
/// key would then answer another one.
fn press_choice(pane: &mut impl Pane, seen: &Dialog, number: usize) -> Outcome {
    let (Some(choice), Some(keys)) = (
        seen.choices.get(number.wrapping_sub(1)),
        seen.keys_for(number),
    ) else {
        return Outcome::refused(format!("there is no choice {number}"))
            .with_now(Some(Asked::Dialog(seen.clone())));
    };
    match pane
        .dump(false, false)
        .and_then(|screen| read_from(pane, &screen))
    {
        Err(e) => return Outcome::refused(format!("not answered, cannot read the pane: {e}")),
        Ok(now) if now != Some(Asked::Dialog(seen.clone())) => {
            return Outcome::not_pressed("the question on screen changed, look again")
                .with_now(now);
        }
        Ok(_) => {}
    }
    if let Err(e) = send(pane, &keys) {
        return Outcome::unclear(
            format!("cannot tell if choice {number} reached the pane, look at it: {e}"),
            None,
        );
    }
    // Watch the pane until the question goes away. A slow pane or a failed
    // read is not a failed answer: keep looking until SETTLE.
    let mut last = Err(String::new());
    let deadline = pane.now() + SETTLE;
    while pane.now() < deadline {
        pane.pause(POLL);
        // A question form can come next, so read it too.
        let now = pane
            .dump(false, false)
            .and_then(|screen| read_from(pane, &screen));
        match now {
            Ok(None) => return done(format!("answered \"{choice}\""), None),
            Ok(Some(Asked::Dialog(other))) if other == *seen => {
                last = Ok(Some(other));
            }
            Ok(Some(other)) => {
                return done(
                    format!("answered \"{choice}\", and it asks something else now"),
                    Some(other),
                );
            }
            Err(e) => last = Err(e),
        }
    }
    match last {
        Err(e) => Outcome::unclear(
            format!("chose {number}, but cannot read the pane to check: {e}"),
            None,
        ),
        Ok(now) => Outcome::unclear(
            format!("chose {number}, but the question is still on screen"),
            now.map(Asked::Dialog),
        ),
    }
}

fn done(message: String, now: Option<Asked>) -> Outcome {
    Outcome {
        pressed: true,
        clear: true,
        message,
        now,
    }
}

/// The form on the pane now, read with its styles. None when it shows no
/// form this reader knows.
fn read_form(pane: &mut impl Pane) -> Result<Option<Form>, String> {
    Ok(preview::form(&pane.dump(false, true)?))
}

/// The row of the cursor: a choice from 0, or the button after them.
fn cursor_row(form: &Form) -> Option<usize> {
    match form.cursor {
        FormCursor::Choice(i) => Some(i),
        FormCursor::Button => Some(form.choices.len()),
        FormCursor::None => None,
    }
}

/// The keys that move the cursor from row `from` to row `to`.
fn moves(from: usize, to: usize) -> Vec<String> {
    let key = if to > from { "Down" } else { "Up" };
    vec![key.to_owned(); from.abs_diff(to)]
}

/// Squash whitespace away: a long text wraps over lines in the field.
fn squashed(text: &str) -> String {
    text.split_whitespace().collect()
}

/// One step on a question form, see `Step`.
fn form_step(pane: &mut impl Pane, seen: &Form, step: &Step) -> Outcome {
    if let Some(refused) = refuse(seen, step) {
        // The pane was read right before: it still shows the question.
        return refused.with_now(Some(Asked::Form(seen.clone())));
    }
    form_keys(pane, seen, step)
}

/// Why `step` cannot be done on `seen`, from what it shows. None: it can.
fn refuse(seen: &Form, step: &Step) -> Option<Outcome> {
    let last = seen.choices.len();
    let no = |message: String| Some(Outcome::not_pressed(message));
    match step {
        Step::Choice(n) => {
            if !(1..=last).contains(n) {
                return no(format!("there is no choice {n}"));
            }
            if seen.other == Some(n - 1) {
                return no(format!(
                    "choice {n} takes text: type it with \"{}\"",
                    seen.choices[n - 1].text
                ));
            }
            if seen.multi && seen.choices[n - 1].text == preview::OTHER {
                return no("open the pane to type an answer here".to_owned());
            }
            // In a text field or on the button, a digit would be typed.
            if !(seen.keys.contains("to select") || seen.keys.contains("to toggle")) {
                return no("the cursor is not on a choice, open the pane".to_owned());
            }
        }
        Step::Next => {
            if seen.button.is_none() || cursor_row(seen).is_none() {
                return no("this question has no Next button".to_owned());
            }
        }
        Step::Text(text) => {
            if let Err(e) = check_text(text) {
                return no(e);
            }
            if seen.other.is_none() || cursor_row(seen).is_none() {
                return no("this question takes no typed answer".to_owned());
            }
            if !seen.styled {
                return no("cannot see the text field, open the pane".to_owned());
            }
        }
    }
    None
}

/// The keys of `step` on `seen`, each read and checked right before.
fn form_keys(pane: &mut impl Pane, seen: &Form, step: &Step) -> Outcome {
    // Right before the first key: the pane must show the exact form.
    match read_form(pane) {
        Err(e) => return Outcome::not_pressed(format!("cannot read the pane: {e}")),
        Ok(now) if now.as_ref() != Some(seen) => {
            return Outcome::not_pressed("the question on screen changed, look again")
                .with_now(now.map(Asked::Form));
        }
        Ok(_) => {}
    }
    match step {
        Step::Choice(n) => {
            if let Err(e) = send(pane, &[n.to_string()]) {
                return Outcome::unclear(format!("cannot tell if {n} reached the pane: {e}"), None);
            }
            let choice = &seen.choices[n - 1];
            settle(pane, seen, |now| match (choice.checked, now) {
                // A box: the same question, with this box flipped.
                (Some(was), Some(now)) if now.same_question(seen) => {
                    (now.choices[n - 1].checked == Some(!was)).then(|| {
                        let did = if was { "unchecked" } else { "checked" };
                        format!("{did} \"{}\"", choice.text)
                    })
                }
                (Some(_), _) => None,
                // A choice: the question went.
                (None, now) => left(now, seen).then(|| format!("answered \"{}\"", choice.text)),
            })
        }
        Step::Next => {
            let button = seen.button.clone().unwrap_or_default();
            let to = seen.choices.len();
            if let Err(outcome) = move_to(pane, seen, to, |f| {
                // The boxes must still be the ones seen: Enter confirms them.
                f.cursor == FormCursor::Button && f.choices == seen.choices
            }) {
                return *outcome;
            }
            if let Err(e) = send(pane, &["Enter".to_owned()]) {
                return Outcome::unclear(
                    format!("cannot tell if \"{button}\" reached the pane: {e}"),
                    None,
                );
            }
            settle(pane, seen, |now| {
                left(now, seen).then(|| format!("pressed \"{button}\""))
            })
        }
        Step::Text(text) => {
            let other = seen.other.unwrap_or_default();
            if let Err(outcome) = move_to(pane, seen, other, |f| {
                f.cursor == FormCursor::Choice(other) && f.field == Field::Empty
            }) {
                return *outcome;
            }
            if let Err(e) = type_text(pane, text) {
                return Outcome::unclear(
                    format!("cannot tell if the text reached the pane, look at it: {e}"),
                    None,
                );
            }
            // Enter only once the field of that question shows the text.
            let mut now = None;
            let mut shows = false;
            // A half drawn screen or a failed read can come first: read
            // again until SHOW_READS is over. Another question stops it.
            for _ in 0..SHOW_READS {
                pane.pause(POLL);
                now = read_form(pane).ok().flatten();
                match &now {
                    Some(f) if f.same_question(seen) => {
                        if let Field::Text(typed) = &f.field
                            && squashed(typed) == squashed(text)
                        {
                            shows = true;
                            break;
                        }
                    }
                    Some(_) => break,
                    None => {}
                }
            }
            if !shows {
                return Outcome::unclear(
                    "typed the text, but the field does not show it, so it was not sent: \
                     look at the pane, the text may sit in Claude's input box"
                        .to_owned(),
                    now.map(Asked::Form),
                );
            }
            if let Err(e) = send(pane, &["Enter".to_owned()]) {
                return Outcome::unclear(
                    format!("cannot tell if the text was sent, look at the pane: {e}"),
                    None,
                );
            }
            settle(pane, seen, |now| {
                left(now, seen).then(|| format!("answered \"{text}\""))
            })
        }
    }
}

/// The pane no longer shows question `seen`: the form went, or it shows
/// another question.
fn left(now: Option<&Form>, seen: &Form) -> bool {
    now.is_none_or(|now| !now.same_question(seen))
}

/// Move the cursor of `seen` to row `to`, then read until `there` holds
/// on the same question. Each move was checked right before, by the
/// caller's read. Err: the outcome to report.
fn move_to(
    pane: &mut impl Pane,
    seen: &Form,
    to: usize,
    there: impl Fn(&Form) -> bool,
) -> Result<(), Box<Outcome>> {
    let keys = moves(cursor_row(seen).unwrap_or(to), to);
    if keys.is_empty() {
        return if there(seen) {
            Ok(())
        } else {
            Err(Box::new(
                Outcome::not_pressed("the cursor is not where it should be, open the pane")
                    .with_now(Some(Asked::Form(seen.clone()))),
            ))
        };
    }
    if let Err(e) = send(pane, &keys) {
        return Err(Box::new(Outcome::unclear(
            format!("cannot tell if the cursor moved, look at the pane: {e}"),
            None,
        )));
    }
    let mut now = None;
    // A half drawn screen or a failed read can come first: read again
    // until SHOW_READS is over. Another question stops it.
    for _ in 0..SHOW_READS {
        pane.pause(POLL);
        now = read_form(pane).ok().flatten();
        match &now {
            Some(f) if f.same_question(seen) && there(f) => return Ok(()),
            Some(f) if f.same_question(seen) => {}
            Some(_) => break,
            None => {}
        }
    }
    Err(Box::new(Outcome::unclear(
        "moved the cursor, but the form is not as expected, so nothing more was pressed: look at the pane"
            .to_owned(),
        now.map(Asked::Form),
    )))
}

/// Watch the pane after the last key of a step, until `did` says what
/// happened, or `SETTLE` is over.
fn settle(
    pane: &mut impl Pane,
    seen: &Form,
    did: impl Fn(Option<&Form>) -> Option<String>,
) -> Outcome {
    let mut last: Result<Option<Asked>, String> = Err(String::new());
    // A redraw can be read half done: a form cockpit cannot read counts
    // only when it is still there at the end, and a screen with no
    // question only when the next read shows none either.
    let mut gone_once = false;
    let deadline = pane.now() + SETTLE;
    while pane.now() < deadline {
        pane.pause(POLL);
        last = read(pane);
        let form = match &last {
            Ok(Some(Asked::Form(f))) => Some(f),
            Ok(Some(Asked::UnknownForm)) | Err(_) => continue,
            Ok(None) if !std::mem::replace(&mut gone_once, true) => continue,
            Ok(_) => None,
        };
        if !matches!(last, Ok(None)) {
            gone_once = false;
        }
        if let Some(message) = did(form) {
            let now = last.ok().flatten();
            let message = match &now {
                Some(Asked::Dialog(_)) => format!("{message}, and it asks something else now"),
                _ => message,
            };
            return done(message, now);
        }
    }
    let now = last.as_ref().ok().cloned().flatten();
    let message = match last {
        Err(e) => format!("pressed, but cannot read the pane to check: {e}"),
        Ok(Some(Asked::UnknownForm)) => {
            "pressed, and it shows a form cockpit cannot read now, open the pane".to_owned()
        }
        Ok(Some(Asked::Form(f))) if f.same_question(seen) => {
            "pressed, but the question is still on screen".to_owned()
        }
        Ok(_) => "pressed, but the question went away, look at the pane".to_owned(),
    };
    Outcome::unclear(message, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake pane: it plays `screens` in turn, one per read (the last one
    /// stays), and records every key and text.
    struct Fake {
        screens: Vec<String>,
        reads: usize,
        sent: Vec<String>,
        /// After this many sends, the screens move on to `after`.
        after: Option<(usize, Vec<String>)>,
        /// A fake clock: `pause` moves it, and each read takes `read_time`.
        start: Instant,
        clock: Duration,
        read_time: Duration,
    }

    impl Fake {
        fn new(screens: &[&str]) -> Fake {
            Fake {
                screens: screens.iter().map(|s| s.to_string()).collect(),
                reads: 0,
                sent: Vec::new(),
                after: None,
                start: Instant::now(),
                clock: Duration::ZERO,
                read_time: Duration::ZERO,
            }
        }

        /// Show `screens` once `sends` keys or texts were sent.
        fn then(mut self, sends: usize, screens: &[&str]) -> Fake {
            self.after = Some((sends, screens.iter().map(|s| s.to_string()).collect()));
            self
        }
    }

    impl Pane for Fake {
        fn dump(&mut self, _full: bool, _ansi: bool) -> Result<String, String> {
            self.clock += self.read_time;
            if let Some((sends, screens)) = &self.after
                && self.sent.len() >= *sends
            {
                self.screens = screens.clone();
                self.reads = 0;
                self.after = None;
            }
            let at = self.reads.min(self.screens.len() - 1);
            self.reads += 1;
            Ok(self.screens[at].clone())
        }

        fn send_keys(&mut self, keys: &[String]) -> Result<(), String> {
            self.sent.push(keys.join(" "));
            Ok(())
        }

        fn write(&mut self, text: &str) -> Result<(), String> {
            self.sent.push(format!("text:{text}"));
            Ok(())
        }

        fn pause(&mut self, time: Duration) {
            self.clock += time;
        }

        fn now(&mut self) -> Instant {
            self.start + self.clock
        }
    }

    const COLOR: &str = include_str!("testdata/form3-color-claude-2.1.354-title-rule.ansi");
    const TOPPINGS: &str = include_str!("testdata/form3-toppings-claude-2.1.354-title-rule.ansi");
    const CHECKED: &str = include_str!("testdata/form3-checked-claude-2.1.354-title-rule.ansi");
    const EMPTY: &str = include_str!("testdata/form3-other-empty-claude-2.1.354-title-rule.ansi");
    const TEXT: &str = include_str!("testdata/form3-other-text-claude-2.1.354-title-rule.ansi");
    const REVIEW: &str = include_str!("testdata/form3-review-claude-2.1.354-title-rule.ansi");
    const DIALOG: &str = include_str!("testdata/dialog-claude-2.1.346.txt");
    const GONE: &str = "● Answered Claude's questions\n\n❯ \n";

    fn form(screen: &str) -> Form {
        preview::form(screen).unwrap()
    }

    /// "Medium" typed over an empty field: the empty screen with the dim
    /// placeholder replaced by the text, like Claude Code draws it.
    fn with_text(text: &str) -> String {
        EMPTY.replace(
            "\u{1b}[2m\u{1b}[23mType something else",
            &format!("\u{1b}[m{text}"),
        )
    }

    #[test]
    fn reads_a_form_with_its_styles() {
        let mut pane = Fake::new(&[&preview::strip_ansi(COLOR), COLOR]);
        let asked = read(&mut pane).unwrap();
        assert_eq!(asked, Some(Asked::Form(form(COLOR))));
        let mut pane = Fake::new(&[DIALOG]);
        assert!(matches!(read(&mut pane).unwrap(), Some(Asked::Dialog(_))));
    }

    /// Rule: press only if the pane still shows the exact question.
    #[test]
    fn a_changed_question_gets_no_key() {
        let seen = Asked::Form(form(COLOR));
        for step in [Step::Choice(2), Step::Text("Teal".to_owned())] {
            let mut pane = Fake::new(&[TOPPINGS]);
            let out = answer(&mut pane, &seen, &step);
            assert!(!out.pressed, "{out:?}");
            assert_eq!(out.code(), 1);
            assert!(pane.sent.is_empty(), "{:?}", pane.sent);
        }
        // A box checked in between is a change too.
        let mut pane = Fake::new(&[CHECKED]);
        let out = answer(&mut pane, &Asked::Form(form(TOPPINGS)), &Step::Next);
        assert!(!out.pressed && pane.sent.is_empty());
        // A permission dialog too.
        let seen = Asked::Dialog(preview::dialog(DIALOG).unwrap());
        let mut pane = Fake::new(&[COLOR]);
        assert!(!answer(&mut pane, &seen, &Step::Choice(1)).pressed);
        assert!(pane.sent.is_empty());
    }

    #[test]
    fn a_digit_picks_a_choice_and_says_what_comes_next() {
        let mut pane = Fake::new(&[COLOR]).then(1, &[TOPPINGS]);
        let out = answer(&mut pane, &Asked::Form(form(COLOR)), &Step::Choice(3));
        assert_eq!(pane.sent, ["3"]);
        assert_eq!(out.message, "answered \"Blue\"");
        assert_eq!(out.code(), 0);
        assert_eq!(out.now, Some(Asked::Form(form(TOPPINGS))));
    }

    #[test]
    fn a_digit_on_boxes_toggles_and_checks_the_box() {
        let unchecked_ham = CHECKED.replacen("[✔]\u{1b}[m Ham", "[ ]\u{1b}[m Ham", 1);
        let seen = form(&unchecked_ham);
        assert_eq!(seen.choices[2].checked, Some(false));
        let mut pane = Fake::new(&[&unchecked_ham]).then(1, &[CHECKED]);
        let out = answer(&mut pane, &Asked::Form(seen.clone()), &Step::Choice(3));
        assert_eq!(
            (pane.sent.as_slice(), out.message.as_str()),
            (&["3".to_owned()][..], "checked \"Ham\"")
        );
        // The box did not change: not clear.
        let mut pane = Fake::new(&[&unchecked_ham]);
        let out = answer(&mut pane, &Asked::Form(seen), &Step::Choice(3));
        assert_eq!(out.code(), 3, "{out:?}");
    }

    #[test]
    fn next_moves_to_the_button_checks_then_presses_enter() {
        let on_next = include_str!("testdata/form3-on-next-claude-2.1.354-title-rule.txt");
        // The read after the moves has no styles here: put the open tab back.
        let on_next = on_next.replace(
            "  Ask  Color ✔   Toppings ✔   Size   Submit",
            "  Ask  Color ✔  \u{1b}[7m Toppings ✔ \u{1b}[m  Size   Submit",
        );
        let mut pane = StepThrough {
            pane: Fake::new(&[CHECKED]).then(1, &[&on_next]),
            later: Some((2, GONE.to_owned())),
        };
        let out = answer(&mut pane, &Asked::Form(form(CHECKED)), &Step::Next);
        assert_eq!(pane.pane.sent, ["Down Down Down Down", "Enter"]);
        assert_eq!(out.message, "pressed \"Next\"", "{out:?}");
    }

    /// A fake pane that switches to one more screen after `later.0` sends.
    struct StepThrough {
        pane: Fake,
        later: Option<(usize, String)>,
    }

    impl Pane for StepThrough {
        fn dump(&mut self, full: bool, ansi: bool) -> Result<String, String> {
            if let Some((sends, screen)) = &self.later
                && self.pane.sent.len() >= *sends
            {
                return Ok(screen.clone());
            }
            self.pane.dump(full, ansi)
        }
        fn send_keys(&mut self, keys: &[String]) -> Result<(), String> {
            self.pane.send_keys(keys)
        }
        fn write(&mut self, text: &str) -> Result<(), String> {
            self.pane.write(text)
        }
        fn pause(&mut self, time: Duration) {
            self.pane.pause(time)
        }
        fn now(&mut self) -> Instant {
            self.pane.now()
        }
    }

    /// Rule: Enter on "Next" only while the boxes are the ones seen. A box
    /// changed by hand during the moves gets no Enter.
    #[test]
    fn next_presses_no_enter_when_a_box_changed_during_the_moves() {
        let on_next = include_str!("testdata/form3-on-next-claude-2.1.354-title-rule.txt")
            .replace(
                "  Ask  Color ✔   Toppings ✔   Size   Submit",
                "  Ask  Color ✔  \u{1b}[7m Toppings ✔ \u{1b}[m  Size   Submit",
            )
            .replacen("[ ] Olives", "[✔] Olives", 1);
        let mut pane = Fake::new(&[CHECKED]).then(1, &[&on_next]);
        let out = answer(&mut pane, &Asked::Form(form(CHECKED)), &Step::Next);
        assert_eq!(pane.sent, ["Down Down Down Down"], "{out:?}");
        assert_eq!(out.code(), 3);
    }

    /// Rule: Enter on "Next" only once the cursor is on it.
    #[test]
    fn next_presses_no_enter_when_the_cursor_is_not_on_the_button() {
        let mut pane = Fake::new(&[CHECKED]);
        let out = answer(&mut pane, &Asked::Form(form(CHECKED)), &Step::Next);
        assert_eq!(pane.sent, ["Down Down Down Down"]);
        assert_eq!(out.code(), 3);
    }

    #[test]
    fn text_goes_into_the_empty_field_then_enter_once_it_shows() {
        let typed = with_text("Medium");
        assert_eq!(form(&typed).field, Field::Text("Medium".to_owned()));
        let size = form(EMPTY);
        let mut pane = StepThrough {
            pane: Fake::new(&[EMPTY]).then(1, &[&typed]),
            later: Some((2, GONE.to_owned())),
        };
        let out = answer(
            &mut pane,
            &Asked::Form(size),
            &Step::Text("Medium".to_owned()),
        );
        assert_eq!(pane.pane.sent, ["text:Medium", "Enter"]);
        assert_eq!(out.message, "answered \"Medium\"");
        assert_eq!(out.code(), 0);
    }

    /// The size question with the cursor on "Small": made from the real
    /// screen with the cursor on the empty field.
    fn on_small() -> String {
        preview::strip_ansi(EMPTY)
            .replace("  ❯ 3. ", "    3. ")
            .replace("    1. Small", "  ❯ 1. Small")
            .replace(
                "enter to submit · ctrl+g to edit in my-editor",
                "←/→ to switch · enter to select",
            )
            .replace("   Size   ", "  \u{1b}[7m Size \u{1b}[m  ")
    }

    /// Rule: text only into the empty field of that same question.
    #[test]
    fn no_text_into_a_field_that_is_not_empty_or_of_another_question() {
        let small = form(&on_small());
        assert_eq!(
            (small.cursor, &small.field),
            (FormCursor::Choice(0), &Field::Closed)
        );
        // The cursor moved to the field of the same question, but it shows
        // text: no text typed.
        let mut pane = Fake::new(&[&on_small()]).then(1, &[TEXT]);
        let out = answer(
            &mut pane,
            &Asked::Form(small.clone()),
            &Step::Text("Big".to_owned()),
        );
        assert_eq!(pane.sent, ["Down Down"], "{out:?}");
        assert_eq!(out.code(), 3);
        // The same, with an empty field: the text goes in.
        let mut pane = StepThrough {
            pane: Fake::new(&[&on_small()]).then(1, &[EMPTY]),
            later: Some((2, with_text("Big"))),
        };
        answer(
            &mut pane,
            &Asked::Form(small),
            &Step::Text("Big".to_owned()),
        );
        assert_eq!(pane.pane.sent[..2], ["Down Down", "text:Big"]);
        // The field holds text already.
        let mut pane = Fake::new(&[TEXT]);
        let out = answer(
            &mut pane,
            &Asked::Form(form(TEXT)),
            &Step::Text("Big".to_owned()),
        );
        assert!(!out.pressed && pane.sent.is_empty(), "{out:?}");
        assert_eq!(out.now, Some(Asked::Form(form(TEXT))));
        // The cursor moved to the field, but it shows text: no text typed.
        let seen = form(COLOR);
        let mut pane = Fake::new(&[COLOR]).then(1, &[&with_text("Old")]);
        let out = answer(
            &mut pane,
            &Asked::Form(seen.clone()),
            &Step::Text("Teal".to_owned()),
        );
        assert_eq!(pane.sent, ["Down Down Down"], "{out:?}");
        assert_eq!(out.code(), 3);
        // The cursor moved, but the form shows another question now.
        let mut pane = Fake::new(&[COLOR]).then(1, &[EMPTY]);
        let out = answer(
            &mut pane,
            &Asked::Form(seen),
            &Step::Text("Teal".to_owned()),
        );
        assert_eq!(pane.sent, ["Down Down Down"], "{out:?}");
    }

    /// Rule: Enter only when the field shows the text. The form can go
    /// away before: the text then sits in Claude's input box.
    #[test]
    fn no_enter_when_the_field_does_not_show_the_text() {
        for after in [GONE.to_owned(), with_text("Medi"), EMPTY.to_owned()] {
            let mut pane = Fake::new(&[EMPTY]).then(1, &[&after]);
            let out = answer(
                &mut pane,
                &Asked::Form(form(EMPTY)),
                &Step::Text("Medium".to_owned()),
            );
            assert_eq!(pane.sent, ["text:Medium"], "{out:?}");
            assert_eq!(out.code(), 3);
            assert!(out.message.contains("was not sent"), "{}", out.message);
        }
    }

    /// Rule: one line of printable text, at most MAX_TEXT.
    #[test]
    fn only_one_line_of_printable_text_is_typed() {
        for text in [
            "",
            "  ",
            "two\nlines",
            "esc\u{1b}[A",
            "tab\there",
            &"x".repeat(MAX_TEXT + 1),
        ] {
            assert!(check_text(text).is_err(), "{text:?}");
            let mut pane = Fake::new(&[EMPTY]);
            let out = answer(
                &mut pane,
                &Asked::Form(form(EMPTY)),
                &Step::Text(text.to_owned()),
            );
            assert!(!out.pressed && pane.sent.is_empty(), "{text:?}");
        }
        assert!(check_text(&"é".repeat(MAX_TEXT)).is_ok());
        assert!(check_text("-starts with a dash").is_ok());
    }

    /// Rule: never Esc. Only digits, Up, Down and Enter reach a pane.
    #[test]
    fn esc_and_other_keys_never_reach_the_pane() {
        for key in [
            "Esc", "Escape", "Ctrl c", "0", "10", "Tab", "Left", "Space", "x",
        ] {
            let mut pane = Fake::new(&[COLOR]);
            assert!(send(&mut pane, &[key.to_owned()]).is_err(), "{key}");
            assert!(pane.sent.is_empty(), "{key} was sent");
        }
        let mut pane = Fake::new(&[COLOR]);
        assert!(
            send(
                &mut pane,
                &["1".to_owned(), "Down".to_owned(), "Enter".to_owned()]
            )
            .is_ok()
        );
        assert!(type_text(&mut pane, "a\u{1b}").is_err());
        assert_eq!(pane.sent, ["1 Down Enter"]);
    }

    /// Rule: nothing is submitted on our own. A step that ends on the
    /// review tab stops there, and "Submit answers" is pressed only when
    /// asked for, like any choice.
    #[test]
    fn the_review_tab_is_never_submitted_on_our_own() {
        let mut pane = StepThrough {
            pane: Fake::new(&[EMPTY]).then(1, &[&with_text("Medium")]),
            later: Some((2, REVIEW.to_owned())),
        };
        let out = answer(
            &mut pane,
            &Asked::Form(form(EMPTY)),
            &Step::Text("Medium".to_owned()),
        );
        assert_eq!(pane.pane.sent, ["text:Medium", "Enter"]);
        assert_eq!(out.now, Some(Asked::Form(form(REVIEW))));
        let mut pane = Fake::new(&[REVIEW]).then(1, &[GONE]);
        let out = answer(&mut pane, &Asked::Form(form(REVIEW)), &Step::Choice(1));
        assert_eq!(pane.sent, ["1"]);
        assert_eq!(out.message, "answered \"Submit answers\"");
    }

    #[test]
    fn a_digit_never_goes_into_a_text_field() {
        // On the field, a digit would be typed: refused.
        let mut pane = Fake::new(&[EMPTY]);
        let out = answer(&mut pane, &Asked::Form(form(EMPTY)), &Step::Choice(1));
        assert!(!out.pressed && pane.sent.is_empty(), "{out:?}");
        // "Type something else" takes text, not a digit.
        let mut pane = Fake::new(&[COLOR]);
        let out = answer(&mut pane, &Asked::Form(form(COLOR)), &Step::Choice(4));
        assert!(!out.pressed && pane.sent.is_empty());
        // On a question with boxes, it is not supported.
        let mut pane = Fake::new(&[TOPPINGS]);
        let out = answer(&mut pane, &Asked::Form(form(TOPPINGS)), &Step::Choice(4));
        assert!(!out.pressed && pane.sent.is_empty());
    }

    /// After the key, a form that cockpit cannot read: say so.
    #[test]
    fn a_form_cockpit_cannot_read_after_the_key_says_so() {
        let unknown = COLOR.replacen("Ask ", "Xsk ", 1);
        assert_eq!(preview::form(&unknown), None);
        assert!(preview::ends_like_a_form(&unknown));
        let mut pane = Fake::new(&[COLOR]).then(1, &[&unknown]);
        let out = answer(&mut pane, &Asked::Form(form(COLOR)), &Step::Choice(2));
        assert_eq!(pane.sent, ["2"]);
        assert_eq!(
            out.message,
            "pressed, and it shows a form cockpit cannot read now, open the pane"
        );
        assert_eq!(out.code(), 3);
        assert_eq!(out.now, Some(Asked::UnknownForm));
    }

    /// The permission dialog messages are the ones the tree showed before
    /// forms.
    #[test]
    fn a_dialog_keeps_its_messages() {
        let dialog = preview::dialog(DIALOG).unwrap();
        let mut pane = Fake::new(&[DIALOG]);
        let out = answer(&mut pane, &Asked::Dialog(dialog.clone()), &Step::Choice(9));
        assert_eq!(out.message, "there is no choice 9");
        let mut pane = Fake::new(&[COLOR]);
        let out = answer(&mut pane, &Asked::Dialog(dialog.clone()), &Step::Choice(1));
        assert_eq!(
            out.message,
            "not answered: the question on screen changed, look again"
        );
        struct Broken;
        impl Pane for Broken {
            fn dump(&mut self, _: bool, _: bool) -> Result<String, String> {
                Err("no server".to_owned())
            }
            fn send_keys(&mut self, _: &[String]) -> Result<(), String> {
                panic!("a key was sent")
            }
            fn write(&mut self, _: &str) -> Result<(), String> {
                panic!("text was typed")
            }
            fn pause(&mut self, _: Duration) {}
        }
        let out = answer(&mut Broken, &Asked::Dialog(dialog), &Step::Choice(1));
        assert_eq!(out.message, "not answered, cannot read the pane: no server");
        assert_eq!(out.code(), 1);
    }

    /// A permission dialog answered, then a question form: it says so,
    /// and gives the form.
    #[test]
    fn a_form_after_a_dialog_is_the_next_question() {
        let dialog = preview::dialog(DIALOG).unwrap();
        let mut pane = Fake::new(&[DIALOG]).then(1, &[COLOR]);
        let out = answer(&mut pane, &Asked::Dialog(dialog.clone()), &Step::Choice(1));
        assert_eq!(
            out.message,
            format!(
                "answered \"{}\", and it asks something else now",
                dialog.choices[0]
            )
        );
        assert_eq!(out.now, Some(Asked::Form(form(COLOR))));
        assert_eq!(out.code(), 0);
    }

    /// A box pressed, then the question went: not clear, and it says so.
    #[test]
    fn a_toggle_whose_question_went_away_says_so() {
        for after in [GONE, COLOR] {
            let mut pane = Fake::new(&[CHECKED]).then(1, &[after]);
            let out = answer(&mut pane, &Asked::Form(form(CHECKED)), &Step::Choice(2));
            assert_eq!(pane.sent, ["2"]);
            assert_eq!(
                out.message,
                "pressed, but the question went away, look at the pane"
            );
            assert_eq!(out.code(), 3);
        }
    }

    /// A half drawn screen right after the text is read again, then the
    /// text shows and Enter goes.
    #[test]
    fn a_half_drawn_screen_after_the_text_is_read_again() {
        let typed = with_text("Medium");
        let half: String = typed.lines().take(20).collect::<Vec<_>>().join("\n");
        assert_eq!(preview::form(&half), None);
        let mut pane = StepThrough {
            pane: Fake::new(&[EMPTY]).then(1, &[&half, &typed]),
            later: Some((2, GONE.to_owned())),
        };
        let out = answer(
            &mut pane,
            &Asked::Form(form(EMPTY)),
            &Step::Text("Medium".to_owned()),
        );
        assert_eq!(pane.pane.sent, ["text:Medium", "Enter"], "{out:?}");
        assert_eq!(out.code(), 0);
    }

    /// The watch after a key stops starting reads SETTLE after the key,
    /// even when each read is slow.
    #[test]
    fn the_watch_ends_on_time_with_a_slow_pane() {
        for seen in [
            Asked::Form(form(COLOR)),
            Asked::Dialog(preview::dialog(DIALOG).unwrap()),
        ] {
            let screen = if matches!(seen, Asked::Form(_)) {
                COLOR
            } else {
                DIALOG
            };
            let mut pane = Fake::new(&[screen]);
            pane.read_time = Duration::from_secs(4);
            let out = answer(&mut pane, &seen, &Step::Choice(1));
            assert_eq!(out.code(), 3, "{out:?}");
            // The check before the key, then reads until 5 s after it.
            assert!(pane.clock < Duration::from_secs(16), "{:?}", pane.clock);
            assert!(pane.reads <= 6, "{} reads", pane.reads);
        }
    }

    /// One read with no question can be a half drawn screen: read again.
    #[test]
    fn one_read_with_no_question_is_read_again() {
        let mut pane = Fake::new(&[COLOR]).then(1, &[GONE, TOPPINGS]);
        let out = answer(&mut pane, &Asked::Form(form(COLOR)), &Step::Choice(3));
        assert_eq!(out.message, "answered \"Blue\"");
        assert_eq!(out.now, Some(Asked::Form(form(TOPPINGS))));
    }

    /// After the moves to Next, a half drawn screen is read again.
    #[test]
    fn a_half_drawn_screen_after_the_moves_is_read_again() {
        let on_next = include_str!("testdata/form3-on-next-claude-2.1.354-title-rule.txt").replace(
            "  Ask  Color ✔   Toppings ✔   Size   Submit",
            "  Ask  Color ✔  \u{1b}[7m Toppings ✔ \u{1b}[m  Size   Submit",
        );
        let half: String = on_next.lines().take(20).collect::<Vec<_>>().join("\n");
        let mut pane = StepThrough {
            pane: Fake::new(&[CHECKED]).then(1, &[&half, &on_next]),
            later: Some((2, GONE.to_owned())),
        };
        let out = answer(&mut pane, &Asked::Form(form(CHECKED)), &Step::Next);
        assert_eq!(pane.pane.sent, ["Down Down Down Down", "Enter"], "{out:?}");
    }

    /// A step refused while the pane still shows the question gives it
    /// back, so a script and the tree keep it.
    #[test]
    fn a_refused_step_keeps_the_question() {
        let mut pane = Fake::new(&[EMPTY]);
        let out = answer(&mut pane, &Asked::Form(form(EMPTY)), &Step::Choice(1));
        assert!(!out.pressed);
        assert_eq!(out.now, Some(Asked::Form(form(EMPTY))));
        // Changed: the question now on screen.
        let mut pane = Fake::new(&[TOPPINGS]);
        let out = answer(&mut pane, &Asked::Form(form(COLOR)), &Step::Choice(1));
        assert!(!out.pressed);
        assert_eq!(out.now, Some(Asked::Form(form(TOPPINGS))));
        let dialog = preview::dialog(DIALOG).unwrap();
        let mut pane = Fake::new(&[DIALOG]);
        let out = answer(&mut pane, &Asked::Dialog(dialog.clone()), &Step::Choice(9));
        assert_eq!(out.now, Some(Asked::Dialog(dialog)));
    }

    #[test]
    fn a_dialog_answers_as_before() {
        let dialog = preview::dialog(DIALOG).unwrap();
        let mut pane = Fake::new(&[DIALOG]).then(1, &[GONE]);
        let out = answer(&mut pane, &Asked::Dialog(dialog.clone()), &Step::Choice(1));
        assert_eq!(pane.sent, ["1"]);
        assert_eq!(out.message, format!("answered \"{}\"", dialog.choices[0]));
        let mut pane = Fake::new(&[DIALOG]);
        let out = answer(&mut pane, &Asked::Dialog(dialog), &Step::Choice(1));
        assert_eq!(out.message, "chose 1, but the question is still on screen");
        assert_eq!(out.code(), 3);
    }
}
