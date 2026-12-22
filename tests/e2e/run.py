#!/usr/bin/env python3
"""Run the end-to-end tests, or the demo session.

    run.py [--keep] [--list] [scenario ...]   run the scenarios, all by default
    run.py demo start                         start the demo session, detached
    run.py demo attach [--cue CUE ...]        attach this terminal to it
    run.py demo cue                           play the next cue, on Ctrl+]
    run.py demo shell [--fresh]               a bash in the demo world
    run.py demo stop                          stop it and remove it
    run.py demo check                         fail if real names show on screen

Each scenario runs in its own throwaway world (see kit.py). `--keep` keeps
the world folder of a failed scenario to look at. Its processes are stopped
either way.
"""

from __future__ import annotations

import argparse
import json
import os
import shlex
import signal
import sys
import time
import traceback
from pathlib import Path

# The kit is a few local modules: no .pyc files in the checkout.
sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))

import fixture
import kit
from scenarios import SCENARIOS, poke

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


def fake_gh_calls(w: kit.World) -> str:
    """The last calls to the fake gh, and the PR answers it has now."""
    answers = sorted(p.name for p in w.gh_dir.glob("pr-*.json"))
    calls = tail(w.gh_dir / "calls.log", 40)
    return f"{calls}\nanswers now: {', '.join(answers) or '(none)'}"


