#!/usr/bin/env python3
"""Run the end-to-end tests, or the demo session.

    run.py [--keep] [--list] [scenario ...]   run the scenarios, all by default
    run.py demo start                         start the demo session, detached
    run.py demo attach                        attach this terminal to it
    run.py demo stop                          stop it and remove it
    run.py demo check                         fail if real names show on screen

Each scenario runs in its own throwaway world (see kit.py). `--keep` keeps
the world folder of a failed scenario to look at. Its processes are stopped
either way.
"""

from __future__ import annotations

import argparse
import getpass
import json
import os
import signal
import socket
import sys
import time
import traceback
from pathlib import Path

# The kit is a few local modules: no .pyc files in the checkout.
sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))

import fixture
import kit
from scenarios import SCENARIOS

# The scenario names line up in one column.
NAME_WIDTH = max(map(len, SCENARIOS))

DEMO_ROOT = kit.TMP / "zc-demo"
# Not a name a real session is likely to have.
DEMO_SESSION = "zc-demo"
# The size the demo starts at. A terminal that attaches resizes it.
DEMO_SIZE = (160, 45)


def stop_on_signals() -> None:
    """Turn SIGTERM and SIGHUP into an exception, so cleanup always runs."""

    def raise_interrupt(signum, frame):
        raise KeyboardInterrupt(f"signal {signum}")

    signal.signal(signal.SIGTERM, raise_interrupt)
    signal.signal(signal.SIGHUP, raise_interrupt)


def tail(path: Path, n: int = 15) -> str:
    try:
        lines = path.read_text(errors="replace").splitlines()
    except OSError:
        return "(missing)"
    return "\n".join(lines[-n:]) or "(empty)"


def run_tests(names: list[str], keep: bool) -> int:
    unknown = [n for n in names if n not in SCENARIOS]
    if unknown:
        print(f"unknown scenario: {', '.join(unknown)}. See --list.")
        return 2
    for root in kit.sweep_stale():
        print(f"cleaned a world left by a dead run: {root}")
    build = kit.build()
    print(f"zellij: {build.zellij}")
    chosen = names or list(SCENARIOS)
    results = []
    for name in chosen:
        fn = SCENARIOS[name]
        started = time.monotonic()
        error = None
        allowed = blocked = 0
        with kit.World(build) as w:
            w.keep = keep
            try:
                fn(w)
                unexpected = [b for b in w.blocked() if b not in w.expected_blocked]
                if unexpected:
                    raise kit.Failure(f"the guard blocked: {unexpected}")
            except kit.Failure as e:
                error = str(e)
            except Exception:  # noqa: BLE001 - any error fails the scenario, with its trace
                error = traceback.format_exc()
            if error:
                try:
                    screen = w.screen()
                except kit.Failure as e:
                    screen = f"(no screen: {e})"
                print(f"\n--- {name}: last screen\n{screen.rstrip()}")
                print(f"--- {name}: guard log\n{tail(w.guard_log)}")
                print(f"--- {name}: fake claude log\n{tail(w.claude_log)}")
                print(
                    f"--- {name}: zellij client errors\n{tail(w.root / 'client.err')}"
                )
                if keep:
                    print(f"--- kept {w.root}")
            log = w.guard_log.read_text().splitlines()
            allowed = sum(" ALLOW " in l for l in log)
            blocked = sum(" BLOCKED " in l for l in log)
        left = kit.marked(w.id)
        if left and not error:
            error = f"processes left after cleanup: {left}"
        took = time.monotonic() - started
        verdict = "PASS" if error is None else "FAIL"
        guard = f"guard {allowed} allowed, {blocked} blocked"
        print(
            f"{verdict}  {name:<{NAME_WIDTH}} {took:5.1f}s  {guard}  {fn.__doc__.splitlines()[0]}"
        )
        if error:
            print(f"      {error.strip()}")
        results.append((name, error))
    failed = [n for n, e in results if e]
    print(
        f"\n{len(results) - len(failed)} passed, {len(failed)} failed"
        + (f": {', '.join(failed)}" if failed else "")
    )
    return 1 if failed else 0


# ------------------------------------------------------------------ demo


def demo_world(build: kit.Build | None, world_id: str | None = None) -> kit.World:
    w = kit.World(
        build,
        root=DEMO_ROOT,
        session=DEMO_SESSION,
        user="demo",
        size=DEMO_SIZE,
        bar=True,
        world_id=world_id,
    )
    w.helper = "demo-helper"
    return w


