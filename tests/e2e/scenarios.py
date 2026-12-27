"""The end-to-end scenarios. Each one gets a fresh `World` that is set up but
not started, and raises `Failure` when a check does not hold.

To add one: write a function that takes the world, decorate it with
`@scenario`, and give it a one-line docstring. `office(w)` gives the usual
fake team; `w.start()` starts the session.
"""

from __future__ import annotations

import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import threading
import time
from collections.abc import Callable
from datetime import datetime, timedelta, timezone
from pathlib import Path

from fixture import DARK, ENV, GUIDE, OWNER, RATE, RETRY, office, pr_url, tag
from kit import REPO, Agent, Failure, Scene, World, flock, kdl, marked, open_pr

SCENARIOS: dict[str, Callable[[World], None]] = {}


def scenario(fn: Callable[[World], None]) -> Callable[[World], None]:
    SCENARIOS[fn.__name__] = fn
    return fn


def check(ok: object, what: str) -> None:
    if not ok:
        raise Failure(what)


def lines_between(screen: str, start: str, end: str) -> list[str]:
    """The screen lines from the one with `start` to the one with `end`."""
    lines = screen.splitlines()
    i = next(n for n, l in enumerate(lines) if start in l)
    j = next(n for n, l in enumerate(lines) if end in l)
    return lines[i : j + 1]


@scenario
def guard(w: World) -> None:
    """The guard refuses anything that could reach another session."""
    office(w)
    w.start()
    forbidden = [
        (["kill-all-sessions", "--yes"], {}),
        (["delete-all-sessions", "--yes"], {}),
        (["attach", "cockpit"], {}),
        (["kill-session", "cockpit"], {}),
        (["attach", "--create", "cockpit"], {}),
        (["attach", "--create", w.session, "cockpit"], {}),
        (["delete-session", "--force", "cockpit"], {}),
        (["delete-session", "--force", w.session, "cockpit"], {}),
        (["--session", "cockpit", "action", "close-pane"], {}),
        (["--session", w.session, "kill-all-sessions"], {}),
        (["action", "switch-session", "cockpit"], {"ZELLIJ_SESSION_NAME": w.session}),
        (["action", "close-pane"], {"ZELLIJ_SESSION_NAME": "cockpit"}),
        (["list-sessions"], {"ZELLIJ_SOCKET_DIR": "/tmp"}),
        # Inside the test session, a session named another way is refused.
        (
            ["--session=cockpit", "action", "close-pane"],
            {"ZELLIJ_SESSION_NAME": w.session},
        ),
        (["-scockpit", "action", "close-pane"], {"ZELLIJ_SESSION_NAME": w.session}),
    ]
    for args, env in forbidden:
        out = w.run(["zellij", *args], **env)
        check(
            out.returncode == 1 and "e2e guard: blocked" in out.stderr,
            f"the guard let through: zellij {' '.join(args)}",
        )
        w.expected_blocked.append(" ".join(args))
    check(
        w.blocked() == w.expected_blocked,
        f"BLOCKED lines differ: {w.blocked()} != {w.expected_blocked}",
    )

    # The world sees only its own session, and the login shell that `n`
    # and `R` use finds the world's zellij and claude.
    sessions = w.run(["zellij", "list-sessions", "--short", "--no-formatting"]).stdout
    check(sessions.split() == [w.session], f"other sessions are visible: {sessions!r}")
    found = w.run(["bash", "-lc", "command -v zellij claude gh"]).stdout.split()
    want = [str(w.bin / n) for n in ["zellij", "claude", "gh"]]
    check(found == want, f"the login shell finds {found}, not {want}")


@scenario
def tree_groups_by_repo(w: World) -> None:
    """The tree lists every fake agent, grouped by repo, with its state."""
    office(w)
    w.start()
    screen = w.wait_screen("5 agents · 1 needs you")
    for repo in ["copperfox-api", "mossgate-web", "driftnote-cli", "ashgrove-docs"]:
        check(
            re.search(rf"─ {repo}  ~/code/{repo}", screen),
            f"no repo line for {repo}",
        )
    # Repos that need you come first, and each pane sits under its repo.
    block = lines_between(screen, "─ copperfox-api", "Read the storage client")
    text = "\n".join(block)
    for want in [
        RATE,
        "needs you: permission prompt",
        RETRY,
        "working: Running cargo test",
        "↳ Read the storage client",
    ]:
        check(want in text, f"{want!r} is not under copperfox-api:\n{text}")
    check(
        screen.index("─ copperfox-api") < screen.index("─ mossgate-web"),
        "the repo that needs you is not first",
    )
    check(f"{DARK}" in screen and "done, not seen yet" in screen, "no done pane")
    check("working: Editing src/config.rs" in screen, "no working driftnote pane")
    check(GUIDE in screen and "idle · " in screen, "no idle pane")


@scenario
def deleted_folder_made_again(w: World) -> None:
    """A repo folder removed and made again: its agents still group under
    the repo. Linux gives their folder as "... (deleted)"."""
    office(w)
    w.start()
    w.wait_screen("5 agents · 1 needs you")
    shutil.rmtree(w.code / "copperfox-api")
    w.repo("copperfox-api")
    # zellij reads the folder from /proc, so it gets the suffix.
    w.wait(
        lambda: any(
            (p.get("pane_cwd") or "").endswith("copperfox-api (deleted)")
            for p in w.agent_panes()
        ),
        10,
        'zellij to give "copperfox-api (deleted)" as a pane folder',
    )
    tree = once(w)
    check("(deleted)" not in tree, f"the tree shows the suffix:\n{tree}")
    block = lines_between(tree, "─ copperfox-api", RETRY)
    check(
        re.search(r"─ copperfox-api  ~/code/copperfox-api", block[0]),
        f"no repo line for copperfox-api:\n{tree}",
    )
    check(RATE in "\n".join(block), f"{RATE!r} is not under copperfox-api:\n{tree}")
    w.wait(
        lambda: "(deleted)" not in w.screen()
        and re.search(r"─ copperfox-api  ~/code/copperfox-api", w.screen()),
        10,
        "the tree on screen to drop the suffix",
    )


@scenario
def filter_panes(w: World) -> None:
    """`/` filters the panes as you type; Esc clears the filter."""
    office(w)
    w.start()
    w.type("/")
    w.type("drift")
    screen = w.wait_match(r"/drift\s+1 of 5")
    check(ENV in screen, "the matching pane is gone")
    check(RETRY not in screen and GUIDE not in screen, "other panes still show")
    check("5 agents" in screen, "the top line no longer counts every pane")
    w.keys("BSpace", "BSpace", "BSpace", "BSpace", "BSpace")
    w.type("copperfox")
    screen = w.wait_match(r"/copperfox\s+2 of 5")
    check(
        RETRY in screen and RATE in screen and ENV not in screen,
        "the filter on the repo name is wrong",
    )
    w.keys("Escape")
    w.wait(
        lambda: GUIDE in w.screen() and "of 5" not in w.screen(),
        10,
        "Esc to clear the filter",
    )


@scenario
def enter_jumps(w: World) -> None:
    """Enter jumps to the selected pane's tab and focuses it."""
    office(w)
    w.start()
    w.select("Rewrite")
    w.keys("Enter")
    w.wait(lambda: w.tab_name() == "ashgrove-docs", 10, "the jump to ashgrove-docs")
    w.wait_screen("The guide now covers Homebrew")
    check(w.pane(GUIDE)["is_focused"], "the pane is not focused")


@scenario
def close_pane(w: World) -> None:
    """`x` asks first: `n` keeps the pane, `y` closes it."""
    office(w)
    w.start()
    w.select("Dark mode")
    pane = w.pane(DARK)["id"]
    question = (
        f'close "{DARK}" and stop its claude? It is the last pane of tab mossgate-web'
    )
    w.type("x")
    w.wait_screen(question)
    w.type("n")
    w.wait_screen(f'kept "{DARK}"')
    check(
        any(p["id"] == pane for p in w.panes() if not p["is_plugin"]),
        "n closed the pane",
    )
    w.type("x")
    w.wait_screen(question)
    w.type("y")
    w.wait(
        lambda: not any(p["id"] == pane for p in w.panes() if not p["is_plugin"]),
        10,
        "the pane to close",
    )
    w.wait_screen(f'closed "{DARK}" and its tab mossgate-web')
    check(
        "mossgate-web"
        not in [t["name"] for t in json.loads(w.zellij("list-tabs", "--json"))],
        "the tab is still open",
    )
    w.wait(lambda: "4 agents" in w.screen(), 10, "the tree to count 4 agents")


@scenario
def new_conversation(w: World) -> None:
    """`n` opens a new tab with a new claude in the selected row's repo."""
    office(w)
    w.start()
    w.select("Rewrite")
    before = len(w.claude_starts())
    w.type("n")
    w.wait(lambda: len(w.claude_starts()) > before, 10, "a new claude to start")
    start = w.claude_starts()[-1]
    check(f"cwd={w.code / 'ashgrove-docs'} " in start, f"wrong folder: {start}")
    check(start.endswith("argv=[claude]"), f"wrong command: {start}")
    w.wait(
        lambda: w.tab_name() == "ashgrove-docs" and "new conversation" in w.screen(),
        10,
        "the new tab to show",
    )
    check(
        len(
            [
                t
                for t in json.loads(w.zellij("list-tabs", "--json"))
                if t["name"] == "ashgrove-docs"
            ]
        )
        == 2,
        "no second ashgrove-docs tab",
    )


@scenario
def resume_conversation(w: World) -> None:
    """`R` lists past conversations, newest first; Enter resumes one.

    The running conversations are left out of the list."""
    office(w)
    w.start()
    w.select("Retry uploads")
    w.type("R")
    screen = w.wait_screen("Move auth tokens to the keyring")
    titles = [
        "Move auth tokens to the keyring",
        "Flaky upload test on CI",
        "Add OpenAPI docs for the billing routes",
    ]
    where = [screen.find(t) for t in titles]
    check(
        all(i >= 0 for i in where) and where == sorted(where),
        f"the list is not newest first:\n{screen}",
    )
    check("Fix the broken links" not in screen, "another repo's conversation shows")
    listed = screen[screen.find("Move auth tokens") :]
    check(RETRY not in listed, "a running conversation is listed")
    w.keys("Down")
    w.keys("Enter")
    w.wait(lambda: "--resume" in "".join(w.claude_starts()), 10, "claude --resume")
    start = w.claude_starts()[-1]
    check(
        start.endswith("argv=[claude] [--resume] [c-21bd]"), f"wrong command: {start}"
    )
    check(f"cwd={w.code / 'copperfox-api'} " in start, f"wrong folder: {start}")
    w.wait(lambda: "resumed conversation c-21bd" in w.screen(), 10, "the resumed tab")


@scenario
def answer_dialog(w: World) -> None:
    """`→` shows the permission question; a digit answers it in the pane.

    The first session has no name, so the cancel line is the last line. The
    second has a name, so a rule with it sits under the dialog, and over
    the input box once the dialog is gone."""
    office(w)
    guide = next(a for t in w.tabs for a in t.agents if a.scene.title == GUIDE)
    guide.scene.dialog = "Bash command"
    guide.scene.body = ["mdbook build", "Build the guide"]
    guide.scene.question = "Do you want to proceed?"
    guide.scene.choices = ["Yes", "No"]
    guide.scene.name = "Install guide work"
    w.start()
    w.select("Rate limit")
    # The preview title says the pane waits on a question.
    w.wait_match(r"copperfox-api · copperfox-api · → answer")
    w.keys("Right")
    screen = w.wait_screen("↑↓ choose · enter or 1-9 answer · ← back")
    check("Do you want to proceed?" in screen, "the question is not shown")
    check("cargo test --package api rate_limit" in screen, "the command is not shown")
    check("Yes, and don't ask again" in screen, "the choices are not shown")
    w.type("1")
    w.wait(
        lambda: "answered 1 Yes" in w.claude_log.read_text(),
        10,
        "the fake claude to get choice 1",
    )
    w.wait_screen('answered "Yes"')
    w.wait(
        lambda: "working: Running the command" in w.screen(),
        10,
        "the pane to work again",
    )
    w.clear_filter()
    w.select("Rewrite the install")
    w.wait_match(r"ashgrove-docs · ashgrove-docs · → answer")
    w.keys("Right")
    screen = w.wait_screen("↑↓ choose · enter or 1-9 answer · ← back")
    check("mdbook build" in screen, "the second command is not shown")
    w.type("1")
    w.wait(
        lambda: w.claude_log.read_text().count("answered 1 Yes") == 2,
        10,
        "the second fake claude to get choice 1",
    )
    input_box_is_cut(w, "Install guide work")


def input_box_is_cut(w: World, name: str) -> None:
    """After the answer, the named session draws its input box again. The
    preview leaves it out: the rule with the name, the prompt and the status
    lines."""
    screen = w.wait_screen("● Working…")
    check("fake status line" not in screen, "the preview shows the status lines")
    check(f"{name} ─" not in screen, "the preview shows the rule with the name")


