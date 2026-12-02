"""The end-to-end scenarios. Each one gets a fresh `World` that is set up but
not started, and raises `Failure` when a check does not hold.

To add one: write a function that takes the world, decorate it with
`@scenario`, and give it a one-line docstring. `office(w)` gives the usual
fake team; `w.start()` starts the session.
"""

from __future__ import annotations

import json
import re
import shutil
from collections.abc import Callable

from fixture import DARK, ENV, GUIDE, RATE, RETRY, office, pr_url, tag
from kit import Failure, World, flock, kdl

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
            re.search(rf"─ {repo}  {re.escape(str(w.code / repo))}", screen),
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
    """`→` shows the permission question; a digit answers it in the pane."""
    office(w)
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