def demo_saved() -> kit.World | None:
    try:
        world_id = (DEMO_ROOT / "id").read_text().strip()
    except OSError:
        return None
    return demo_world(None, world_id)


def demo_stop() -> None:
    w = demo_saved()
    if w:
        w.cleanup()
    elif DEMO_ROOT.exists():
        kit.remove_root(DEMO_ROOT)


def demo_start() -> int:
    """A fresh demo session in a fixed state: same repos, panes, tabs,
    titles, PR badges and past conversations each time."""
    demo_stop()
    build = kit.build(wasm=True)
    w = demo_world(build)
    w.setup()
    try:
        fixture.office(w)
        w.start()
        for title, repo, number, answer in fixture.DEMO_PRS:
            w.pr_answer(number, **answer)
            fixture.tag(w, title, repo, number)
        # New tags are due at once. Without this, the ones tagged after the
        # watcher's first round wait 20 seconds for its next one.
        w.run(["cockpit-pr", "refresh"], timeout=60)
        for title, _, number, _ in fixture.DEMO_PRS:
            w.wait(
                lambda title=title: w.pane(title)["title"].count("CI") == 1,
                20,
                f"the badges of PR #{number}",
            )
        w.go_to_tree()
        # Each clip starts with the tree on the first pane, no filter, and
        # every PR row drawn.
        w.keys("g")
        for _, _, number, _ in fixture.DEMO_PRS:
            w.wait_screen(f"PR #{number} ", 10)
        w.wait_screen("done, not seen yet", 10)
    except BaseException:
        w.cleanup()
        raise
    (DEMO_ROOT / "env.json").write_text(json.dumps(w.env()))
    print(f"demo session '{DEMO_SESSION}' is ready in {DEMO_ROOT}")
    print("attach: just demo-attach    stop: just demo-stop")
    return 0


def demo_attach() -> int:
    env = json.loads((DEMO_ROOT / "env.json").read_text())
    os.execve(
        "/usr/bin/env",
        ["env", "tmux", "-L", DEMO_ROOT.name, "attach", "-t", "main"],
        env,
    )


def demo_check() -> int:
    """Start a fresh demo, look at every tab for real names (user, host,
    home, this checkout's path), then stop it. Looking at a tab marks its
    panes as seen, so the check never runs on the demo you record."""
    demo_start()
    try:
        return check_tabs(demo_saved())
    finally:
        demo_stop()


def check_tabs(w: kit.World) -> int:
    secrets = {getpass.getuser(), socket.gethostname(), str(Path.home()), str(kit.REPO)}
    for line in kit.subprocess.run(
        ["git", "config", "user.name"], capture_output=True, text=True, cwd=kit.REPO
    ).stdout.splitlines():
        secrets.add(line.strip())
    secrets.discard("")
    tabs = [t["name"] for t in json.loads(w.zellij("list-tabs", "--json"))]
    found = []
    for i, name in enumerate(tabs):
        w.zellij("go-to-tab", str(i + 1))
        w.wait(lambda name=name: w.tab_name() == name, 10, f"tab {name}")
        time.sleep(0.5)  # let the tab draw: there is nothing else to wait on
        screen = w.screen()
        for s in secrets:
            if s.lower() in screen.lower():
                found.append((name, s))
    if found:
        for tab, s in found:
            print(f"FAIL  tab {tab!r} shows {s!r}")
        return 1
    print(f"PASS  {len(tabs)} tabs checked, no real user, host, home or path on screen")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("names", nargs="*", help="scenarios to run, or: demo <action>")
    parser.add_argument(
        "--keep", action="store_true", help="keep the folder of a failed scenario"
    )
    parser.add_argument("--list", action="store_true", help="list the scenarios")
    args = parser.parse_args()
    stop_on_signals()
    if args.list:
        for name, fn in SCENARIOS.items():
            print(f"{name:<{NAME_WIDTH}} {fn.__doc__.splitlines()[0]}")
        return 0
    if args.names[:1] == ["demo"]:
        action = args.names[1] if len(args.names) > 1 else ""
        actions = {
            "start": demo_start,
            "attach": demo_attach,
            "stop": lambda: demo_stop() or 0,
            "check": demo_check,
        }
        if action not in actions:
            print("usage: run.py demo start|attach|stop|check")
            return 2
        return actions[action]()
    return run_tests(args.names, args.keep)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        print("\ninterrupted: cleaned up")
        sys.exit(130)