@scenario
def answer_dialog_beside_a_panel(w: World) -> None:
    """`→` answers a dialog that has Claude Code's `/diff` side panel beside it.

    The panel draws a `│` at the end of every row. The preview leaves it out.
    The session has a name, so a rule with it sits under the dialog, and
    over the input box once the dialog is gone. The rule stops at the panel.
    It is wider than the preview, and keeps to one row there."""
    office(w)
    rate = next(a for t in w.tabs for a in t.agents if a.scene.title == RATE)
    rate.scene.panel = "No changes this session"
    rate.scene.name = "Rate limiter work"
    w.start()
    w.select("Rate limit")
    w.wait_match(r"copperfox-api · copperfox-api · → answer")
    # The title is on the top row and the rule near the bottom: zellij can
    # draw the title before the rest of the preview. Wait for the rule.
    def named_rule() -> str | None:
        screen = w.screen()
        return screen if re.search(r"─ Rate limiter work ─", screen) else None

    screen = w.wait(named_rule, 10, "the rule with the session's name on one row")
    check("No changes this session" not in screen, "the preview shows the panel")
    w.keys("Right")
    screen = w.wait_screen("↑↓ choose · enter or 1-9 answer · ← back")
    check("Do you want to proceed?" in screen, "the question is not shown")
    check("Yes, and don't ask again" in screen, "the choices are not shown")
    w.type("1")
    w.wait(
        lambda: "answered 1 Yes" in w.claude_log.read_text(),
        10,
        "the fake claude to get choice 1",
    )
    w.wait_screen('answered "Yes"')
    input_box_is_cut(w, "Rate limiter work")


# A question form with three questions: a choice, boxes, and a choice that
# gets typed text.
FORM = [
    ("form", "Color|Pick a color"),
    ("option", "Red|The color red."),
    ("option", "Blue|The color blue."),
    ("formmulti", "Toppings|Which toppings?"),
    ("option", "Cheese|Cheese topping."),
    ("option", "Ham|Ham topping."),
    ("option", "Olives|Olive topping."),
    ("form", "Size|Which size?"),
    ("option", "Small|A small pizza."),
    ("option", "Large|A large pizza."),
]
SUBMITTED = "form submitted Color=Blue Toppings=Cheese,Olives Size=Medium"


def form_office(w: World, form: list[tuple[str, str]]) -> Agent:
    """The office, with the install guide's agent on a question form."""
    office(w)
    guide = next(a for t in w.tabs for a in t.agents if a.scene.title == GUIDE)
    guide.scene.form = form
    guide.scene.name = "Pizza order"
    return guide


def keys_typed(w: World) -> list[str]:
    """The keys the fake claudes got, as `typed <hex>` lines."""
    return [l.split(" typed ", 1)[1] for l in w.claude_log.read_text().splitlines() if " typed " in l]


def enter_count(w: World) -> int:
    """How many Enter keys the fake claudes got. The terminal can turn
    Enter into a newline, so both count."""
    return sum(k in ("0a", "0d") for k in keys_typed(w))


def cue(w: World, session: str, keys: list[tuple[str, str]]) -> None:
    """Play a cue in the fake claude of `session`, and wait for it."""
    sessions = w.home / ".claude" / "sessions"
    pid = next(
        int(f.stem)
        for f in sessions.glob("*.json")
        if json.loads(f.read_text()).get("sessionId") == session
    )
    played = w.claude_log.read_text().count(f"cue {session}")
    (w.root / "cues").mkdir(exist_ok=True)
    (w.root / "cues" / session).write_text("".join(f"{k} {v}\n" for k, v in keys))
    os.kill(pid, signal.SIGUSR1)
    w.wait(
        lambda: w.claude_log.read_text().count(f"cue {session}") > played,
        10,
        "the fake claude to play the cue",
    )


def open_form(w: World) -> str:
    """Select the agent with the form, and open it with →."""
    w.select("Rewrite the install")
    w.wait_match(r"ashgrove-docs · ashgrove-docs · → answer")
    w.keys("Right")
    return w.wait_screen("Question 1 of 3 · Color")


@scenario
def answer_form(w: World) -> None:
    """`→` answers a question form one step at a time, up to "Submit answers".

    A digit picks a color, digits check two boxes, → presses "Next", and
    "Type something else" types the size. The review tab waits: only 1
    submits, and nothing presses Esc."""
    form_office(w, FORM)
    w.start()
    screen = open_form(w)
    check("Pick a color" in screen, "the question is not shown")
    check("The color blue." in screen, "the descriptions are not shown")
    w.type("2")
    screen = w.wait_screen("Question 2 of 3 · Toppings")
    check('answered "Blue"' in screen, "the tree does not say what it answered")
    w.type("1")
    w.wait_screen('checked "Cheese"')
    w.type("3")
    w.wait_screen('checked "Olives"')
    screen = w.wait_screen("[✔] Olives")
    check("[✔] Cheese" in screen and "[ ] Ham" in screen, "the boxes are wrong")
    w.keys("Right")
    w.wait_screen("Question 3 of 3 · Size")
    w.type("3")
    w.wait_screen("type your answer · enter send")
    w.type("Medium")
    w.wait_screen("Medium▏")
    w.keys("Enter")
    screen = w.wait_screen("Your answers")
    check("Size:      Medium" in screen, "the review tab does not show the text")
    check(SUBMITTED not in w.claude_log.read_text(), "the form was submitted on its own")
    w.type("1")
    w.wait(lambda: SUBMITTED in w.claude_log.read_text(), 10, "the form to be submitted")
    w.wait_screen('answered "Submit answers"')
    log = w.claude_log.read_text()
    check("form cancelled" not in log, "the form was cancelled")
    typed = keys_typed(w)
    check("1b" in typed, f"no arrow reached the pane: {typed}")
    check(
        all(typed[i + 1 : i + 2] == ["5b42"] for i, k in enumerate(typed) if k == "1b"),
        f"Esc reached the pane: {typed}",
    )


@scenario
def answer_form_stale(w: World) -> None:
    """A form that changed after `→` read it gets no key: "not answered"."""
    form_office(w, FORM)
    w.start()
    open_form(w)
    cue(w, "c-live-e", [("form", "Color|Pick a colour"), ("option", "Red|"), ("option", "Blue|")])
    before = keys_typed(w)
    w.type("2")
    screen = flat(w.wait_screen("not answered"))
    check("the question on screen changed" in screen, f"wrong message: {screen}")
    time.sleep(1)
    check(keys_typed(w) == before, f"a key reached the pane: {keys_typed(w)}")


@scenario
def answer_form_stale_text(w: World) -> None:
    """The form goes away while its text is typed: Enter is not pressed,
    and the tree says the text was not sent."""
    form_office(w, FORM + [("formvanish", "")])
    w.start()
    open_form(w)
    w.type("2")
    w.wait_screen("Question 2 of 3 · Toppings")
    w.type("1")
    w.wait_screen('checked "Cheese"')
    w.keys("Right")
    w.wait_screen("Question 3 of 3 · Size")
    w.type("3")
    w.wait_screen("type your answer · enter send")
    w.type("Medium")
    enters = enter_count(w)
    # "Next" pressed Enter: the count sees Enter.
    check(enters > 0, f"no Enter in the log: {keys_typed(w)}")
    w.keys("Enter")
    screen = flat(w.wait_screen("was not sent", timeout=15))
    check("Claude's input box" in screen, f"wrong message: {screen}")
    time.sleep(1)
    check(enter_count(w) == enters, "Enter reached the pane")
    medium = " ".join(f"{b:02x}" for b in b"Medium")
    check(medium in " ".join(keys_typed(w)), f"the text was not typed: {keys_typed(w)}")


@scenario
def answer_form_commands(w: World) -> None:
    """`cockpit-tree question` and `cockpit-tree answer --seen <id>` answer a
    form; an old id presses nothing and exits with 1."""
    form_office(w, FORM)
    w.start()
    pane = str(w.pane(GUIDE)["id"])
    tree = str(w.bin / "cockpit-tree")

    def question() -> dict:
        out = w.run([tree, "question", w.session, pane])
        check(out.returncode == 0, f"question failed: {out.stderr}")
        return json.loads(out.stdout)

    def answer(seen: str, *step: str) -> tuple[int, dict]:
        out = w.run([tree, "answer", w.session, pane, "--seen", seen, *step])
        return out.returncode, json.loads(out.stdout)

    asked = w.wait(lambda: question(), 10, "the form to show")
    check(asked["lines"] == ["Pick a color"], f"wrong question: {asked}")
    check(asked["form"]["question"] == 1 and asked["form"]["questions"] == 3, f"{asked}")
    check(asked["free_text"], "the question takes no text")
    code, out = answer(asked["id"], "2")
    check(code == 0 and out["message"] == 'answered "Blue"', f"{code} {out}")
    check(out["question"]["form"]["question"] == 2, f"not on question 2: {out}")
    before = keys_typed(w)
    code, old = answer(asked["id"], "2")
    check(code == 1 and not old["pressed"], f"an old id answered: {code} {old}")
    # Text that looks like a flag of the tree is text.
    code, flag = answer(asked["id"], "--text", "--open-ready")
    check(code == 1 and not flag["pressed"], f"a flag as text: {code} {flag}")
    check(keys_typed(w) == before, "a key reached the pane with an old id")
    toppings = out["question"]
    code, out = answer(toppings["id"], "1")
    check(code == 0 and out["message"] == 'checked "Cheese"', f"{code} {out}")
    code, out = answer(out["question"]["id"], "3")
    check(code == 0, f"{code} {out}")
    code, out = answer(out["question"]["id"], "--next")
    check(code == 0 and out["question"]["form"]["question"] == 3, f"{code} {out}")
    code, out = answer(out["question"]["id"], "--text", "Medium")
    check(code == 0 and out["question"]["form"]["review"], f"{code} {out}")
    check(SUBMITTED not in w.claude_log.read_text(), "the form was submitted on its own")
    code, out = answer(out["question"]["id"], "1")
    check(code == 0 and out["question"] is None, f"{code} {out}")
    check(SUBMITTED in w.claude_log.read_text(), "the answers did not reach claude")


def flat(screen: str) -> str:
    """The screen as one line: no pane frame, one space between words. A
    message that wraps over several rows reads as one."""
    rows = [row.strip().strip("│").strip() for row in screen.splitlines()]
    return " ".join(" ".join(rows).split())


@scenario
def tree_read_errors(w: World) -> None:
    """When zellij cannot be run or read, the tree says why, and recovers.

    `--once` and `--json` fail with the same reason."""
    office(w)
    # A narrow pane, as a popup: the reason must not be cut off.
    w.size = (80, 30)
    # The tree's PATH: no zellij, only what the tree and the fakes below
    # use. The guard logs the time with `date`.
    tree_bin = w.root / "tree-bin"
    tree_bin.mkdir()
    for tool in ["git", "date", "sleep"]:
        found = shutil.which(tool)
        check(found, f"no {tool} on PATH")
        (tree_bin / tool).symlink_to(found)
    w.tree_path = str(tree_bin)
    w.start(tree=False)
    fake = tree_bin / "zellij"

    def put(script: str, mode: int = 0o755) -> None:
        """Swap the tree's `zellij` in one rename, since the tree may run it
        now. Then `r` asks the tree to read again at once."""
        tmp = tree_bin / ".zellij.new"
        tmp.write_text("#!/bin/sh\n" + script)
        tmp.chmod(mode)
        tmp.replace(fake)
        w.type("r")

    def shows(reason: str, timeout: float = 15) -> None:
        w.wait(lambda: reason in flat(w.screen()), timeout, f"{reason!r} on screen")
        check(
            "reading the zellij sessions" not in w.screen(),
            "the tree still says it is reading",
        )
        check("no coding agent" not in w.screen(), "the tree says no agent runs")

    def once(reason: str) -> None:
        out = w.run([str(w.bin / "cockpit-tree"), "--once"], PATH=str(tree_bin))
        check(
            out.returncode == 1 and reason in out.stderr,
            f"--once: exit {out.returncode}, stderr {out.stderr!r}",
        )
        out = w.run([str(w.bin / "cockpit-tree"), "--json"], PATH=str(tree_bin))
        report = json.loads(out.stdout)
        messages = [e["message"] for e in report["errors"]]
        check(
            out.returncode == 1 and any(reason in m for m in messages),
            f"--json: exit {out.returncode}, errors {messages}",
        )

    # No zellij on PATH at all.
    shows("zellij not found on PATH")
    once("zellij not found on PATH")

    # A zellij that is not executable.
    put("exit 0\n", mode=0o644)
    shows("Permission denied")
    once("Permission denied")

    # A zellij that fails, and says why.
    put("echo 'fake zellij: no server answers' >&2\nexit 1\n")
    shows("fake zellij: no server answers")

    # A zellij that fails without a word.
    put("exit 3\n")
    shows("exit status: 3")
    once("exit status: 3")

    # It lists the session, but cannot read its panes.
    put(
        f'case "$1" in list-sessions) echo "{w.session}"; exit 0 ;; esac\n'
        "echo 'fake zellij: the session does not answer' >&2\nexit 1\n"
    )
    shows(f"cannot read session {w.session}")
    shows("the session does not answer")
    once("the session does not answer")

    # A zellij that never answers.
    put("exec sleep 60\n")
    shows("no answer after 5s", timeout=20)

    # Once zellij works again, the tree shows the agents.
    link = tree_bin / ".zellij.link"
    link.symlink_to(w.bin / "zellij")
    link.replace(fake)
    w.type("r")
    w.wait(lambda: "5 agents" in w.screen(), 20, "the tree to list every agent")