def run_tests(names: list[str], keep: bool) -> int:
    unknown = [n for n in names if n not in SCENARIOS]
    if unknown:
        print(f"unknown scenario: {', '.join(unknown)}. See --list.")
        return 2
    for root in kit.sweep_stale():
        print(f"cleaned a world left by a dead run: {root}")
    # With the bar: some scenarios check what it shows.
    build = kit.build(wasm=True)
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
                # What cockpit-pr did, the tags it left, and what gh answered.
                cockpit = w.cache / "zellij-cockpit"
                print(f"--- {name}: cockpit-pr log\n{tail(cockpit / 'pr.log', 40)}")
                for path in sorted((cockpit / "prs").glob("*.json")):
                    # The watcher still runs, and can remove a tag meanwhile.
                    try:
                        mtime = path.stat().st_mtime
                    except OSError:
                        print(f"--- {name}: tag {path.name} (gone)")
                        continue
                    saved = time.strftime("%H:%M:%S", time.localtime(mtime))
                    ms = int(mtime * 1000) % 1000
                    print(f"--- {name}: tag {path.name}, saved {saved}.{ms:03}")
                    print(tail(path, 40))
                # The tail above is mostly reads: the renames tell more.
                renames = [l for l in tail(w.guard_log, 10**6).splitlines() if "rename" in l]
                print(f"--- {name}: renames\n" + "\n".join(renames or ["(none)"]))
                print(f"--- {name}: fake gh calls\n{fake_gh_calls(w)}")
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
        popup=True,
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
    titles, PR badges and past conversations each time. It looks like the
    zellij of a real user: agent panes in tabs, the cockpit bar on top, and
    Alt t opens the tree over them."""
    demo_stop()
    build = kit.build(wasm=True)
    w = demo_world(build)
    w.setup()
    try:
        fixture.office(w)
        w.start(tree=False)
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
        # Each clip starts on the first tab, with its PR tag in the frame.
        w.zellij("go-to-tab", "1")
        w.wait(lambda: w.tab_name() == fixture.DEMO_PRS[0][1], 10, "the first tab")
        w.wait_screen(f"#{fixture.DEMO_PRS[0][2]} CI", 10)
    except BaseException:
        w.cleanup()
        raise
    (DEMO_ROOT / "env.json").write_text(json.dumps(w.env()))
    print(f"demo session '{DEMO_SESSION}' is ready in {DEMO_ROOT}")
    print("attach: just demo-attach    stop: just demo-stop")
    return 0


def demo_env() -> dict[str, str]:
    return json.loads((DEMO_ROOT / "env.json").read_text())


def demo_tmux(env: dict[str, str], *args: str) -> str:
    out = kit.subprocess.run(
        ["tmux", "-L", DEMO_ROOT.name, *args],
        env=env,
        capture_output=True,
        text=True,
        timeout=10,
        check=True,
    )
    return out.stdout


def demo_attach(cues: list[str]) -> int:
    """Attach this terminal. Each Ctrl+] then plays the next cue: from
    `--cue`, then from the file that $DEMO_CUES names, one per line. vhs
    can only press keys, so a tape presses Ctrl+] for a click or a change
    that happens on its own, like an agent that finishes. See demo_cue."""
    env = demo_env()
    listed = os.environ.get("DEMO_CUES")
    if listed:
        cues = cues + [
            line.strip()
            for line in Path(listed).read_text().splitlines()
            if line.strip()
        ]
    (DEMO_ROOT / "cues.json").write_text(json.dumps(cues))
    if cues:
        # Quiet: tmux would show the output of run-shell over the pane.
        log = DEMO_ROOT / "cue.log"
        cmd = f"'{sys.executable}' '{Path(__file__).resolve()}' demo cue >>'{log}' 2>&1"
        demo_tmux(env, "bind-key", "-n", "C-]", "run-shell", "-b", cmd)
    os.execve(
        "/usr/bin/env",
        ["env", "tmux", "-L", DEMO_ROOT.name, "attach", "-t", "main"],
        env,
    )


def demo_cue() -> int:
    """Play the next cue of `attach`:

    click TAB                 click the tab named TAB on the bar
    agent SESSION key=value   send the fake claude of that conversation a
                              cue: state=, kind=, msg=, and line= (many)
    usage key=value           change the bar numbers: cpu=, mem= (GB used),
                              cost=, tokens=, used= (5h window, 0 to 1),
                              left= (minutes)
    pr NUMBER key=value       what the fake gh says about the PR from now on:
                              ci=, review=, threads=, state=, draft=,
                              conflict=. Then cockpit-pr refreshes the tags
    tag TITLE REPO NUMBER key=value
                              the pane titled TITLE opens PR NUMBER of REPO,
                              as after `gh pr create`. The keys are those of pr
    """
    env = demo_env()
    cues = DEMO_ROOT / "cues.json"
    todo = json.loads(cues.read_text())
    if not todo:
        print("demo cue: no cue left")
        return 1
    cue, rest = todo[0], todo[1:]
    cues.write_text(json.dumps(rest))
    words = shlex.split(cue)
    action, args = words[0], words[1:]
    if action == "click":
        return cue_click(env, " ".join(args))
    pairs = [a.partition("=") for a in args if "=" in a]
    if action == "agent":
        return cue_agent(env, args[0], [(k, v) for k, _, v in pairs])
    if action == "usage":
        return cue_usage(env, {k: v for k, _, v in pairs})
    if action == "pr":
        return cue_pr(int(args[0]), {k: v for k, _, v in pairs})
    if action == "tag":
        title, repo, number = args[0], args[1], int(args[2])
        return cue_pr(number, {k: v for k, _, v in pairs}, tag=(title, repo))
    print(f"demo cue: unknown cue {cue!r}")
    return 1


def cue_click(env: dict[str, str], tab: str) -> int:
    """tmux passes the mouse report to zellij as if the terminal sent it."""
    bar = demo_tmux(env, "capture-pane", "-p", "-t", "main").splitlines()[0]
    at = bar.find(f" {tab} ")
    if at < 0:
        print(f"demo cue: no tab {tab!r} on the bar: {bar!r}")
        return 1
    # Mouse reports count columns from 1. Click the middle of the name.
    col = at + 1 + 1 + len(tab) // 2
    press = f"\x1b[<0;{col};1M\x1b[<0;{col};1m"
    demo_tmux(env, "send-keys", "-t", "main", "-l", press)
    return 0


def cue_agent(env: dict[str, str], session: str, keys: list[tuple[str, str]]) -> int:
    """Write the cue file of the fake claude, then wake it with SIGUSR1."""
    sessions = Path(env["HOME"]) / ".claude" / "sessions"
    pid = next(
        (
            int(f.stem)
            for f in sessions.glob("*.json")
            if json.loads(f.read_text()).get("sessionId") == session
        ),
        None,
    )
    if pid is None:
        print(f"demo cue: no fake claude runs conversation {session!r}")
        return 1
    cue = Path(env["FAKE_CLAUDE_CUES"]) / session
    cue.write_text("".join(f"{k} {v}\n" for k, v in keys))
    os.kill(pid, signal.SIGUSR1)
    return 0


def cue_pr(
    number: int, keys: dict[str, str], tag: tuple[str, str] | None = None
) -> int:
    """Change the PR on the fake GitHub, then refresh the tags now: the
    watcher would take up to 20 seconds. With `tag` (a pane title and a
    repo), that pane opens the PR first."""
    w = demo_saved()
    if w is None:
        print("demo cue: no demo runs")
        return 1
    answer: dict[str, object] = {}
    for key in ["ci", "review", "state"]:
        if key in keys:
            answer[key] = keys[key]
    for key in ["draft", "conflict"]:
        if key in keys:
            answer[key] = keys[key] == "true"
    if "threads" in keys:
        answer["threads"] = int(keys["threads"])
    w.pr_answer(number, **answer)
    if tag:
        fixture.tag(w, tag[0], tag[1], number)
    poke(w)
    out = w.run(["cockpit-pr", "refresh"], timeout=60)
    if out.returncode != 0:
        print(f"demo cue: cockpit-pr refresh failed: {out.stderr}")
        return 1
    return 0


def cue_usage(env: dict[str, str], keys: dict[str, str]) -> int:
    """The numbers of fakes/demo-helper, with some changed."""
    gib = 1073741824
    metrics = {
        "cpu": float(keys.get("cpu", 23.0)),
        "mem_used": int(float(keys.get("mem", 9.4)) * gib),
        "mem_total": 32 * gib,
        "swap_used": 0,
        "swap_total": 0,
        "mem_pressure": None,
        "claude": {
            "present": True,
            "today_cost": float(keys.get("cost", 4.82)),
            "today_tokens": int(float(keys.get("tokens", 1250000))),
            "block_active": True,
            "block_cost": 2.1,
            "block_tokens": 610000,
            "block_elapsed_frac": float(keys.get("used", 0.38)),
            "block_is_quota": True,
            "block_remaining_min": float(keys.get("left", 142.0)),
            "block_window_min": 300.0,
        },
        "codex": {"present": False},
    }
    path = Path(env["FAKE_METRICS"])
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(metrics))
    tmp.replace(path)
    return 0


def demo_shell(fresh: bool) -> int:
    """A bash in the demo world, with a made-up prompt, for clips that run
    commands. It reaches the demo session like the tree does. With `fresh`,
    its HOME is a new user's folder, with the cockpit binaries in place but
    not set up, so `cockpit-setup` only sees made-up files."""
    env = demo_env()
    home = Path(env["HOME"])
    if fresh:
        home = DEMO_ROOT / "fresh"
        fresh_home(home, DEMO_ROOT / "bin")
        env["HOME"] = str(home)
        # Setup then finds ~/.config/zellij, as on a new computer.
        env.pop("ZELLIJ_CONFIG_DIR", None)
        env.pop("XDG_CONFIG_HOME", None)
    env["PATH"] = f"{home / '.local' / 'bin'}:{env['PATH']}"
    env["PS1"] = r"\[\e[1;32m\]demo@cockpit\[\e[0m\]:\[\e[1;34m\]\w\[\e[0m\]$ "
    env["HISTFILE"] = "/dev/null"
    os.chdir(home)
    os.execve("/usr/bin/env", ["env", "bash", "--noprofile", "--norc", "-i"], env)


def fresh_home(home: Path, bin_dir: Path) -> None:
    """A user who ran `just install`, and has a short zellij config and
    Claude Code settings of their own."""
    plugins = home / ".config" / "zellij" / "plugins"
    plugins.mkdir(parents=True, exist_ok=True)
    (home / ".local" / "bin").mkdir(parents=True, exist_ok=True)
    for name in [
        "zellij-cockpit.wasm",
        "cockpit-helper",
        "cockpit-pr",
        "cockpit-tree",
        "cockpit-restart",
        "cockpit-setup",
    ]:
        target = plugins / name
        if not target.exists():
            target.symlink_to(bin_dir / name)
    (home / ".config" / "zellij" / "config.kdl").write_text(
        "// My zellij config\n"
        "pane_frames true\n"
        "copy_on_select true\n"
        'scrollback_editor "vim"\n'
    )
    (home / ".claude").mkdir(exist_ok=True)
    (home / ".claude" / "settings.json").write_text(
        json.dumps({"permissions": {"allow": ["Bash(cargo test:*)"]}}, indent=2) + "\n"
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
    secrets = kit.real_names()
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


def demo_main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="run.py demo")
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("start", help="start the demo session, detached")
    attach = sub.add_parser("attach", help="attach this terminal to it")
    attach.add_argument(
        "--cue",
        action="append",
        default=[],
        help="each Ctrl+] plays the next cue, see `demo cue`",
    )
    sub.add_parser("cue", help="play the next cue given to attach")
    shell = sub.add_parser("shell", help="a bash in the demo world")
    shell.add_argument(
        "--fresh", action="store_true", help="in the home of a new user, for setup"
    )
    sub.add_parser("stop", help="stop it and remove it")
    sub.add_parser("check", help="fail if real names show on screen")
    args = parser.parse_args(argv)
    if args.action == "start":
        return demo_start()
    if args.action == "attach":
        return demo_attach(args.cue)
    if args.action == "cue":
        return demo_cue()
    if args.action == "shell":
        return demo_shell(args.fresh)
    if args.action == "stop":
        demo_stop()
        return 0
    return demo_check()


def main() -> int:
    if sys.argv[1:2] == ["demo"]:
        stop_on_signals()
        return demo_main(sys.argv[2:])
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
    return run_tests(args.names, args.keep)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        print("\ninterrupted: cleaned up")
        sys.exit(130)