def poke(w: World) -> None:
    """Make every PR tag due now: refresh skips a tag checked less than a
    minute ago. Under cockpit-pr's own lock, so no write is lost."""
    prs = w.cache / "zellij-cockpit" / "prs"
    with flock(prs / ".lock"):
        for path in prs.glob("*.json"):
            data = json.loads(path.read_text())
            data["checked_at"] = 0
            # A new file renamed over the old one, like pr::save: the tree
            # reads these files without the lock.
            tmp = path.with_name(f".{path.name}.poke")
            tmp.write_text(json.dumps(data))
            tmp.chmod(0o600)
            tmp.replace(path)


def events(w: World) -> list[dict]:
    """The events the fake notify hook got. A hook may be mid-write."""
    try:
        return [
            json.loads(l) for l in w.notify_log.read_text().splitlines() if l.strip()
        ]
    except json.JSONDecodeError as e:
        raise Failure(f"the notify log is not JSON lines yet: {e}") from e


@scenario
def pr_tags_and_notify(w: World) -> None:
    """`gh pr create` tags the pane, badges follow, the hook gets the JSON.

    A merge gives the pane its name back and removes the tag file."""
    office(w)
    w.start()
    url = pr_url("ashgrove-docs", 212)
    w.pr_answer(212, ci="PENDING")
    tag(w, GUIDE, "ashgrove-docs", 212)
    pane = w.pane(GUIDE)["id"]
    title = lambda: w.pane(GUIDE)["title"]
    # The watcher checks the new PR at once. The first check sends nothing.
    w.wait(lambda: title() == f"#212 CI… · {GUIDE}", 15, "the CI… badge")
    w.wait_screen(f"PR #212 CI…  {url}")
    check(events(w) == [], f"the first check sent events: {events(w)}")

    w.pr_answer(212, ci="FAILURE", threads=1)
    poke(w)
    w.run(["cockpit-pr", "refresh"], timeout=60)
    w.wait(lambda: title() == f"#212 CI✗ 💬1 · {GUIDE}", 15, "the CI✗ badge")
    w.wait(lambda: len(events(w)) == 2, 15, "two notify events")
    got = {e["event"]: e for e in events(w)}
    want = {
        "number": 212,
        "url": url,
        "repo": "fernlight-labs/ashgrove-docs",
        "badges_before": "CI…",
        "badges_now": "CI✗ 💬1",
        "session": w.session,
        "tab": "ashgrove-docs",
        "pane_id": pane,
        "pane_title": GUIDE,
    }
    check(set(got) == {"ci_failed", "new_comments"}, f"wrong events: {list(got)}")
    for key, value in want.items():
        check(
            got["ci_failed"].get(key) == value,
            f"ci_failed {key} is {got['ci_failed'].get(key)!r}, not {value!r}",
        )
    check(
        got["ci_failed"]["message"] == "PR #212 in ashgrove-docs: CI failed",
        f"message: {got['ci_failed']['message']!r}",
    )

    w.pr_answer(212, state="MERGED")
    poke(w)
    w.run(["cockpit-pr", "refresh"], timeout=60)
    w.wait(lambda: title() == GUIDE, 15, "the pane name to come back")
    # The title comes from the fake claude again, not from a name we set:
    # a name set now would freeze it.
    check(
        f"name={kdl(GUIDE)}" not in w.zellij("dump-layout"),
        "the pane got a fixed name",
    )
    w.wait(lambda: len(events(w)) == 3, 15, "the merged event")
    merged = events(w)[-1]
    check(
        merged["event"] == "merged" and merged["badges_now"] == "",
        f"wrong last event: {merged}",
    )
    tags = list((w.cache / "zellij-cockpit" / "prs").glob("*.json"))
    check(tags == [], f"the tag file stays: {tags}")
    w.wait_gone("PR #212")


@scenario
def pr_keeps_hand_name(w: World) -> None:
    """A pane named by hand gets that name back once its PR is merged."""
    office(w)
    w.start()
    # Name the pane by hand, with the keys: Ctrl+p, then c, then the name.
    w.zellij("go-to-tab-name", "ashgrove-docs")
    w.wait(lambda: w.tab_name() == "ashgrove-docs", 10, "the ashgrove-docs tab")
    w.wait(lambda: w.pane(GUIDE)["is_focused"], 10, "the pane to have focus")
    pane = w.pane(GUIDE)["id"]
    w.keys("C-p")
    w.type("c")
    w.type("Fix camera")
    w.keys("Enter")

    def title() -> str:
        return next(
            p["title"] for p in w.panes() if p["id"] == pane and not p["is_plugin"]
        )

    w.wait(lambda: title() == "Fix camera", 10, "the name set by hand")

    w.pr_answer(212, ci="PENDING")
    tag(w, "Fix camera", "ashgrove-docs", 212)
    w.wait(lambda: title() == "#212 CI… · Fix camera", 15, "the CI… badge")

    w.pr_answer(212, state="MERGED")
    poke(w)
    w.run(["cockpit-pr", "refresh"], timeout=60)
    w.wait(
        lambda: not list((w.cache / "zellij-cockpit" / "prs").glob("*.json")),
        15,
        "the tag file to go",
    )
    # The fake claude still sets its own title: only the name set by hand
    # can show "Fix camera".
    check(title() == "Fix camera", f"the pane shows {title()!r}, not 'Fix camera'")


def opened(w: World) -> list[str]:
    """The URLs the fake xdg-open got, in order."""
    return [
        l.split(" ", 1)[1]
        for l in w.open_log.read_text().splitlines()
        if l.startswith("xdg-open ")
    ]


def ready_prs(w: World) -> None:
    """Tag two PRs that are ready to merge: #482 and #57. copperfox-api
    needs you, so the tree shows #482 before #57."""
    w.pr_answer(482, ci="SUCCESS", review="APPROVED")
    w.pr_answer(57, ci="SUCCESS", review="APPROVED")
    tag(w, RETRY, "copperfox-api", 482)
    tag(w, ENV, "driftnote-cli", 57)
    check_now(w)


def check_now(w: World) -> None:
    """Ask gh about the new tags now. A watcher that already runs would
    only check them on its next round."""
    w.run(["cockpit-pr", "refresh"], timeout=60)


@scenario
def open_ready_key(w: World) -> None:
    """`O` opens the next PR ready to merge, in tree order, and cycles.

    `✓ready` is green, and `PR #57` is part of the PR's link."""
    office(w)
    # An 80-column terminal: the footer must still say what `O` opened.
    w.size = (80, 30)
    w.start()
    # Hide the preview, so every row of the tree fits on screen.
    w.type("p")
    w.pr_answer(131, ci="FAILURE")
    tag(w, DARK, "mossgate-web", 131)
    check_now(w)
    w.wait_screen("PR #131 CI✗", 15)
    w.type("O")
    w.wait_screen("no PR is ready to merge")
    check(opened(w) == [], f"O opened a PR that is not ready: {opened(w)}")

    ready_prs(w)
    w.wait(
        lambda: all(f"PR #{n} CI✓ ✓ready" in w.screen() for n in [482, 57]),
        15,
        "two ready PRs in the tree",
    )
    first, second = pr_url("copperfox-api", 482), pr_url("driftnote-cli", 57)
    for n, (url, says) in enumerate(
        [
            (first, "opened #482 copperfox-api, 1 of 2 ready"),
            (second, "opened #57 driftnote-cli, 2 of 2 ready"),
            (first, "opened #482 copperfox-api, 1 of 2 ready"),
        ]
    ):
        w.type("O")
        w.wait(lambda n=n: len(opened(w)) == n + 1, 10, f"open number {n + 1}")
        check(opened(w)[-1] == url, f"O opened {opened(w)[-1]}, not {url}")
        w.wait_screen(says)

    # The badge is green, and the label `PR #57` is a link to the PR.
    colored = w.tmux("capture-pane", "-p", "-e", "-t", "main")
    # The URL on screen is cut at 80 columns, after "/pull".
    row = next((l for l in colored.splitlines() if "driftnote-cli/pull" in l), colored)
    check(
        # Green as tmux writes it: 32, or 38;5;2 for color 2.
        re.search(r"\x1b\[(?:[0-9;]*;)?(?:32|38;5;2)m✓ready", row),
        f"✓ready is not green: {row!r}",
    )
    label = re.search(r"\x1b\]8;[^;]*;([^\x1b]*)\x1b\\(?:\x1b\[[0-9;]*m)*P", row)
    check(label and label.group(1) == second, f"PR #57 is not a link: {row!r}")


@scenario
def open_ready_shortcut(w: World) -> None:
    """Alt r, as cockpit-setup binds it, opens the PR ready to merge.

    None: the popup says so. One: it opens, and the popup closes. Several:
    the popup lists only the ready PRs, and `o` opens the selected one.
    `m` opens its map page there, and the popup stays."""
    office(w)
    settings = w.config / "zellij-cockpit"
    settings.mkdir(parents=True, exist_ok=True)
    (settings / "config.kdl").write_text(
        'map_url "http://localhost:8080/map/{repo}/{number}"\n'
    )
    # A narrow terminal: the popup is only 72 columns wide.
    w.size = (80, 30)
    plugins = w.home / ".config" / "zellij" / "plugins"
    plugins.mkdir(parents=True)
    # What `just install` puts there. Setup checks they are all in place.
    for name in ["cockpit-tree", "cockpit-pr", "cockpit-helper", "cockpit-restart"]:
        shutil.copy2(w.bin / name, plugins / name)
    # The world draws zellij's own tab bar: the bar plugin is never loaded.
    (plugins / "zellij-cockpit.wasm").write_bytes(b"")
    setup = w.run(["cockpit-setup", "--yes"])
    check(setup.returncode == 0, f"cockpit-setup failed: {setup.stdout}{setup.stderr}")
    check(
        "bind Alt r to open the PR ready to merge" in setup.stdout,
        f"cockpit-setup did not bind Alt r: {setup.stdout}",
    )
    # Without a terminal, it says why instead of printing a tree.
    out = w.run(["cockpit-tree", "--open-ready"])
    check(
        out.returncode == 2 and "--open-ready needs a terminal" in out.stderr,
        f"--open-ready without a terminal: exit {out.returncode}, {out.stderr!r}",
    )
    w.start()

    def popup() -> list[dict]:
        return [
            p
            for p in w.panes()
            if p.get("is_floating") and not p["is_plugin"] and not p.get("exited")
        ]

    def alt_r() -> None:
        w.keys("M-r")
        w.wait(popup, 10, "the popup to open")

    # Setup adds Alt r in a block of its own: Alt t still works.
    w.keys("M-t")
    w.wait(popup, 10, "Alt t to open the tree")
    w.type("q")
    w.wait(lambda: not popup(), 10, "the tree popup to close")

    # No PR is ready: the popup shows the tree, and says so.
    alt_r()
    w.wait_screen("no PR is ready to merge")
    w.type("q")
    w.wait(lambda: not popup(), 10, "the popup to close")

    # One PR is ready: it opens, and the popup closes on its own. It can
    # close before a check sees it, so only the open and the close count.
    w.pr_answer(57, ci="SUCCESS", review="APPROVED")
    tag(w, ENV, "driftnote-cli", 57)
    check_now(w)
    w.wait(lambda: "✓ready" in w.pane(ENV)["title"], 15, "PR #57 to be ready")
    w.keys("M-r")
    w.wait(lambda: opened(w) == [pr_url("driftnote-cli", 57)], 10, "PR #57 to open")
    w.wait(lambda: not popup(), 10, "the popup to close once the PR opened")

    # Two PRs are ready: the popup lists only them, `o` opens the first.
    w.pr_answer(482, ci="SUCCESS", review="APPROVED")
    w.pr_answer(131, ci="FAILURE")
    tag(w, RETRY, "copperfox-api", 482)
    tag(w, DARK, "mossgate-web", 131)
    check_now(w)
    w.wait(lambda: "✓ready" in w.pane(RETRY)["title"], 15, "PR #482 to be ready")
    w.wait(lambda: "CI✗" in w.pane(DARK)["title"], 15, "PR #131 to fail")
    alt_r()
    screen = w.wait_screen("2 ready PRs · esc all")
    for want in ["PR #482 CI✓ ✓ready", "PR #57 CI✓ ✓ready"]:
        check(want in screen, f"{want!r} is not in the popup:\n{screen}")
    check("PR #131" not in screen, f"a PR that is not ready shows:\n{screen}")
    # `m` opens the map page of the selected PR, and the popup stays.
    w.type("m")
    want = "http://localhost:8080/map/copperfox-api/482"
    w.wait(lambda: len(opened(w)) == 2, 10, "the map to open")
    check(opened(w)[-1] == want, f"m opened {opened(w)[-1]}, not {want}")
    w.wait_screen(f"opened {want}")
    check(popup(), "the popup closed once the map opened")
    w.type("o")
    w.wait(lambda: len(opened(w)) == 3, 10, "the selected PR to open")
    check(
        opened(w)[-1] == pr_url("copperfox-api", 482),
        f"o opened {opened(w)[-1]}, not #482",
    )
    w.wait(lambda: not popup(), 10, "the popup to close once the PR opened")


def old_hook(state: str) -> dict:
    """An attention hook, as the cockpits older than zellij 0.46 wrote it."""
    return {
        "type": "command",
        "command": '[ -n "$ZELLIJ_PANE_ID" ] && command -v zellij >/dev/null 2>&1'
        f' && ( zellij pipe --name "cockpit::attention::{state}::$ZELLIJ_PANE_ID"'
        " >/dev/null 2>&1 & ) ; true",
    }


@scenario
def setup_removes_old_attention_hooks(w: World) -> None:
    """cockpit-setup shows the 3 old attention hooks as removals, writes
    nothing on `n`, and removes only them on `y`, with a backup."""
    hooks = json.loads((REPO / "assets" / "cockpit-hooks.json").read_text())["hooks"]
    refresh = hooks["Stop"][0]["hooks"][0]
    bash = hooks["PostToolUse"][0]
    waiting = {
        "type": "command",
        "command": '[ -x "$HOME/Work/Ori/waiting.py" ] && "$HOME/Work/Ori/waiting.py" hook; true',
    }
    prompt = {"matcher": "permission_prompt|elicitation_dialog", "hooks": [waiting]}

    def ask() -> dict:
        return {"matcher": "AskUserQuestion", "hooks": [waiting]}

    # The shape of a real settings.json, written in the style setup writes.
    settings = {
        "model": "opus",
        "hooks": {
            "UserPromptSubmit": [{"hooks": [old_hook("working"), waiting]}],
            "Notification": [{"hooks": [old_hook("waiting")]}, prompt],
            "Stop": [{"hooks": [old_hook("done"), waiting, refresh]}],
            "SessionEnd": [{"hooks": [waiting]}],
            "PreToolUse": [ask()],
            "PostToolUse": [ask(), bash],
            "PostToolUseFailure": [ask(), bash],
        },
        "theme": "dark",
    }
    path = w.home / ".claude" / "settings.json"
    before = json.dumps(settings, indent=2, ensure_ascii=False) + "\n"
    path.write_text(before)
    plugins = w.home / ".config" / "zellij" / "plugins"
    plugins.mkdir(parents=True)
    # What `just install` puts there. Setup writes nothing when one is missing.
    for name in ["cockpit-tree", "cockpit-pr", "cockpit-helper", "cockpit-restart"]:
        shutil.copy2(w.bin / name, plugins / name)
    (plugins / "zellij-cockpit.wasm").write_bytes(b"")

    question = "[y/N]"
    code, out = w.run_pty(["cockpit-setup"], prompt=question, answer="n")
    change = next((l for l in out.splitlines() if "settings.json:" in l), "")
    for event in ["UserPromptSubmit", "Notification", "Stop"]:
        want = f"remove the old {event} attention hook"
        check(want in change, f"{want!r} is not in the change line {change!r}:\n{out}")
    check("add the" not in change, f"setup adds a hook it should find: {change!r}")
    for state in ["working", "waiting", "done"]:
        line = "-" + " " * 12 + '"command": ' + json.dumps(old_hook(state)["command"])
        check(line in out.splitlines(), f"the diff does not remove the {state} hook:\n{out}")
    check("Remove them by hand" not in out, f"the old note is still there:\n{out}")
    check(code == 1 and "Nothing was written." in out, f"`n` did not stop setup: exit {code}\n{out}")
    check(path.read_text() == before, "settings.json changed after `n`")

    code, out = w.run_pty(["cockpit-setup"], prompt=question, answer="y")
    check(code == 0 and "Done." in out, f"setup failed on `y`: exit {code}\n{out}")
    after = path.read_text()
    check("cockpit::attention::" not in after, f"an old hook is left:\n{after}")
    want = json.loads(before)
    want["hooks"]["UserPromptSubmit"][0]["hooks"] = [waiting]
    want["hooks"]["Notification"] = [prompt]
    want["hooks"]["Stop"][0]["hooks"] = [waiting, refresh]
    got = json.loads(after)
    check(got == want, f"settings.json lost or changed more than the old hooks:\n{after}")
    check(list(got) == list(want), f"the keys moved: {list(got)}")
    check(list(got["hooks"]) == list(want["hooks"]), f"the events moved: {list(got['hooks'])}")
    backups = sorted(path.parent.glob("settings.json.cockpit-backup-*"))
    check(len(backups) == 1, f"backups: {backups}")
    check(backups[0].read_text() == before, "the backup does not hold the old text")

    out = w.run(["cockpit-setup", "--dry-run"])
    check(out.returncode == 0, f"dry run failed: {out.stdout}{out.stderr}")
    check(
        "settings.json:" not in out.stdout and "Nothing to do" in out.stdout,
        f"setup still finds something to do:\n{out.stdout}",
    )
    check(w.blocked() == [], f"the guard blocked: {w.blocked()}")


def select_pr(w: World, title: str, url: str) -> None:
    """Select the PR row under the pane `title`. `y` copies the selected
    PR's link, so its footer shows that the PR row is the one selected."""
    w.select(title)
    # The filter keeps one pane: its PR row is the last row.
    w.type("G")
    w.type("y")
    w.wait_screen(f"copied {url}")


@scenario
def map_key(w: World) -> None:
    """With `map_url` set, `m` opens the map page of the selected PR, where
    `o` opens the PR. A repo not in `map_repos` gets no map."""
    office(w)
    settings = w.config / "zellij-cockpit"
    settings.mkdir(parents=True, exist_ok=True)
    (settings / "config.kdl").write_text(
        'map_url "http://localhost:8080/map/{owner}/{repo}/{number}?pr={url}"\n'
        'map_repos "fernlight-labs/copperfox-api"\n'
    )
    w.start()
    w.wait_screen("o open PR · m map")
    w.pr_answer(482, ci="PENDING")
    w.pr_answer(131, ci="FAILURE")
    tag(w, RETRY, "copperfox-api", 482)
    tag(w, DARK, "mossgate-web", 131)
    check_now(w)
    w.wait_screen("PR #131 CI✗", 15)

    select_pr(w, "Retry uploads", pr_url("copperfox-api", 482))
    w.type("m")
    want = (
        "http://localhost:8080/map/fernlight-labs/copperfox-api/482"
        "?pr=https%3A%2F%2Fgithub.com%2Ffernlight-labs%2Fcopperfox-api%2Fpull%2F482"
    )
    w.wait(lambda: len(opened(w)) == 1, 10, "the map to open")
    check(opened(w) == [want], f"m opened {opened(w)}, not {want}")
    w.wait_screen(f"opened {want}")

    w.clear_filter()
    select_pr(w, "Dark mode", pr_url("mossgate-web", 131))
    w.type("m")
    w.wait_screen("no map for fernlight-labs/mossgate-web")
    check(opened(w) == [want], f"m opened a map it has none of: {opened(w)}")


@scenario
def map_key_off(w: World) -> None:
    """Without `map_url`, `m` does nothing, and the footer has no `m`."""
    office(w)
    w.start()
    screen = w.wait_screen("o open PR")
    check("m map" not in screen, f"the footer offers m without a map:\n{screen}")
    w.pr_answer(482, ci="PENDING")
    tag(w, RETRY, "copperfox-api", 482)
    check_now(w)
    w.wait_screen("PR #482 CI…", 15)
    url = pr_url("copperfox-api", 482)
    select_pr(w, "Retry uploads", url)
    # The tree reads keys in order: once `o` opened the PR, `m` had its turn.
    w.type("m")
    w.type("o")
    w.wait(lambda: len(opened(w)) == 1, 10, "o to open the PR")
    check(opened(w) == [url], f"m opened something: {opened(w)}")


@scenario
def map_key_wrong_setting(w: World) -> None:
    """A wrong `map_url` shows in the footer, and `m` stays off. The first
    key clears the footer, so `m` says it again."""
    office(w)
    settings = w.config / "zellij-cockpit"
    settings.mkdir(parents=True, exist_ok=True)
    (settings / "config.kdl").write_text('map_url "ftp://localhost/{number}"\n')
    why = "config.kdl: map_url must be a plain http or https link"
    w.start()
    screen = w.wait_screen(why)
    check("m map" not in screen, f"the footer offers m with a wrong map_url:\n{screen}")
    w.pr_answer(482, ci="PENDING")
    tag(w, RETRY, "copperfox-api", 482)
    check_now(w)
    w.wait_screen("PR #482 CI…", 15)
    # Selecting the PR row clears the footer.
    select_pr(w, "Retry uploads", pr_url("copperfox-api", 482))
    w.type("m")
    w.wait_screen(why)
    check(opened(w) == [], f"m opened something with a wrong map_url: {opened(w)}")


BOARD_URL = "https://board.example.com/?show=copperfox-api"


def write_status(w: World, updated: int, text: str, url: str = BOARD_URL) -> None:
    """Write the status file as a task board would: a count for the bar,
    and a text and a link for copperfox-api. A temp file, then a rename."""
    settings = w.config / "zellij-cockpit"
    settings.mkdir(parents=True, exist_ok=True)
    status = {
        "version": 1,
        "updated": updated,
        "bar": {"label": "tasks", "count": 57},
        "repos": {str(w.repo("copperfox-api")): {"text": text, "url": url}},
    }
    tmp = settings / "status.json.tmp"
    tmp.write_text(json.dumps(status))
    tmp.rename(settings / "status.json")


def top_row(w: World) -> str:
    return w.screen().splitlines()[0]


def once(w: World) -> str:
    out = w.run(["cockpit-tree", "--once"], timeout=30)
    check(out.returncode == 0, f"cockpit-tree --once failed: {out.stderr}")
    return out.stdout


@scenario
def shell_title_on_state_line(w: World) -> None:
    """While Claude waits on a background shell, the state line shows the
    shell's title, not "1 shell still running". `--json` keeps the text."""
    suite = "Run the full test suite once"
    w.tab(
        "shells",
        Agent(
            "copperfox-api",
            Scene(
                title="Ship the retry fix",
                state="working",
                msg="1 shell still running",
                tasks=[("btg0qp4rd", suite)],
            ),
        ),
        # A second agent: `start` waits for "2 agents" in the tree.
        Agent("mossgate-web", Scene(title="Dark mode")),
    )
    w.start()
    w.wait_screen(f"working: {suite} · ")
    tree = once(w)
    check(f"working: {suite} · " in tree, f"no title on the state line:\n{tree}")
    check("still running" not in tree, f"the tree shows zellij's text:\n{tree}")
    check(f"↳ {suite}" not in tree, f"the title shows twice:\n{tree}")
    out = w.run(["cockpit-tree", "--json"], timeout=30)
    check(out.returncode == 0, f"cockpit-tree --json failed: {out.stderr}")
    pane = next(
        p for p in json.loads(out.stdout)["panes"] if p["title"] == "Ship the retry fix"
    )
    check(
        pane["state_text"] == "1 shell still running",
        f"--json changed the text: {pane['state_text']!r}",
    )
    check(
        [t["title"] for t in pane["tasks"]] == [suite],
        f"--json lost the task: {pane['tasks']}",
    )


@scenario
def board_status(w: World) -> None:
    """With a status file, the repo row shows its text, the bar shows its
    count, and `b` opens the repo's board page. Old data shows dim with its
    age, then goes. A link that is not plain http opens nothing."""
    office(w)
    w.bar = True
    text = "2 need you · 1 plan waits"
    write_status(w, int(time.time()), text)
    w.start()
    w.wait(lambda: "tasks 57" in top_row(w), 15, "the bar to show tasks 57")
    w.wait_screen("b board")

    tree = once(w)
    rows = [l for l in tree.splitlines() if text in l]
    check(
        len(rows) == 1 and re.search(r"─ copperfox-api  ~/code/copperfox-api  ", rows[0]),
        f"the text is not on the copperfox-api row alone:\n{tree}",
    )

    w.select(RETRY)
    w.type("b")
    w.wait(lambda: len(opened(w)) == 1, 10, "b to open the board page")
    check(opened(w) == [BOARD_URL], f"b opened {opened(w)}, not {BOARD_URL}")
    w.wait_screen(f"opened {BOARD_URL}")

    # A link that is not plain http: the text shows, the link is dropped.
    write_status(w, int(time.time()), "3 need you", "javascript:alert(1)")
    w.wait_screen("3 need you")
    w.type("b")
    w.wait_screen("no board link for copperfox-api")
    check(opened(w) == [BOARD_URL], f"b opened an unsafe link: {opened(w)}")
    # With no link left, the help leaves `b` out.
    w.clear_filter()
    screen = w.wait_screen("o open PR")
    check("b board" not in screen, f"the help offers b with no link:\n{screen}")

    # 25 minutes old: dim, with its age, and the bar hides its count. A few
    # seconds past 25 minutes, so a slow check never reads 26.
    write_status(w, int(time.time()) - 25 * 60 - 5, text)
    w.wait_screen("25m old")
    check("25m old" in once(w), "--once does not show the age")
    w.wait(lambda: "tasks" not in top_row(w), 15, "the bar to hide old data")

    # 2 hours old: gone everywhere.
    write_status(w, int(time.time()) - 2 * 60 * 60, text)
    w.wait_gone("25m old")
    check(text not in once(w), "--once shows data 2 hours old")
    check(text not in w.screen(), "the tree shows data 2 hours old")

    # A broken file says why in the footer, and counts as no file.
    (w.config / "zellij-cockpit" / "status.json").write_text("{")
    w.wait_screen("status.json: not valid JSON")


@scenario
def board_status_off(w: World) -> None:
    """With no status file, nothing changes: no text, no count on the bar,
    no `b` in the help, and `b` does nothing."""
    office(w)
    w.bar = True
    w.start()
    w.wait(lambda: "CPU" in top_row(w), 15, "the bar to show its numbers")
    check("tasks" not in top_row(w), f"the bar shows a count: {top_row(w)}")
    screen = w.wait_screen("o open PR")
    check("b board" not in screen, f"the help offers b without a file:\n{screen}")
    check("need you" not in once(w), "--once shows a status text")
    w.select(RETRY)

    def footer() -> str:
        return next(l for l in w.screen().splitlines() if f"/{RETRY}" in l)

    # `b` alone: the next key would replace a message from it, so watch the
    # footer for a while first. The tree draws a message as soon as it
    # handles the key. Wait for the footer of a kept filter first.
    w.wait_screen("1 of 5 · esc clear")
    before = footer()
    w.type("b")
    end = time.monotonic() + 2
    while time.monotonic() < end:
        now = footer()
        check(now == before, f"b changed the footer:\n{before}\n{now}")
        time.sleep(0.1)
    # The tree reads keys in order: once `y` answered, `b` had its turn.
    w.type("y")
    w.wait_screen("select a PR row first")
    check(opened(w) == [], f"b opened something: {opened(w)}")


def running(w: World, program: Path) -> list[int]:
    """Pids of the world's processes that run `program`."""
    pids = []
    for pid in marked(w.id):
        try:
            cmdline = Path(f"/proc/{pid}/cmdline").read_bytes()
        except OSError:
            continue
        if str(program).encode() in cmdline.split(b"\0"):
            pids.append(pid)
    return pids


@scenario
def stuck_helper(w: World) -> None:
    """A helper that hangs does not pile up, and the bar says metrics stuck.

    Each bar waits for its run to end, and after 60 s with no result shows
    `metrics stuck`. When the helper ends, the numbers come back."""
    w.bar = True
    w.tab("one", Agent("copperfox-api", Scene(title=RETRY)))
    w.tab("two", Agent("mossgate-web", Scene(title=DARK)))
    # 3 tabs: the tree tab and the two above. Each has a bar.
    bars = 3
    # A helper stuck on a slow disk: it hangs while `hold` is there, then
    # prints the demo numbers. Each run adds its start time to `starts`.
    hold = w.root / "hold"
    starts = w.root / "starts"
    hold.touch()
    starts.touch()
    helper = w.bin / "stuck-helper"
    w._exe(
        helper,
        "#!/bin/sh\n"
        f"date +%s.%N >> {shlex.quote(str(starts))}\n"
        f"while [ -e {shlex.quote(str(hold))} ]; do sleep 0.2; done\n"
        f'exec {shlex.quote(str(w.bin / "demo-helper"))}\n',
    )
    w.helper = helper.name
    w.start()
    w.wait(lambda: len(running(w, helper)) >= bars, 15, f"{bars} helpers to start")

    # About 10 ticks of each bar.
    time.sleep(30)
    alive = running(w, helper)
    started = starts.read_text().split()
    check(
        len(alive) <= bars and len(started) <= bars,
        f"{len(alive)} helpers run and {len(started)} started for {bars} bars",
    )
    check("metrics stuck" not in top_row(w), f"stuck too soon: {top_row(w)}")

    # No result for 60 s: the bar says so, in place of its numbers.
    w.wait(lambda: "metrics stuck" in top_row(w), 45, "the bar to say metrics stuck")
    # From the first run, which started before w.start() returned.
    waited_s = time.time() - min(map(float, starts.read_text().split()))
    check(waited_s >= 55, f"metrics stuck after {waited_s:.0f}s, not 60s")
    check("CPU" not in top_row(w), f"the bar shows numbers: {top_row(w)}")
    check(
        len(starts.read_text().split()) <= bars,
        f"a stuck bar started more helpers: {starts.read_text().split()}",
    )

    # The helper ends: the demo numbers show, and new runs start again.
    hold.unlink()
    w.wait(lambda: "CPU 23%" in top_row(w), 15, "the bar to show numbers again")
    check("metrics stuck" not in top_row(w), f"still stuck: {top_row(w)}")
    w.wait(
        lambda: len(starts.read_text().split()) > bars, 15, "the bars to run again"
    )


def poke_list(w: World) -> None:
    """Make the open PR list due now, as `poke` does for tags: refresh asks
    for it at most once a minute."""
    cache = w.cache / "zellij-cockpit"
    path = cache / "open-prs.json"
    with flock(cache / "prs" / ".lock"):
        data = json.loads(path.read_text()) if path.exists() else {}
        data["asked_ms"] = 0
        tmp = cache / ".open-prs.json.poke"
        tmp.write_text(json.dumps(data))
        tmp.chmod(0o600)
        tmp.replace(path)


def days_ago(days: int) -> str:
    when = datetime.now(timezone.utc) - timedelta(days=days)
    return when.strftime("%Y-%m-%dT%H:%M:%SZ")


@scenario
def open_prs_without_pane(w: World) -> None:
    """Your open PRs that no pane holds show in their own group, where `o`
    opens them. A PR with no change for 30 days shows only after `z`."""
    office(w)
    w.start()
    # Hide the preview, so every row of the tree fits on screen.
    w.type("p")
    w.pr_answer(212, ci="PENDING")
    tag(w, GUIDE, "ashgrove-docs", 212)
    w.wait_screen("PR #212 CI…", 15)
    owner = OWNER
    listed = [
        open_pr(pr_url("ashgrove-docs", 212), 212, "Rewrite the guide",
                f"{owner}/ashgrove-docs", days_ago(0), ci="PENDING"),
        open_pr(pr_url("copperfox-api", 300), 300, "Cache the token",
                f"{owner}/copperfox-api", days_ago(1), ci="SUCCESS",
                review="APPROVED"),
        open_pr(pr_url("mossgate-web", 301), 301, "Old menu idea",
                f"{owner}/mossgate-web", days_ago(40), draft=True),
    ]
    w.open_prs(listed)
    poke_list(w)
    w.run(["cockpit-pr", "refresh"], timeout=60)
    # The watcher may have taken the list between the poke and this
    # refresh: wait until a refresh saved the new one.
    saved = w.cache / "zellij-cockpit" / "open-prs.json"
    w.wait(
        lambda: saved.exists() and "/pull/300" in saved.read_text(),
        30,
        "the list with #300 to be saved",
    )

    tree = once(w)
    check(tree.count("PR #212") == 1, f"#212 does not show once:\n{tree}")
    group = tree[tree.find("open PRs without a pane") :]
    check(
        "2 open PRs without a pane" in tree and "PR #212" not in group,
        f"#212 is in the group, or the group is wrong:\n{tree}",
    )
    check(
        "PR #300 CI✓ ✓ready  Cache the token" in group,
        f"#300 is not in the group:\n{tree}",
    )
    check("PR #301" not in tree, f"#301 shows, with no change for 40 days:\n{tree}")
    check("▸ 1 with no change for 30 days" in group, f"no fold row:\n{tree}")

    report = json.loads(w.run(["cockpit-tree", "--json"], timeout=30).stdout)
    got = [(p["number"], p["folded"]) for p in report["open_prs_without_pane"]]
    check(got == [(300, False), (301, True)], f"--json lists {got}")

    w.wait_screen("2 open PRs without a pane", 15)
    check("PR #301" not in w.screen(), "the tree shows #301 before z")
    w.type("z")
    w.wait_screen("PR #301 draft  Old menu idea")

    # `o` opens a PR without a pane. A key that needs a pane says it has none.
    w.type("/")
    w.type("Cache the token")
    w.keys("Enter")
    w.type("G")
    w.keys("Enter")
    w.wait_screen("this PR has no pane")
    w.type("o")
    w.wait(lambda: len(opened(w)) == 1, 10, "o to open #300")
    url = pr_url("copperfox-api", 300)
    check(opened(w) == [url], f"o opened {opened(w)}, not {url}")
    w.clear_filter()

    # #300 and #301 are merged: the group goes.
    w.open_prs(listed[:1])
    poke_list(w)
    w.run(["cockpit-pr", "refresh"], timeout=60)
    w.wait_gone("open PRs without a pane", 15)
    tree = once(w)
    check(
        "without a pane" not in tree and "PR #212" in tree,
        f"the group stays, or #212 left:\n{tree}",
    )


@scenario
def pr_tag_saved_before_rename(w: World) -> None:
    """A tree that sees a PR's new name on the pane shows the PR too.

    Each rename returns late here, as on a busy CI runner. cockpit-pr used
    to save the tag only after the rename: for that while, the tree saw a
    name the tag did not know, dropped the tag, and Alt r found no PR."""
    office(w)
    w.start()
    (w.root / "slow-rename").write_text("1")
    w.pr_answer(57, ci="SUCCESS", review="APPROVED")
    # No `cockpit-pr refresh`: the watcher that `opened` starts checks the
    # PR at once, and nothing waits for it to finish.
    tag(w, ENV, "driftnote-cli", 57)
    w.wait(lambda: "✓ready" in w.pane(ENV)["title"], 15, "PR #57 to be ready")
    out = w.run(["cockpit-tree", "--once"])
    check(
        "PR #57 CI✓ ✓ready" in out.stdout,
        f"the pane shows ✓ready, but the tree has no ready PR #57:\n{out.stdout}",
    )


# What gh 2.106 prints last after `gh pr create`: the end of a hint, no URL.
GH_HINT = "  gh pr view --web\n"


def head_prs(w: World, prs: list[tuple[int, str, int, str, bool]]) -> None:
    """What the fake gh says about the open PRs of a branch: (number, repo,
    age in seconds, head, mine) for each."""
    nodes = [
        {
            "number": number,
            "url": pr_url(repo, number),
            "createdAt": (
                datetime.now(timezone.utc) - timedelta(seconds=age)
            ).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "headRefName": head,
            "viewerDidAuthor": mine,
        }
        for number, repo, age, head, mine in prs
    ]
    tmp = w.gh_dir / ".head-prs.json"
    tmp.write_text(json.dumps(nodes))
    tmp.replace(w.gh_dir / "head-prs.json")


def head_calls(w: World) -> list[str]:
    """The fake gh log lines of the query for one branch's PRs."""
    log = w.gh_dir / "calls.log"
    lines = log.read_text().splitlines() if log.exists() else []
    return [l for l in lines if " api graphql head=" in l]


def pr_log(w: World) -> str:
    path = w.cache / "zellij-cockpit" / "pr.log"
    return path.read_text() if path.exists() else ""


def tail_command(folder: Path, title: str, head: str = "") -> str:
    """The shape most real runs have: cd, then gh pr create, cut by tail."""
    head = f" --head {head}" if head else ""
    return (
        f'cd {folder} && gh pr create --title "{title}" --body-file /tmp/body.md'
        f"{head} 2>&1 | tail -1"
    )


@scenario
def pr_tag_without_url(w: World) -> None:
    """`gh pr create` whose URL was cut from the output still tags the pane."""
    office(w)
    w.start()
    folder = w.repo("ashgrove-docs")
    head_prs(w, [(212, "ashgrove-docs", 2, "t21-docs", True)])
    w.pr_answer(212, ci="PENDING")
    tag(
        w,
        GUIDE,
        "ashgrove-docs",
        212,
        command=tail_command(folder, GUIDE),
        stdout=GH_HINT,
    )
    w.wait(
        lambda: w.pane(GUIDE)["title"] == f"#212 CI… · {GUIDE}", 15, "the CI… badge"
    )
    calls = head_calls(w)
    check(len(calls) == 1, f"want one head query, got: {calls}")
    check(
        f"head={{branch}} in {folder} ->" in calls[0],
        f"the query did not run in {folder} with head {{branch}}: {calls[0]}",
    )
    check(
        f"no PR URL, found {pr_url('ashgrove-docs', 212)}" in pr_log(w),
        f"pr.log does not say what it found:\n{pr_log(w)}",
    )

    # With --head, the query asks for that branch, even after a title that
    # holds ( and ).
    folder = w.repo("driftnote-cli")
    head_prs(w, [(57, "driftnote-cli", 1, "t21-fix", True)])
    w.pr_answer(57, ci="PENDING")
    tag(
        w,
        ENV,
        "driftnote-cli",
        57,
        # A title like this repo's own: the ( and : must not cut the flags.
        command=tail_command(folder, f"feat(cli): {ENV}", head="t21-fix"),
        stdout=GH_HINT,
    )
    # The watcher runs already: it would check #57 only on its next round.
    check_now(w)
    w.wait(lambda: w.pane(ENV)["title"] == f"#57 CI… · {ENV}", 15, "the #57 tag")
    calls = head_calls(w)
    check(
        len(calls) == 2 and f"head=t21-fix in {folder} ->" in calls[1],
        f"the second query did not ask for head t21-fix in {folder}: {calls}",
    )


@scenario
def pr_no_tag_without_url(w: World) -> None:
    """Without a URL, a PR that is old, not mine, not alone or on another
    pane tags nothing."""
    office(w)
    w.start()
    folder = w.repo("ashgrove-docs")
    cases = [
        ("old", [(212, "ashgrove-docs", 600, "t21-docs", True)], "too old"),
        (
            "two",
            [
                (212, "ashgrove-docs", 5, "t21-docs", True),
                (213, "ashgrove-docs", 2, "t21-docs", True),
            ],
            "several new PRs",
        ),
        (
            "not mine",
            [(212, "ashgrove-docs", 2, "t21-docs", False)],
            "no open PR of yours",
        ),
        (
            "failed",
            [(212, "ashgrove-docs", 2, "t21-docs", True)],
            "the command failed",
        ),
        (
            "taken",
            [(212, "ashgrove-docs", 2, "t21-docs", True)],
            f"{pr_url('ashgrove-docs', 212)} is already on pane",
        ),
    ]
    for name, prs, reason in cases:
        if name == "taken":
            # Another pane holds #212 already, tagged from a URL.
            w.pr_answer(212, ci="PENDING")
            tag(w, ENV, "ashgrove-docs", 212)
            w.wait(lambda: tag_of(w, ENV).exists(), 10, "the tag of the other pane")
        head_prs(w, prs)
        before = len(head_calls(w))
        tag(
            w,
            GUIDE,
            "ashgrove-docs",
            212,
            command=tail_command(folder, GUIDE),
            stdout=GH_HINT,
            event="PostToolUseFailure" if name == "failed" else "PostToolUse",
        )
        last = pr_log(w).strip().splitlines()[-1:] or [""]
        check(
            f"no PR URL, gave up: {reason}" in last[0],
            f"{name}: pr.log does not end with {reason!r}:\n{pr_log(w)}",
        )
        check(not tag_of(w, GUIDE).exists(), f"{name}: the pane got a tag file")
        check(
            w.pane(GUIDE)["title"] == GUIDE,
            f"{name}: the pane shows {w.pane(GUIDE)['title']!r}",
        )
        calls = len(head_calls(w)) - before
        want = 0 if name == "failed" else 1
        check(calls == want, f"{name}: {calls} head queries, want {want}")


def waited(w: World, call: str) -> bool:
    """True once the guard made a `call` wait, with the rename-wait file or
    with ZC_E2E_LIST_PANES_WAIT."""
    return any(
        l.split(" ", 2)[1:2] == ["WAIT"] and call in l
        for l in w.guard_log.read_text().splitlines()
    )


def in_background(fn: Callable[[], None]) -> Callable[[], None]:
    """Run `fn` on a thread. Returns a function that waits for it and
    raises what `fn` raised."""
    errors: list[BaseException] = []

    def run() -> None:
        try:
            fn()
        except BaseException as e:
            errors.append(e)

    thread = threading.Thread(target=run, daemon=True)
    thread.start()

    def join() -> None:
        thread.join(30)
        check(not thread.is_alive(), "the background step did not end in 30s")
        if errors:
            raise errors[0]

    return join


def tag_of(w: World, title: str) -> Path:
    """The tag file of the pane whose title contains `title`, named as
    pr::tag_path names it."""
    session = w.session.encode().hex()
    return w.cache / "zellij-cockpit" / "prs" / f"{session}__{w.pane(title)['id']}.json"


def ready_57(w: World) -> None:
    """Tag PR #57, ready to merge, in the ENV pane, and wait for the
    watcher to show it. A later rename then comes only from the test."""
    w.pr_answer(57, ci="SUCCESS", review="APPROVED")
    tag(w, ENV, "driftnote-cli", 57)
    w.wait(lambda: "✓ready" in w.pane(ENV)["title"], 15, "PR #57 to be ready")


def tree_has_57_and_58(out: subprocess.CompletedProcess | str) -> None:
    text = out if isinstance(out, str) else out.stdout
    # PR #58 has no answer from gh, so it gets no badge and no rename later.
    for want in ["PR #57 CI✓ ✓ready", "PR #58"]:
        check(want in text, f"the tree has no {want!r}:\n{text}")


@scenario
def tree_reads_between_save_and_rename(w: World) -> None:
    """A tree that reads after cockpit-pr saved a tag, but before it renamed
    the pane, still shows the pane's PRs.

    The tag already has the new name, and the pane still shows the old one.
    The tree used to keep a tag only while the pane showed its new name."""
    office(w)
    w.start()
    ready_57(w)
    (w.root / "rename-wait").write_text("3")
    second = in_background(lambda: tag(w, ENV, "driftnote-cli", 58))
    w.wait(lambda: waited(w, "rename-pane"), 10, "the rename for PR #58 to wait")
    check("#58" not in w.pane(ENV)["title"], "the pane got the #58 name too soon")
    out = w.run(["cockpit-tree", "--once"])
    # Still the old name: the tree read in the gap, so the test proves something.
    check("#58" not in w.pane(ENV)["title"], "the rename ended before the tree read")
    tree_has_57_and_58(out)
    second()


@scenario
def tree_lists_panes_during_a_tag_update(w: World) -> None:
    """A tree that lists the panes while cockpit-pr saves a tag and renames
    the pane shows the pane's PRs.

    The tree used to read the tags first and list the panes second. Then it
    held the old tag, saw the new name, and dropped the tag."""
    office(w)
    w.start()
    ready_57(w)
    tree = subprocess.Popen(
        ["cockpit-tree", "--once"],
        env=w.env(ZC_E2E_LIST_PANES_WAIT="3"),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        cwd=w.home,
    )
    try:
        w.wait(lambda: waited(w, "list-panes"), 10, "the tree to list the panes")
        # The whole update: save the tag, then rename the pane.
        tag(w, ENV, "driftnote-cli", 58)
        check("#58" in w.pane(ENV)["title"], "the pane did not get the #58 name")
        # The tree still waits to list the panes: the whole update happened
        # inside its read, so the test proves something.
        check(tree.poll() is None, "the tree ended before the tag update did")
        out, err = tree.communicate(timeout=30)
    finally:
        tree.kill()
    check(tree.returncode == 0, f"cockpit-tree --once failed: {err}")
    tree_has_57_and_58(out)


def unfinished_rename(w: World) -> tuple[Path, str, str]:
    """Leave what `cockpit-pr opened` leaves when it dies between the save
    and the rename: a tag with PR #57 and PR #58 and its new name, on a pane
    that still shows the name with PR #57 only. Returns the tag file, the
    name the pane shows, and the new name."""
    office(w)
    w.start()
    ready_57(w)
    path = tag_of(w, ENV)
    shown = w.pane(ENV)["title"]
    prs, base = shown.split(" · ", 1)
    new_name = f"{prs} | #58 · {base}"
    with flock(path.parent / ".lock"):
        data = json.loads(path.read_text())
        data["prs"].append({"url": pr_url("driftnote-cli", 58), "number": 58})
        data["applied"] = new_name
        data["previous"] = shown
        # Saved as pr::save does: a new file renamed over the old one.
        tmp = path.with_name(f".{path.name}.test")
        tmp.write_text(json.dumps(data))
        tmp.chmod(0o600)
        tmp.replace(path)
    return path, shown, new_name


@scenario
def refresh_finishes_a_rename(w: World) -> None:
    """A refresh finishes a rename that never happened, and keeps the tag.

    This is what `cockpit-pr opened` leaves when it dies between the save
    and the rename: a tag with PR #58 and its new name, on a pane that
    still shows the name before. The refresh used to drop that tag."""
    path, shown, new_name = unfinished_rename(w)
    poke(w)
    w.run(["cockpit-pr", "refresh"], timeout=60)
    w.wait(lambda: w.pane(ENV)["title"] == new_name, 15, f"the name {new_name!r}")
    check(path.exists(), "the refresh dropped the tag")
    data = json.loads(path.read_text())
    # `previous` is the name the pane showed until this rename, as after
    # any rename. The next refresh clears it.
    check(
        data["applied"] == new_name and data.get("previous") == shown,
        f"the tag after the refresh: {data}",
    )
    tree_has_57_and_58(w.run(["cockpit-tree", "--once"]))
    poke(w)
    w.run(["cockpit-pr", "refresh"], timeout=60)
    # The watcher can claim the tag before our refresh does, so wait for
    # its result instead of reading the file once.
    w.wait(
        lambda: "previous" not in json.loads(path.read_text()),
        15,
        "the next refresh to clear previous",
    )
    data = json.loads(path.read_text())
    check(data["applied"] == new_name, f"the tag after the next refresh: {data}")


@scenario
def opened_keeps_a_tag_whose_rename_never_happened(w: World) -> None:
    """A new PR in a pane whose last rename never happened joins the tag.

    The pane still shows the name before that rename, which the tag keeps
    in `previous`. `cockpit-pr opened` used to take that for a hand rename
    and start a new tag, so it lost the PRs already there."""
    path, _, _ = unfinished_rename(w)
    tag(w, ENV, "driftnote-cli", 59)
    numbers = sorted(p["number"] for p in json.loads(path.read_text())["prs"])
    check(numbers == [57, 58, 59], f"the tag has PRs {numbers}, not 57, 58 and 59")
    w.wait(lambda: "#59" in w.pane(ENV)["title"], 15, "the #59 name on the pane")
    title = w.pane(ENV)["title"]
    check("#57" in title and "#58" in title, f"the pane shows {title!r}")


def title_of(w: World, pane: int) -> str:
    """The title of the terminal pane `pane`."""
    return next(
        (p["title"] for p in w.panes() if p["id"] == pane and not p["is_plugin"]), ""
    )


@scenario
def refresh_keeps_a_hand_rename(w: World) -> None:
    """A pane renamed by hand while a refresh runs keeps its new name.

    A refresh reads every title first, then renames the panes one by one. A
    hand rename after that read used to be overwritten by the refresh."""
    office(w)
    w.start()
    w.pr_answer(482, ci="PENDING")
    w.pr_answer(57, ci="PENDING")
    tag(w, RETRY, "copperfox-api", 482)
    tag(w, ENV, "driftnote-cli", 57)
    check_now(w)
    w.wait(lambda: "CI…" in w.pane(RETRY)["title"], 15, "the CI… badge of #482")
    w.wait(lambda: "CI…" in w.pane(ENV)["title"], 15, "the CI… badge of #57")
    panes = {w.pane(RETRY)["id"], w.pane(ENV)["id"]}
    # Each rename returns 3 s late: the window for the hand rename.
    (w.root / "slow-rename").write_text("3")
    seen = len(w.guard_log.read_text().splitlines())
    w.pr_answer(482, ci="SUCCESS")
    w.pr_answer(57, ci="SUCCESS")
    poke(w)
    refreshed = in_background(lambda: w.run(["cockpit-pr", "refresh"], timeout=60))

    def first_rename() -> int | None:
        for l in w.guard_log.read_text().splitlines()[seen:]:
            m = re.search(r" ALLOW .*rename-pane --pane-id (\d+) ", l)
            if m and int(m.group(1)) in panes:
                return int(m.group(1))
        return None

    # The tags are read in any order: rename the pane that is not first.
    first = w.wait(first_rename, 15, "the refresh to rename a pane")
    (other,) = panes - {first}
    tag_file = next(
        p
        for p in (w.cache / "zellij-cockpit" / "prs").glob("*.json")
        if p.name.endswith(f"__{other}.json")
    )
    w.zellij("rename-pane", "--pane-id", str(other), "my own name")
    w.wait(lambda: "CI✓" in title_of(w, first), 15, "the first pane to get CI✓")
    w.wait(
        lambda: not tag_file.exists() or title_of(w, other) != "my own name",
        15,
        "the refresh to be done with the renamed pane",
    )
    refreshed()
    check(
        title_of(w, other) == "my own name",
        f"the refresh took the hand name: the pane shows {title_of(w, other)!r}",
    )
    check(not tag_file.exists(), "the renamed pane kept its tag")


@scenario
def refresh_keeps_a_rename_that_said_it_failed(w: World) -> None:
    """A rename that zellij did, but said failed, keeps the PR in the tree.

    The refresh used to put the old name back in the tag. The pane showed
    the new one, so the tree dropped the tag, and the next refresh too."""
    office(w)
    w.start()
    w.pr_answer(57, ci="PENDING")
    tag(w, ENV, "driftnote-cli", 57)
    w.wait(lambda: "CI…" in w.pane(ENV)["title"], 15, "the CI… badge")
    (w.root / "rename-fails").write_text("")
    w.pr_answer(57, ci="SUCCESS", review="APPROVED")
    poke(w)
    w.run(["cockpit-pr", "refresh"], timeout=60)
    w.wait(lambda: "✓ready" in w.pane(ENV)["title"], 15, "PR #57 to be ready")
    out = w.run(["cockpit-tree", "--once"])
    check(
        "PR #57 CI✓ ✓ready" in out.stdout,
        f"the pane shows ✓ready, but the tree has no ready PR #57:\n{out.stdout}",
    )


@scenario
def opened_keeps_a_rename_that_said_it_failed(w: World) -> None:
    """A first rename that zellij did, but said failed, keeps the new tag.

    `cockpit-pr opened` used to remove the tag: the pane showed the PR, and
    no tag stood behind it."""
    office(w)
    w.start()
    (w.root / "rename-fails").write_text("")
    w.pr_answer(57, ci="SUCCESS", review="APPROVED")
    tag(w, ENV, "driftnote-cli", 57)
    check("#57" in w.pane(ENV)["title"], "the pane did not get the #57 name")
    check(tag_of(w, ENV).exists(), "the pane shows #57, but has no tag")
    w.wait(lambda: "✓ready" in w.pane(ENV)["title"], 15, "PR #57 to be ready")
    out = w.run(["cockpit-tree", "--once"])
    check(
        "PR #57 CI✓ ✓ready" in out.stdout,
        f"the pane shows ✓ready, but the tree has no ready PR #57:\n{out.stdout}",
    )


def boot_time() -> int:
    """When this computer booted, in seconds since 1970."""
    for line in Path("/proc/stat").read_text().splitlines():
        if line.startswith("btime "):
            return int(line.split()[1])
    raise Failure("no btime in /proc/stat")


@scenario
def autosave_and_restore_before_boot(w: World) -> None:
    """`--save` saves on change and keeps the newest; `--before-boot` reopens the pre-boot one."""
    office(w)
    # As in a real config: a session that ended stays listed as EXITED.
    config = w.config / "zellij" / "config.kdl"
    text = config.read_text()
    off = "session_serialization false\n"
    check(off in text, "the kit no longer turns session_serialization off")
    on = "session_serialization true\nserialization_interval 1\n"
    config.write_text(text.replace(off, on))
    w.start()
    restart = str(w.bin / "cockpit-restart")
    auto = w.root / "state" / "cockpit-restart" / "auto" / w.session

    def save() -> str:
        out = w.run([restart, "--save", w.session])
        check(out.returncode == 0, f"--save failed: {out.stdout}{out.stderr}")
        return out.stdout

    first = save()
    check("saved 4 tabs" in first, f"the first save: {first}")
    files = list(auto.glob("*.json"))
    check(len(files) == 1, f"not one record: {files}")
    again = save()
    check("did not change" in again, f"the second save: {again}")
    check(len(list(auto.glob("*.json"))) == 1, "an unchanged session was saved again")

    # Make that record look saved a minute before this computer booted.
    boot = boot_time()
    record = json.loads(files[0].read_text())
    when = boot - 60
    record["saved_at"] = (
        datetime.fromtimestamp(when).astimezone().isoformat(timespec="seconds")
    )
    files[0].write_text(json.dumps(record))
    os.utime(files[0], (when, when))
    # 100 older records with no tab: one too many once the next one is saved.
    for i in range(100):
        old = auto / f"old-{i:03}.json"
        old.write_text(json.dumps({**record, "saved_at": "", "tabs": []}))
        t = when - 3600 - i
        os.utime(old, (t, t))

    # A change after the boot is saved, and the oldest record goes.
    first_tab = record["tabs"][0]["name"]
    w.zellij("go-to-tab-name", first_tab)
    w.zellij("rename-tab", "renamed after boot")
    third = save()
    check("saved 4 tabs" in third, f"the save after a change: {third}")
    check("deleted" in third and "old-099.json" in third, f"no old record deleted: {third}")
    left = list(auto.glob("*.json"))
    check(len(left) == 100, f"{len(left)} records left, not 100")
    check(files[0].exists(), "the pre-boot record was deleted")

    # Without --go it only shows the plan of the pre-boot record.
    plan = w.run([restart, "--before-boot", w.session])
    check(plan.returncode == 0, f"--before-boot failed: {plan.stdout}{plan.stderr}")
    check(files[0].name in plan.stdout, f"not the pre-boot record: {plan.stdout}")
    check("renamed after boot" not in plan.stdout, f"the plan has the new tab: {plan.stdout}")

    # Restore from a terminal outside the session, as after a reboot.
    w.tmux("new-window", "-t", "main", f"{restart} --go --before-boot {w.session}")
    ids = [p["id"] for t in record["tabs"] for p in t["panes"]]
    check(len(ids) == 5, f"the record has {len(ids)} panes, not 5: {ids}")

    def resumed() -> bool:
        starts = "\n".join(w.claude_starts())
        return all(f"[--resume] [{i}]" in starts for i in ids)

    w.wait(resumed, 60, "every conversation of the pre-boot record to resume")
    want = [t["name"] for t in record["tabs"]]

    def tabs() -> list[str]:
        try:
            return w.zellij("query-tab-names").splitlines()
        except Failure:
            return []

    w.wait(lambda: tabs() == want, 30, f"the tabs {want}")

    # Each chat is back in its own tab: a new record has the same places.
    def places(r: dict) -> list:
        return [(t["name"], [(p["id"], p["cwd"]) for p in t["panes"]]) for t in r["tabs"]]

    def restored() -> bool:
        w.run([restart, "--save", w.session])
        newest = max(auto.glob("*.json"), key=lambda p: p.stat().st_mtime_ns)
        return places(json.loads(newest.read_text())) == places(record)

    w.wait(restored, 30, "each conversation in its own tab")

    # The session that the restore replaced was saved first.
    by_hand = [json.loads(p.read_text()) for p in auto.parents[1].glob("*.json")]
    check(len(by_hand) == 1, f"{len(by_hand)} records of the replaced session, not 1")
    check(by_hand[0]["tabs"][0]["name"] == "renamed after boot", f"wrong record: {by_hand}")

    # A newer record saved by hand does not hide that the session went back
    # to what the timer saved before: the timer saves it again.
    w.zellij("go-to-tab-name", first_tab)
    w.zellij("rename-tab", "only for a moment")
    out = w.run([restart, w.session])
    check("only for a moment" in out.stdout, f"the save by hand: {out.stdout}{out.stderr}")
    w.zellij("rename-tab", first_tab)
    back = save()
    check("saved 4 tabs" in back, f"the save after a save by hand: {back}")

    # After a real reboot the session is dead: restore again from there.
    # The sleep keeps tmux alive once the zellij client is gone.
    w.tmux("new-window", "-d", "-t", "main", "sleep 120")
    w.run(["zellij", "kill-session", w.session])

    def dead() -> bool:
        listed = w.run(["zellij", "list-sessions", "--no-formatting"]).stdout
        return any(w.session in l and "EXITED" in l for l in listed.splitlines())

    w.wait(dead, 10, "the session to be listed as EXITED")
    by_hand = list(auto.parents[1].glob("*.json"))
    count = len(w.claude_starts())
    w.tmux("new-window", "-t", "main", f"{restart} --go --before-boot {w.session}")
    w.wait(lambda: len(w.claude_starts()) == count + len(ids), 60, "the chats to resume again")
    again = w.claude_starts()[count:]
    check(
        all(any(f"[--resume] [{i}]" in l for l in again) for i in ids),
        f"not the same chats: {again}",
    )
    w.wait(lambda: tabs() == want, 30, f"the tabs {want} again")
    after = list(auto.parents[1].glob("*.json"))
    check(len(after) == len(by_hand), f"a dead session was saved: {after}")


@scenario
def restore_fails_before_the_kill(w: World) -> None:
    """A restore that cannot write its files leaves the session and its tabs alone."""
    office(w)
    w.start()
    restart = str(w.bin / "cockpit-restart")
    state = w.root / "state" / "cockpit-restart"
    out = w.run([restart, w.session])
    check(out.returncode == 0, f"the save by hand: {out.stdout}{out.stderr}")
    record = next(state.glob("*.json"))
    tabs = w.zellij("query-tab-names")
    panes = sorted(p["id"] for p in w.agent_panes())
    starts = w.claude_starts()

    # A zellij that cannot read the session, as when its server is in trouble.
    broken = w.root / "broken"
    broken.mkdir()
    fake = broken / "zellij"
    fake.write_text(
        "#!/bin/sh\n"
        'case " $* " in *" list-panes "*) echo "no answer" >&2; exit 1 ;; esac\n'
        f'exec {w.bin}/zellij "$@"\n'
    )
    fake.chmod(0o755)
    broken_path = f"{broken}:{w.env()['PATH']}"
    warning = "cannot save the session as it is now: cannot read session"

    def refused(why: str, **env: str) -> str:
        """Run the restore, and check that it fails with the session intact."""
        out = w.run([restart, "--go", "--from", str(record), w.session], **env)
        check(out.returncode != 0, f"{why}: the restore did not fail: {out.stdout}")
        check("Permission denied" in out.stderr, f"{why}: the message: {out.stderr}")
        said = "nothing was restarted" in out.stderr.lower()
        check(said, f"{why}: the message: {out.stderr}")
        check(str(state) in out.stderr, f"{why}: no path in the message: {out.stderr}")
        listed = w.run(["zellij", "list-sessions", "--no-formatting"]).stdout
        check(w.session in listed, f"{why}: the session is gone: {out.stderr}")
        check(w.zellij("query-tab-names") == tabs, f"{why}: the tabs changed")
        now = sorted(p["id"] for p in w.agent_panes())
        check(now == panes, f"{why}: the agent panes were {panes}, now {now}")
        check(w.claude_starts() == starts, f"{why}: a chat started again")
        return out.stderr

    state.chmod(0o500)
    try:
        # The record of the session as it is now cannot be written.
        refused("no record")
        # No record to write here, so the log file is what fails.
        err = refused("no log", PATH=broken_path)
        check(warning in err, f"no warning: {err}")
    finally:
        state.chmod(0o700)

    # A session that cannot be read is no reason to stop.
    err_file = w.root / "restart.err"
    w.tmux(
        "new-window",
        "-t",
        "main",
        f"PATH={broken_path} {restart} --go --from {record} {w.session} 2>{err_file}",
    )
    ids = [p["id"] for t in json.loads(record.read_text())["tabs"] for p in t["panes"]]

    def resumed() -> bool:
        new = "\n".join(w.claude_starts()[len(starts) :])
        return all(f"[--resume] [{i}]" in new for i in ids)

    w.wait(resumed, 60, "the chats of a session that cannot be read to resume")
    check(warning in err_file.read_text(), f"no warning: {err_file.read_text()}")


class Recipes:
    """Runs the recipes of the justfile with a fake systemd.

    `FAKE_SYSTEMCTL_FAIL` names the systemctl commands that fail, or is "all".
    `FAKE_JOURNALCTL_FAIL` makes journalctl fail.
    `FAKE_JOURNAL_NO_CURSOR` makes journalctl give no cursor.
    The fake journal holds a line of an older run and a line of this run.
    It hides the old line only after its cursor, or since `FAKE_NOW`.
    """

    def __init__(self, w: World) -> None:
        just = shutil.which("just")
        check(just, "no `just` on PATH")
        self.w = w
        self.just = [just, "--justfile", str(REPO / "justfile")]
        self.log = w.root / "systemctl.log"
        self.units = w.config / "systemd" / "user"
        self.wants = wants = self.units / "timers.target.wants"
        # `just install` and `just uninstall` write to these two.
        self.plugins = w.home / ".config" / "zellij" / "plugins"
        self.themes = w.home / ".config" / "zellij" / "themes"
        for name, folder in [("plugins_dir", self.plugins), ("themes_dir", self.themes)]:
            out = w.run([*self.just, "--evaluate", name])
            check(out.stdout == str(folder), f"{name} is not in the world: {out}")
        # Like the real one, it makes a link per enabled timer. This world has its
        # own XDG_RUNTIME_DIR, so even the real one could not reach your systemd.
        systemctl = w.bin / "systemctl"
        systemctl.write_text(
            "#!/bin/sh\n"
            f"{{ printf '[%s]' \"$@\"; echo; }} >> {self.log}\n"
            'case " ${FAKE_SYSTEMCTL_FAIL-} " in\n'
            '  *" $2 "*|" all ") echo "systemctl $2 failed" >&2; exit 7 ;;\n'
            "esac\n"
            'case "$2" in\n'
            f'  enable) mkdir -p {wants} && ln -s ../cockpit-autosave@.timer "{wants}/$4" ;;\n'
            f'  disable) rm "{wants}/$4" ;;\n'
            "esac\n"
        )
        journalctl = w.bin / "journalctl"
        journalctl.write_text(
            "#!/bin/sh\n"
            f"{{ printf '[%s]' \"$@\"; echo; }} >> {self.log}\n"
            'case " $* " in\n'
            '  *" --show-cursor "*)\n'
            '    [ -n "${FAKE_JOURNAL_NO_CURSOR-}" ] || echo "-- cursor: s=fake;i=2" ;;\n'
            '  *" --after-cursor s=fake;i=2 "*) echo "a line of this run" ;;\n'
            '  *" --since @"*)\n'
            '    all="$*"; since=${all##*--since @}; since=${since%% *}\n'
            '    [ "${since%%.*}" -ge "${FAKE_NOW:-0}" ] || echo "an old line"\n'
            '    echo "a line of this run" ;;\n'
            '  *) echo "an old line"; echo "a line of this run" ;;\n'
            "esac\n"
            '[ -z "${FAKE_JOURNALCTL_FAIL-}" ] || exit 9\n'
        )
        self.plugins.mkdir(parents=True)
        installed = self.plugins / "cockpit-restart"
        installed.write_text("#!/bin/sh\n")
        for f in [systemctl, journalctl, installed]:
            f.chmod(0o755)

    def run(self, *args: str, code: int = 0, **env: str) -> tuple[str, list[str]]:
        """Run a recipe. Return what it printed, and the new systemctl calls."""
        self.log.write_text("")
        out = self.w.run([*self.just, *args], **env)
        said = f"{out.stdout}{out.stderr}"
        check(out.returncode == code, f"just {args} gave {out.returncode}: {said}")
        ran = [l for l in said.splitlines() if l.startswith("INJECTED")]
        check(not ran, f"just {args} ran the name as shell code: {said}")
        return said, self.log.read_text().splitlines()

    def links(self) -> list[str]:
        return sorted(p.name for p in self.wants.iterdir())

    def service(self) -> str:
        return (self.units / "cockpit-autosave@.service").read_text()

    def environment(self) -> list[str]:
        """The `Environment=` lines of the installed service."""
        text = self.service()
        check("@ENVIRONMENT@" not in text, f"the unit is not filled in: {text}")
        return [l for l in text.splitlines() if l.startswith("Environment=")]


@scenario
def autosave_recipes_take_any_name(w: World) -> None:
    """`just autosave` and the recipes that stop it pass any session name safely."""
    r = Recipes(w)
    recipe, links, units = r.run, r.links, r.units
    names = {
        "cockpit": "cockpit",
        "my work": r"my\x20work",
        "my-work": r"my\x2dwork",
        'q"; echo INJECTED; "': r"q\x22\x3b\x20echo\x20INJECTED\x3b\x20\x22",
        "it's $(echo INJECTED)": r"it\x27s\x20\x24\x28echo\x20INJECTED\x29",
    }
    for name, instance in names.items():
        unit = f"cockpit-autosave@{instance}"
        said, calls = recipe("autosave", name)
        check(f"Autosave is on for '{name}'" in said, f"{name}: {said}")
        want = [
            "[--user][daemon-reload]",
            f"[--user][enable][--now][{unit}.timer]",
            "[--user][-n][0][--show-cursor][-q]",
            f"[--user][start][{unit}.service]",
            f"[--user][-u][{unit}.service][_COMM=cockpit-restart][-n][1][-o][cat][--no-pager]",
            f"[--user][list-timers][{unit}.timer][--no-pager]",
        ]
        check(calls == want, f"{name}: the calls were {calls}")
        check(links() == [f"{unit}.timer"], f"{name}: the timers are {links()}")
        # %I is the instance name, unescaped. %i would give `my\x20work`.
        back = w.run(["systemd-escape", "--unescape", "--", instance]).stdout
        check(back == f"{name}\n", f"{name}: %I gives {back}")
        _, calls = recipe("autosave-off", name)
        want = [f"[--user][disable][--now][{unit}.timer]"]
        check(calls == want, f"{name}: the calls to stop were {calls}")
        check(links() == [], f"{name}: a timer stayed: {links()}")
    service = r.service()
    start = "ExecStart=:%h/.config/zellij/plugins/cockpit-restart --save %I\n"
    check(start in service, f"the unit does not pass %I as it is: {service}")

    # A timer does not see the variables of the shell, so the unit has them.
    env = w.env()
    path, sock = env["PATH"], env["ZELLIJ_SOCKET_DIR"]
    lines = r.environment()
    want = [
        f'Environment="PATH={path}"',
        f'Environment="XDG_STATE_HOME={env["XDG_STATE_HOME"]}"',
        f'Environment="ZELLIJ_SOCKET_DIR={sock}"',
    ]
    check(lines == want, f"the variables of the unit are {lines}")
    # systemd reads a "\", a '"' and a "%" in a value, so each one is escaped.
    recipe("autosave", XDG_STATE_HOME=r'/my %h "state" \dir')
    lines = r.environment()
    want[1] = r'Environment="XDG_STATE_HOME=/my %%h \"state\" \\dir"'
    check(lines == want, f"the escaped variables of the unit are {lines}")
    recipe("autosave-off")

    # No name is "cockpit", and uninstall stops every timer there is.
    recipe("autosave")
    check(links() == ["cockpit-autosave@cockpit.timer"], f"the default: {links()}")
    recipe("autosave-off")
    for name in names:
        recipe("autosave", name)
    _, calls = recipe("autosave-uninstall")
    stopped = sorted(c for c in calls if "[disable]" in c)
    want = sorted(
        f"[--user][disable][--now][cockpit-autosave@{i}.timer]" for i in names.values()
    )
    check(stopped == want, f"uninstall stopped {stopped}")
    check(links() == [], f"uninstall left {links()}")
    left = list(units.glob("cockpit-autosave@*"))
    check(not left, f"uninstall left {left}")


@scenario
def autosave_tells_why_the_first_save_failed(w: World) -> None:
    """`just autosave` shows the reason when the first save fails, and fails too."""
    r = Recipes(w)
    modes = [{}, {"FAKE_JOURNALCTL_FAIL": "yes"}, {"FAKE_JOURNAL_NO_CURSOR": "yes"}]
    for mode in modes:
        said, calls = r.run(
            "autosave",
            code=7,
            FAKE_SYSTEMCTL_FAIL="start",
            FAKE_NOW=str(int(time.time())),
            **mode,
        )
        check("a line of this run" in said, f"{mode}: no journal line: {said}")
        # The last line of cockpit-restart, or a line of the same second,
        # can come from an older save that worked.
        check("an old line" not in said, f"{mode}: a line of another run: {said}")
        check(
            "The timer is on for 'cockpit', but the first save failed." in said,
            f"{mode}: it does not say what failed: {said}",
        )
        check("Autosave is on" not in said, f"{mode}: it says that all is well: {said}")
        check("[list-timers]" not in "".join(calls), f"{mode}: the calls were {calls}")
        # All the lines of this run, also the ones of systemd.
        shown = [c for c in calls if "[-u]" in c]
        boundary = r"\[--after-cursor\]\[s=fake;i=2\]"
        if mode.get("FAKE_JOURNAL_NO_CURSOR"):
            # The microsecond: a whole second can hold an older run.
            boundary = r"\[--since\]\[@\d+\.\d{6}\]"
        check(
            len(shown) == 1
            and re.search(boundary, shown[0])
            and "[-n]" not in shown[0]
            and "_COMM" not in shown[0],
            f"{mode}: it can show the lines of another run: {shown}",
        )
        timer = ["cockpit-autosave@cockpit.timer"]
        check(r.links() == timer, f"{mode}: the timers are {r.links()}")
        r.run("autosave-off")


@scenario
def uninstall_goes_on_without_systemd(w: World) -> None:
    """`just uninstall` removes every file, also when systemctl fails."""
    r = Recipes(w)
    theme = r.themes / "cockpit.kdl"
    binaries = ["zellij-cockpit.wasm", "cockpit-restart", "cockpit-setup"]
    for fail in ["all", "disable", "daemon-reload"]:
        r.themes.mkdir(parents=True, exist_ok=True)
        for f in [theme, *(r.plugins / name for name in binaries)]:
            f.write_text("#!/bin/sh\n")
            f.chmod(0o755)
        for name in ["cockpit", "my work"]:
            r.run("autosave", name)
        check(len(r.links()) == 2, f"the timers are {r.links()}")
        said, calls = r.run("uninstall", FAKE_SYSTEMCTL_FAIL=fail)
        check("Warning: " in said, f"{fail}: no warning: {said}")
        disabled = [c for c in calls if "[disable]" in c]
        check(len(disabled) == 2, f"{fail}: it did not try each timer: {calls}")
        check("[--user][daemon-reload]" in calls, f"{fail}: no reload: {calls}")
        check(r.links() == [], f"{fail}: uninstall left {r.links()}")
        left = [
            *r.units.glob("cockpit-autosave@*"),
            *r.themes.iterdir(),
            *r.plugins.iterdir(),
        ]
        check(not left, f"{fail}: uninstall left {left}")


# ------------------------------------------------------------ usage alerts

LIMIT_LINE = "  ⎿  You've hit your 5-hour limit · resets 3:20pm (America/Toronto)"


def seed_usage(w: World, used: float, resets_at: int) -> None:
    """Fake usage data: a fresh Claude quota in the helper's cache, as if the
    helper had just fetched it. The helper then reads no logs and asks no
    server. A new file renamed over the old one, like the helper writes it."""
    now = int(time.time())
    path = w.cache / "zellij-cockpit" / "usage.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    data = {
        "logs_at": now,
        "live_used_frac": used,
        "live_resets_at": resets_at,
        "live_at": now,
        # Never ask the real server, also once the window reset.
        "live_retry_at": now + 86400,
    }
    tmp = path.with_name(".usage.json.seed")
    tmp.write_text(json.dumps(data))
    tmp.replace(path)


def tick(w: World, *args: str) -> None:
    """One run of cockpit-helper, as the bar runs it every few seconds,
    with the default `usage_alerts` setting."""
    out = w.run(["cockpit-helper", "--alerts=80,95", *args])
    check(out.returncode == 0, f"cockpit-helper failed: {out.stderr.strip()}")


def senders(w: World) -> list[int]:
    """Pids of the detached `cockpit-helper notify` of the world."""
    pids = []
    for pid in marked(w.id):
        try:
            cmdline = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
        except OSError:
            continue
        if len(cmdline) > 1 and cmdline[0].endswith(b"cockpit-helper"):
            if cmdline[1] == b"notify":
                pids.append(pid)
    return pids


def usage_events(w: World) -> list[dict]:
    return [e for e in events(w) if e["event"].startswith("usage_")]


@scenario
def usage_alert_levels(w: World) -> None:
    """Claude usage passing 80% then 95% sends two events, never again."""
    resets_at = int(time.time()) + 3600
    seed_usage(w, 0.5, resets_at)
    tick(w)
    seed_usage(w, 0.85, resets_at)
    # Without the setting, as when you run the helper by hand: no alert.
    # Wait for any sender it started to end, then count.
    out = w.run(["cockpit-helper"])
    check(out.returncode == 0, f"cockpit-helper failed: {out.stderr.strip()}")
    w.wait(lambda: not senders(w), 20, "the senders to end")
    check(usage_events(w) == [], f"a run without --alerts sent: {usage_events(w)}")
    for _ in range(4):
        tick(w)
    w.wait(lambda: len(usage_events(w)) >= 1, 15, "the 80% event")
    seed_usage(w, 0.96, resets_at)
    tick(w)
    w.wait(lambda: len(usage_events(w)) >= 2, 15, "the 95% event")
    got = usage_events(w)
    check(len(got) == 2, f"not 2 events: {got}")
    first, second = got
    check(
        (first["level"], first["used_percent"]) == (80, 85),
        f"wrong first event: {first}",
    )
    check(
        (second["level"], second["used_percent"]) == (95, 96),
        f"wrong second event: {second}",
    )
    for e in got:
        check(
            e["event"] == "usage_warning"
            and e["provider"] == "claude"
            and e["resets_at"] == resets_at
            and e["window_minutes"] == 300
            and e["message"].startswith("Claude: "),
            f"wrong event: {e}",
        )

    # More runs in the same window send nothing more. A new window starts
    # over, so its 80% event is the next one.
    for _ in range(3):
        tick(w)
    later = resets_at + 5 * 3600
    seed_usage(w, 0.81, later)
    tick(w)
    w.wait(lambda: len(usage_events(w)) >= 3, 15, "the 80% event of the new window")
    got = usage_events(w)
    check(len(got) == 3, f"an event came twice: {got}")
    check(
        (got[2]["level"], got[2]["resets_at"]) == (80, later),
        f"wrong event for the new window: {got[2]}",
    )


@scenario
def usage_reset_lists_stopped_panes(w: World) -> None:
    """At the reset of a Claude limit, one event lists the panes it stopped."""
    stopped = Scene(
        title="Fix the flaky upload test",
        lines=["> Fix the flaky upload test", "", LIMIT_LINE],
    )
    w.tab(
        "limits",
        Agent("copperfox-api", stopped),
        # Idle, but not stopped by the limit.
        Agent("mossgate-web", Scene(title="Dark mode", lines=["● Done."])),
        # Went on after the limit: it works again.
        Agent(
            "driftnote-cli",
            Scene(title="Read env vars", state="working", lines=[LIMIT_LINE]),
        ),
        # Stopped by the weekly limit, which this reset does not clear.
        Agent(
            "ashgrove-docs",
            Scene(
                title="Install guide",
                lines=["  ⎿  You've hit your weekly limit · resets Dec 7, 5am"],
            ),
        ),
    )
    w.start(tree=False)
    w.wait(lambda: len(w.agent_panes()) == 4, 20, "the four agents")
    pane = w.pane("Fix the flaky upload test")["id"]

    # One window that reaches 90%, then 100%, and resets a few seconds later.
    resets_at = int(time.time()) + 8
    seed_usage(w, 0.9, resets_at)
    tick(w)
    w.wait(lambda: len(usage_events(w)) == 1, 15, "the 80% event")
    seed_usage(w, 1.0, resets_at)
    tick(w)

    def reset_sent() -> bool:
        tick(w)
        return any(e["event"] == "usage_reset" for e in usage_events(w))

    w.wait(reset_sent, 30, "the reset event")
    # More ticks after the reset send no second one. Wait until no sender
    # they might have started runs, then count.
    for _ in range(3):
        tick(w)
    w.wait(lambda: not senders(w), 20, "the senders to end")
    resets = [e for e in usage_events(w) if e["event"] == "usage_reset"]
    check(len(resets) == 1, f"not one reset event: {resets}")
    reset = resets[0]
    check(
        reset["provider"] == "claude" and reset["resets_at"] == resets_at,
        f"wrong reset event: {reset}",
    )
    want = [
        {
            "session": w.session,
            "tab": "limits",
            "pane_id": pane,
            "pane_title": "Fix the flaky upload test",
            "folder": str(w.repo("copperfox-api")),
        }
    ]
    check(reset["panes"] == want, f"wrong panes: {reset['panes']}")
    check(reset["panes_complete"] is True, f"panes_complete: {reset}")
    check(
        reset["message"] == "Claude limit reset: 1 pane can go on",
        f"message: {reset['message']!r}",
    )
    # Nothing was typed into any pane. The fake claude logs every key.
    typed = [l for l in w.claude_log.read_text().splitlines() if " typed " in l]
    check(typed == [], f"keys were typed into a pane: {typed}")
    check(w.blocked() == [], f"the guard blocked: {w.blocked()}")
