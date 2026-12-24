"""The end-to-end test kit: a throwaway zellij world, cut off from yours.

A `World` is one folder, /tmp/zc-e2e-<id>, that holds everything:

- a fake HOME and XDG folders, so no real config, cache or ~/.claude is read,
- its own ZELLIJ_SOCKET_DIR, so the live zellij sessions are not even visible,
- its own tmux server, which runs the zellij client, so keys can be sent and
  the screen read,
- a `bin` folder first on PATH, with the guard `zellij`, a fake `claude`,
  a fake `gh`, fake openers, and copies of the cockpit binaries.

Every process of a world gets ZC_E2E_ID=<id> in its environment. Cleanup
kills the session, then the tmux server, then every process left with that
mark, then removes the folder. It never kills by name.

Only the Python standard library is used. Linux only: cleanup reads /proc.
"""

from __future__ import annotations

import fcntl
import getpass
import json
import os
import pty
import re
import select
import secrets
import shutil
import signal
import socket
import subprocess
import time
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path
from typing import Self

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
FAKES = HERE / "fakes"
TMP = Path("/tmp")
# World folders live here. Short, because Unix socket paths are short.
PREFIX = "zc-e2e-"


class Failure(Exception):
    """A scenario check that did not hold."""


def real_names() -> set[str]:
    """Words that must never show in the demo: the user, the host, the home
    folder, this checkout's path, the git name and email, and the GitHub
    owner of this repo. Checked without case."""
    names = {getpass.getuser(), socket.gethostname(), str(Path.home()), str(REPO)}
    for key in ["user.name", "user.email"]:
        names.add(git_config(key))
    remote = git_config("remote.origin.url")
    found = re.search(r"github\.com[:/]([^/]+)/", remote)
    if found:
        names.add(found.group(1))
    names.discard("")
    return names


def git_config(key: str) -> str:
    out = subprocess.run(
        ["git", "config", key], capture_output=True, text=True, cwd=REPO, check=False
    )
    return out.stdout.strip()


# ---------------------------------------------------------------- building


def real_zellij() -> str:
    """The real zellij 0.46 binary, by absolute path. ZELLIJ_BIN wins."""
    candidates = []
    if os.environ.get("ZELLIJ_BIN"):
        candidates.append(os.environ["ZELLIJ_BIN"])
    else:
        if shutil.which("mise"):
            out = subprocess.run(
                ["mise", "which", "zellij"], capture_output=True, text=True, check=False
            )
            if out.returncode == 0 and out.stdout.strip():
                candidates.append(out.stdout.strip())
        found = shutil.which("zellij")
        if found:
            candidates.append(os.path.realpath(found))
    for path in candidates:
        try:
            version = subprocess.run(
                [path, "--version"],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            ).stdout.strip()
        except OSError:
            continue
        if version.startswith("zellij 0.46."):
            return path
    raise SystemExit(
        "e2e: no zellij 0.46.x found. Set ZELLIJ_BIN to the real zellij binary."
    )


@dataclass
class Build:
    """The binaries every world copies into its bin folder."""

    zellij: str
    files: dict[str, Path]


def build(wasm: bool = False) -> Build:
    """Build the cockpit binaries and the fake claude once per run."""
    zellij = real_zellij()
    bins = [
        "cockpit-tree",
        "cockpit-pr",
        "cockpit-helper",
        "cockpit-restart",
        "cockpit-setup",
    ]
    cmd = ["cargo", "build", "--quiet", "--features", "native"]
    for b in bins:
        cmd += ["--bin", b]
    subprocess.run(cmd, cwd=REPO, check=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR") or (REPO / "target")).resolve()
    files = {b: target / "debug" / b for b in bins}
    out = target / "e2e"
    out.mkdir(parents=True, exist_ok=True)
    claude = out / "claude"
    subprocess.run(
        ["cc", "-O2", "-Wall", "-o", str(claude), str(FAKES / "claude.c")],
        check=True,
    )
    files["claude"] = claude
    if wasm:
        subprocess.run(
            [
                "cargo",
                "build",
                "--quiet",
                "--release",
                "--target",
                "wasm32-wasip1",
                "--bin",
                "zellij-cockpit",
                "--features",
                "plugin",
            ],
            cwd=REPO,
            check=True,
        )
        files["zellij-cockpit.wasm"] = (
            target / "wasm32-wasip1" / "release" / "zellij-cockpit.wasm"
        )
    return Build(zellij=zellij, files=files)


# ------------------------------------------------------------ world spec


@dataclass
class Scene:
    """What a fake claude shows. See fakes/claude.c for each field."""

    title: str
    state: str = "idle"
    msg: str = ""
    session: str = ""
    lines: list[str] = field(default_factory=list)
    tasks: list[tuple[str, str]] = field(default_factory=list)
    dialog: str = ""
    body: list[str] = field(default_factory=list)
    question: str = ""
    choices: list[str] = field(default_factory=list)
    panel: str = ""
    name: str = ""
    # A question form: ("form" or "formmulti", "tab|question"), then
    # ("option", "label|description") lines, and maybe ("formvanish", "").
    form: list[tuple[str, str]] = field(default_factory=list)

    def text(self) -> str:
        out = [f"title {self.title}", f"state {self.state}"]
        if self.msg:
            out.append(f"msg {self.msg}")
        if self.session:
            out.append(f"session {self.session}")
        out += [f"line {line}" for line in self.lines]
        out += [f"task {tid} {title}" for tid, title in self.tasks]
        if self.dialog:
            out.append(f"dialog {self.dialog}")
            out += [f"body {b}" for b in self.body]
            if self.question:
                out.append(f"question {self.question}")
            out += [f"choice {c}" for c in self.choices]
        if self.panel:
            out.append(f"panel {self.panel}")
        if self.name:
            out.append(f"name {self.name}")
        out += [f"{key} {value}".rstrip() for key, value in self.form]
        return "\n".join(out) + "\n"


@dataclass
class Agent:
    """One pane that runs the fake claude."""

    repo: str
    scene: Scene


@dataclass
class Tab:
    name: str
    agents: list[Agent]


def kdl(s: str) -> str:
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


# ------------------------------------------------------------------ world


def pr_object(
    *,
    state: str = "OPEN",
    ci: str | None = None,
    review: str | None = None,
    threads: int = 0,
    draft: bool = False,
    conflict: bool = False,
) -> dict:
    """The fields of a PR that src/pr.rs reads for its badges."""
    return {
        "state": state,
        "isDraft": draft,
        "mergeable": "CONFLICTING" if conflict else "MERGEABLE",
        "mergeStateStatus": "CLEAN"
        if review == "APPROVED" and ci == "SUCCESS"
        else "BLOCKED",
        "reviewDecision": review,
        "author": {"login": "dev"},
        "commits": {
            "nodes": [
                {
                    "commit": {
                        "committedDate": "2026-11-30T15:00:00Z",
                        "author": {"user": {"login": "dev"}},
                        "committer": {"user": {"login": "dev"}},
                        "statusCheckRollup": {"state": ci} if ci else None,
                    }
                }
            ]
        },
        "latestReviews": {"nodes": [{"state": review}] if review else []},
        "reviews": {"nodes": []},
        "reviewThreads": {"nodes": [{"isResolved": False}] * threads},
        "comments": {"nodes": []},
    }


def open_pr(url: str, number: int, title: str, repo: str, updated: str, **badges) -> dict:
    """One PR of the open PR list: `repo` is `owner/name`, `updated` is
    GitHub's `updatedAt`, and `badges` go to `pr_object`."""
    return {
        "url": url,
        "number": number,
        "title": title,
        "updatedAt": updated,
        "repository": {"nameWithOwner": repo},
        **pr_object(**badges),
    }


class World:
    """A throwaway zellij world. Use it as a context manager: leaving the
    `with` block always cleans up, also on an error or Ctrl+C."""

    def __init__(
        self,
        build: Build,
        *,
        root: Path | None = None,
        session: str | None = None,
        user: str = "tester",
        size: tuple[int, int] = (180, 48),
        bar: bool = False,
        popup: bool = False,
        world_id: str | None = None,
    ):
        self.build = build
        self.id = world_id or secrets.token_hex(3)
        self.root = root or TMP / f"{PREFIX}{self.id}"
        self.session = session or f"{PREFIX}{self.id}"
        self.tmux_name = self.root.name
        self.user = user
        self.size = size
        self.bar = bar
        # The setup of a real user, for the demo: the tree is no tab, but a
        # floating pane that Alt t opens. Only the cockpit bar, no zellij
        # status bar, and the cockpit theme with full pane frames.
        self.popup = popup
        # The program the bar runs for its numbers. The demo uses a fake one
        # with fixed numbers, so each clip shows the same bar.
        self.helper = "cockpit-helper"
        # The PATH of the tree pane. None: the world's PATH. A scenario sets
        # it to run the tree without the guard `zellij`, or with a broken one.
        self.tree_path: str | None = None
        self.keep = False
        self.home = self.root / "home"
        self.bin = self.root / "bin"
        self.code = self.home / "code"
        self.sock = self.root / "s"
        self.config = self.root / "config"
        self.cache = self.root / "cache"
        self.data = self.root / "data"
        self.gh_dir = self.root / "gh"
        self.scenes = self.root / "scenes"
        self.guard_log = self.root / "guard.log"
        self.claude_log = self.root / "claude.log"
        self.notify_log = self.root / "notify.jsonl"
        self.open_log = self.root / "open.log"
        # Guard lines a scenario sends on purpose, and expects BLOCKED.
        self.expected_blocked: list[str] = []
        self.tabs: list[Tab] = []

    # ---- lifecycle

    def __enter__(self) -> Self:
        self.setup()
        return self

    def __exit__(self, *exc) -> None:
        self.cleanup()

    def env(self, **extra: str) -> dict[str, str]:
        """The whole environment of every process in the world. It starts
        from nothing, so no ZELLIJ, ZELLIJ_SESSION_NAME or ZELLIJ_PANE_ID
        leaks in from the session you run the tests from."""
        env = {
            "HOME": str(self.home),
            "USER": self.user,
            "LOGNAME": self.user,
            "SHELL": "/bin/bash",
            "TERM": "xterm-256color",
            "COLORTERM": "truecolor",
            "LANG": "C.UTF-8",
            "TZ": "America/Toronto",
            "PATH": f"{self.bin}:/usr/local/bin:/usr/bin:/bin",
            "XDG_CONFIG_HOME": str(self.config),
            "XDG_CACHE_HOME": str(self.cache),
            "XDG_DATA_HOME": str(self.data),
            "XDG_STATE_HOME": str(self.root / "state"),
            "XDG_RUNTIME_DIR": str(self.root / "run"),
            "TMUX_TMPDIR": str(self.root / "t"),
            "ZELLIJ_SOCKET_DIR": str(self.sock),
            "ZELLIJ_CONFIG_DIR": str(self.config / "zellij"),
            "GIT_CONFIG_NOSYSTEM": "1",
            "ZC_E2E_ID": self.id,
            "FAKE_GH_DIR": str(self.gh_dir),
            "FAKE_CLAUDE_LOG": str(self.claude_log),
            "FAKE_NOTIFY_LOG": str(self.notify_log),
            "FAKE_OPEN_LOG": str(self.open_log),
            # Live changes for demo clips: see `run.py demo cue`.
            "FAKE_CLAUDE_CUES": str(self.root / "cues"),
            "FAKE_METRICS": str(self.root / "metrics.json"),
        }
        if self.popup:
            # What the notify hook got, as text, for a clip to show.
            env["FAKE_NOTIFY_TEXT"] = str(self.home / "pr-events.log")
        env.update(extra)
        return env

    def setup(self) -> None:
        if self.root.exists():
            raise SystemExit(f"e2e: {self.root} already exists")
        for d in [
            self.home / ".claude" / "sessions",
            self.home / ".claude" / "projects",
            self.bin,
            self.code,
            self.config / "zellij",
            self.config / "zellij-cockpit",
            self.cache / "zellij",
            self.data,
            self.gh_dir,
            self.scenes,
            self.root / "state",
            self.root / "run",
            self.root / "cues",
            self.root / "t",
            self.sock,
        ]:
            d.mkdir(parents=True, exist_ok=True)
        os.chmod(self.root / "run", 0o700)
        (self.root / "runner.pid").write_text(f"{os.getpid()}\n")
        (self.root / "id").write_text(f"{self.id}\n")
        for f in [
            self.guard_log,
            self.claude_log,
            self.notify_log,
            self.open_log,
            self.gh_dir / "calls.log",
        ]:
            f.touch()

        # Copies, so pane titles and paths never show the real checkout.
        for name, src in self.build.files.items():
            shutil.copy2(src, self.bin / name)
        guard = (FAKES / "zellij-guard").read_text()
        for key, value in {
            "REAL": self.build.zellij,
            "SESSION": self.session,
            "SOCK": str(self.sock),
            "LOG": str(self.guard_log),
        }.items():
            if "'" in value:
                raise SystemExit(f"e2e: a quote in {value!r}")
            guard = guard.replace(f"@{key}@", value)
        self._exe(self.bin / "zellij", guard)
        shutil.copy2(FAKES / "gh", self.bin / "gh")
        shutil.copy2(FAKES / "demo-helper", self.bin / "demo-helper")
        for opener in ["xdg-open", "open", "ssh", "wl-copy", "xclip", "pbcopy"]:
            shutil.copy2(FAKES / "open", self.bin / opener)
        shutil.copy2(FAKES / "notify", self.config / "zellij-cockpit" / "notify")
        for script in [
            self.bin / "demo-helper",
            self.bin / "gh",
            self.config / "zellij-cockpit" / "notify",
            *(
                self.bin / o
                for o in ["xdg-open", "open", "ssh", "wl-copy", "xclip", "pbcopy"]
            ),
        ]:
            script.chmod(0o755)

        # `n` and `R` start claude through `bash -lc`. A system profile may
        # reset PATH, so the login shell puts the world's bin first again.
        profile = (
            f'export PATH="{self.bin}:$PATH"\n'
            "export PS1='$ '\n"
            "[ -f ~/.bashrc ] && . ~/.bashrc\n"
        )
        (self.home / ".bash_profile").write_text(profile)
        # The system bashrc may title each pane user@host:dir, with the real
        # names. Here a shell pane is titled with its folder alone.
        (self.home / ".bashrc").write_text(
            "PS1='$ '\n"
            "unset PROMPT_COMMAND\n"
            "PROMPT_COMMAND='printf \"\\033]0;%s\\007\" \"${PWD/#$HOME/\\~}\"'\n"
        )
        (self.home / ".gitconfig").write_text(
            "[user]\n\tname = Test User\n\temail = test@example.invalid\n"
            "[init]\n\tdefaultBranch = main\n"
        )
        (self.config / "zellij" / "config.kdl").write_text(
            "show_startup_tips false\n"
            "show_release_notes false\n"
            "session_serialization false\n"
            "pane_frames true\n"
            'attention {\n    startup_card "never"\n}\n' + self.popup_config()
        )
        # Without this, zellij opens its first-run setup screen.
        (self.data / "zellij").mkdir(parents=True, exist_ok=True)
        (self.data / "zellij" / "desktop_integration.json").write_text(
            json.dumps(
                {
                    "flags": [
                        "DesktopAppIntroduced",
                        "WelcomeCardShown",
                        "WizardDismissed",
                        "ExitLineShown",
                        "RemindersOff",
                        "SetupNeverShow",
                    ],
                }
            )
        )
        tmux_conf = self.root / "tmux.conf"
        # tmux-256color draws italics, but not every system has it.
        has_tmux_term = (
            subprocess.run(
                ["infocmp", "tmux-256color"], capture_output=True, check=False
            ).returncode
            == 0
        )
        tmux_conf.write_text(
            "set -g status off\n"
            "set -g escape-time 0\n"
            "set -g default-terminal "
            + ("tmux-256color" if has_tmux_term else "screen-256color")
            + "\n"
        )

    def _exe(self, path: Path, text: str) -> None:
        path.write_text(text)
        path.chmod(0o755)

    # ---- the fake world

    def repo(self, name: str) -> Path:
        """A git repo under ~/code."""
        path = self.code / name
        if not path.exists():
            path.mkdir(parents=True)
            self.run(["git", "init", "-q", str(path)], check=True)
        return path

    def conversation(
        self,
        repo: str,
        conv_id: str,
        *,
        age_s: int,
        first: str = "",
        ai_title: str = "",
        custom_title: str = "",
    ) -> Path:
        """A past Claude Code conversation of `repo`, last changed `age_s`
        seconds ago. See src/conversations.rs for the records."""
        cwd = str(self.repo(repo))
        folder = re.sub(r"[^A-Za-z0-9]", "-", cwd)
        path = self.home / ".claude" / "projects" / folder / f"{conv_id}.jsonl"
        path.parent.mkdir(parents=True, exist_ok=True)
        records = [
            {
                "type": "user",
                "isMeta": True,
                "message": {
                    "content": "<local-command-caveat>Caveat</local-command-caveat>"
                },
            },
        ]
        if first:
            records.append(
                {
                    "type": "user",
                    "sessionId": conv_id,
                    "message": {"role": "user", "content": first},
                }
            )
        if ai_title:
            records.append(
                {"type": "ai-title", "aiTitle": ai_title, "sessionId": conv_id}
            )
        if custom_title:
            records.append(
                {
                    "type": "custom-title",
                    "customTitle": custom_title,
                    "sessionId": conv_id,
                }
            )
        path.write_text("".join(json.dumps(r) + "\n" for r in records))
        when = time.time() - age_s
        os.utime(path, (when, when))
        return path

    def tab(self, name: str, *agents: Agent) -> None:
        self.tabs.append(Tab(name, list(agents)))

    def pr_answer(
        self,
        number: int,
        *,
        state: str = "OPEN",
        ci: str | None = None,
        review: str | None = None,
        threads: int = 0,
        draft: bool = False,
        conflict: bool = False,
    ) -> None:
        """What the fake gh says about PR `number`: the `pullRequest` object
        of STATUS_QUERY in src/pr.rs."""
        answer = pr_object(
            state=state,
            ci=ci,
            review=review,
            threads=threads,
            draft=draft,
            conflict=conflict,
        )
        tmp = self.gh_dir / f".pr-{number}.json"
        tmp.write_text(json.dumps(answer))
        tmp.replace(self.gh_dir / f"pr-{number}.json")

    def open_prs(self, prs: list[dict]) -> None:
        """What the fake gh says about your open PRs: the
        `{totalCount, nodes}` of OPEN_PRS_QUERY in src/pr.rs. Each PR is an
        `open_pr` dict."""
        answer = {"totalCount": len(prs), "nodes": prs}
        tmp = self.gh_dir / ".open-prs.json"
        tmp.write_text(json.dumps(answer))
        tmp.replace(self.gh_dir / "open-prs.json")

    def popup_config(self) -> str:
        """With `popup`: the cockpit theme, full frames, and the Alt t and
        Alt r bindings that cockpit-setup adds."""
        if not self.popup:
            return ""
        # The fake notify hook writes each event's message here.
        (self.home / "pr-events.log").touch()
        # A notify hook as a user would write one, for a clip to show. The
        # demo runs the fake one in $XDG_CONFIG_HOME: this one sends nothing.
        # Each line fits in a pane a third of the window wide, so a clip
        # shows it without wrapping.
        hook = self.home / ".config" / "zellij-cockpit" / "notify"
        hook.parent.mkdir(parents=True, exist_ok=True)
        hook.write_text(
            "#!/bin/sh\n"
            "# Send each PR event to my phone.\n"
            "jq -r .message |\n"
            "  curl -s -d @- ntfy.sh/my-topic\n"
        )
        hook.chmod(0o755)
        themes = self.config / "zellij" / "themes"
        themes.mkdir(parents=True, exist_ok=True)
        shutil.copy2(REPO / "assets" / "themes" / "cockpit.kdl", themes / "cockpit.kdl")
        tree = kdl(str(self.bin / "cockpit-tree"))

        def bind(key: str, flag: str) -> str:
            return (
                f"        bind {kdl(key)} {{\n"
                f"            Run {tree} {kdl(flag)} {{\n"
                '                name "cockpit-tree"\n'
                "                floating true\n"
                "                close_on_exit true\n"
                '                x "5%"\n'
                '                y "5%"\n'
                '                width "90%"\n'
                '                height "90%"\n'
                "            }\n"
                "        }\n"
            )

        return (
            'theme "cockpit"\n'
            'pane_frame_style "full"\n'
            "keybinds {\n"
            '    shared_except "locked" {\n'
            + bind("Alt t", "--popup")
            + bind("Alt r", "--open-ready")
            + "    }\n"
            "}\n"
        )

    # ---- starting

    def layout(self) -> str:
        """The layout: one tab with the tree, then the agent tabs. With
        `popup`, only the agent tabs: Alt t opens the tree."""
        cwd = kdl(str(self.home))
        if self.bar and "zellij-cockpit.wasm" in self.build.files:
            bar = (
                f"plugin location={kdl('file:' + str(self.bin / 'zellij-cockpit.wasm'))} {{\n"
                f"                helper {kdl(str(self.bin / self.helper))}\n"
                '                live "false"\n'
                # A demo clip changes the numbers: show them soon.
                + (
                    '                pane_title "false"\n                interval "1"\n'
                    if self.popup
                    else ""
                )
                + "            }"
            )
            # The bar asks for permissions once. Grant them up front.
            (self.cache / "zellij" / "permissions.kdl").write_text(
                f"{kdl(str(self.bin / 'zellij-cockpit.wasm'))} {{\n"
                "    ReadApplicationState\n    ChangeApplicationState\n"
                "    RunCommands\n}\n"
            )
        else:
            bar = 'plugin location="zellij:tab-bar"'
        out = [
            "layout {",
            "    default_tab_template {",
            "        pane size=1 borderless=true {",
            f"            {bar}",
            "        }",
            "        children",
        ]
        # zellij's status bar, as in assets/layout.kdl: the key hints.
        out += [
            "        pane size=1 borderless=true {",
            '            plugin location="zellij:status-bar"',
            "        }",
            "    }",
        ]
        if not self.popup:
            out += [
                '    tab name="cockpit" focus=true {',
                *self.tree_pane(cwd),
                "    }",
            ]
        n = 0
        for i, tab in enumerate(self.tabs):
            focus = " focus=true" if self.popup and i == 0 else ""
            # Side by side in the demo: each agent gets the full height, so
            # its dialog fits without scrolling.
            split = ' split_direction="vertical"' if self.popup else ""
            out.append(f"    tab name={kdl(tab.name)}{focus}{split} {{")
            for agent in tab.agents:
                n += 1
                scene = self.scenes / f"{n}.scene"
                scene.write_text(agent.scene.text())
                out.append(
                    f"        pane command={kdl(str(self.bin / 'claude'))} "
                    f"cwd={kdl(str(self.repo(agent.repo)))} {{"
                )
                out.append(f'            args "--fake-scene" {kdl(str(scene))}')
                out.append("        }")
            out.append("    }")
        out.append("}")
        return "\n".join(out) + "\n"

    def tree_pane(self, cwd: str) -> list[str]:
        """The layout lines of the tree pane."""
        tree = kdl(str(self.bin / "cockpit-tree"))
        if self.tree_path is None:
            return [f'        pane name="cockpit-tree" command={tree} cwd={cwd}']
        env = shutil.which("env") or "/usr/bin/env"
        return [
            f'        pane name="cockpit-tree" command={kdl(env)} cwd={cwd} {{',
            f"            args {kdl('PATH=' + self.tree_path)} {tree}",
            "        }",
        ]

    def start(self, timeout: float = 30, tree: bool = True) -> None:
        """Start the session in tmux, and wait until zellij shows every agent
        pane. With `tree`, also wait until the tree lists them."""
        layout = self.root / "layout.kdl"
        layout.write_text(self.layout())
        w, h = self.size
        client = (
            f"exec zellij --session {self.session} "
            f"--config {self.config / 'zellij' / 'config.kdl'} "
            f"--config-dir {self.config / 'zellij'} "
            f"--new-session-with-layout {layout} "
            f"2>{self.root / 'client.err'}"
        )
        self.tmux(
            "-f",
            str(self.root / "tmux.conf"),
            "new-session",
            "-d",
            "-s",
            "main",
            "-x",
            str(w),
            "-y",
            str(h),
            client,
        )
        agents = sum(len(t.agents) for t in self.tabs)
        self.wait(
            lambda: len(self.agent_panes()) == agents,
            timeout,
            f"zellij to show {agents} agent panes",
        )
        if not tree:
            return
        self.wait(
            lambda: f"{agents} agents" in self.screen(),
            timeout,
            "the tree to list every agent",
        )

    # ---- driving

    def run(
        self,
        cmd: list[str],
        *,
        check: bool = False,
        input: str | None = None,
        timeout: float = 30,
        **env: str,
    ) -> subprocess.CompletedProcess:
        """Run a command inside the world."""
        return subprocess.run(
            cmd,
            env=self.env(**env),
            input=input,
            capture_output=True,
            text=True,
            timeout=timeout,
            check=check,
            cwd=self.home,
        )

    def run_pty(
        self,
        cmd: list[str],
        *,
        prompt: str,
        answer: str,
        timeout: float = 30,
    ) -> tuple[int, str]:
        """Run a command in a pseudo-terminal, a fake terminal, so it asks its
        question. Answer `answer` once the output shows `prompt`. Returns the
        exit code and all the output. NO_COLOR keeps the output plain."""
        master, slave = pty.openpty()
        proc = subprocess.Popen(
            cmd,
            env=self.env(NO_COLOR="1"),
            stdin=slave,
            stdout=slave,
            stderr=slave,
            cwd=self.home,
            close_fds=True,
        )
        os.close(slave)
        out = b""
        answered = False
        deadline = time.monotonic() + timeout
        try:
            while True:
                left = deadline - time.monotonic()
                if left <= 0:
                    raise Failure(f"{cmd[0]} did not finish:\n{out.decode(errors='replace')}")
                ready, _, _ = select.select([master], [], [], min(left, 0.2))
                if ready:
                    try:
                        chunk = os.read(master, 4096)
                    except OSError:  # EIO: the command closed the terminal.
                        chunk = b""
                    if not chunk:
                        break
                    out += chunk
                if not answered and prompt.encode() in out:
                    os.write(master, f"{answer}\n".encode())
                    answered = True
            code = proc.wait(timeout=max(deadline - time.monotonic(), 1))
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            os.close(master)
        text = out.decode(errors="replace").replace("\r\n", "\n")
        if not answered:
            raise Failure(f"{cmd[0]} never asked {prompt!r}:\n{text}")
        return code, text

    def tmux(self, *args: str) -> str:
        out = subprocess.run(
            ["tmux", "-L", self.tmux_name, *args],
            env=self.env(),
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
        if out.returncode != 0:
            raise Failure(f"tmux {' '.join(args)}: {out.stderr.strip()}")
        return out.stdout

    def zellij(self, *args: str, **env: str) -> str:
        """`zellij --session <test> action ...`, through the guard."""
        out = self.run(["zellij", "--session", self.session, "action", *args], **env)
        if out.returncode != 0:
            raise Failure(f"zellij action {' '.join(args)}: {out.stderr.strip()}")
        return out.stdout

    def panes(self) -> list[dict]:
        try:
            return json.loads(self.zellij("list-panes", "--json", "--all"))
        except (Failure, json.JSONDecodeError):
            return []

    def agent_panes(self) -> list[dict]:
        return [
            p for p in self.panes() if not p["is_plugin"] and p.get("program_status")
        ]

    def pane(self, title: str) -> dict:
        """The terminal pane whose title contains `title`."""
        found = [
            p
            for p in self.panes()
            if not p["is_plugin"] and title in (p.get("title") or "")
        ]
        if len(found) != 1:
            raise Failure(f"expected one pane titled {title!r}, found {len(found)}")
        return found[0]

    def tab_name(self) -> str:
        """The name of the tab the client looks at."""
        tabs = json.loads(self.zellij("list-tabs", "--json", "--state"))
        return next((t.get("name", "") for t in tabs if t.get("active")), "")

    def screen(self) -> str:
        return self.tmux("capture-pane", "-p", "-t", "main")

    def keys(self, *keys: str) -> None:
        """Press keys by tmux name: Enter, Escape, Right, Down, ..."""
        for key in keys:
            self.tmux("send-keys", "-t", "main", key)

    def type(self, text: str) -> None:
        self.tmux("send-keys", "-t", "main", "-l", text)

    def wait(self, cond: Callable[[], object], timeout: float, what: str) -> object:
        """Poll `cond` until it is true. No fixed sleeps."""
        deadline = time.monotonic() + timeout
        while True:
            try:
                value = cond()
            except Failure:
                value = None
            if value:
                return value
            if time.monotonic() > deadline:
                raise Failure(f"timed out after {timeout:.0f}s waiting for {what}")
            time.sleep(0.1)

    def wait_screen(self, text: str, timeout: float = 10) -> str:
        def found() -> str | None:
            screen = self.screen()
            return screen if text in screen else None

        return self.wait(found, timeout, f"{text!r} on screen")

    def wait_match(self, pattern: str, timeout: float = 10) -> str:
        """Wait for a regular expression to match the screen."""

        def found() -> str | None:
            screen = self.screen()
            return screen if re.search(pattern, screen) else None

        return self.wait(found, timeout, f"/{pattern}/ on screen")

    def wait_gone(self, text: str, timeout: float = 10) -> None:
        self.wait(
            lambda: text not in self.screen(), timeout, f"{text!r} to leave the screen"
        )

    def select(self, text: str) -> None:
        """Filter the tree down to the one pane that matches `text`, and keep
        the filter, so the next key acts on that pane."""
        self.type("/")
        self.type(text)
        self.wait(
            lambda: re.search(rf"/{re.escape(text)}\s+1 of \d+", self.screen()),
            10,
            f"the filter {text!r} to match one pane",
        )
        self.keys("Enter")

    def clear_filter(self) -> None:
        self.keys("Escape")
        self.wait(
            lambda: not re.search(r"\d+ of \d+", self.screen()),
            10,
            "the filter to clear",
        )

    def go_to_tree(self) -> None:
        self.zellij("go-to-tab-name", "cockpit")
        self.wait(lambda: self.tab_name() == "cockpit", 10, "the tree tab")

    def claude_starts(self) -> list[str]:
        return [l for l in self.claude_log.read_text().splitlines() if " start " in l]

    def blocked(self) -> list[str]:
        """BLOCKED lines of the guard log, without the time."""
        return [
            l.split(" ", 2)[2]
            for l in self.guard_log.read_text().splitlines()
            if l.split(" ", 2)[1:2] == ["BLOCKED"]
        ]

    # ---- cleanup

    def cleanup(self) -> None:
        """Kill the session, the tmux server, every process with this
        world's mark, then remove the folder. Safe to call twice."""
        if not self.root.exists():
            return
        # Each step on its own: a hung or missing zellij must not stop the
        # sweep and the folder removal.
        steps = [
            lambda: subprocess.run(
                [str(self.bin / "zellij"), "kill-session", self.session],
                env=self.env(),
                capture_output=True,
                timeout=10,
                check=False,
            ),
            lambda: subprocess.run(
                ["tmux", "-L", self.tmux_name, "kill-server"],
                env=self.env(),
                capture_output=True,
                timeout=10,
                check=False,
            ),
            lambda: sweep(self.id),
        ]
        for step in steps:
            try:
                step()
            except (OSError, subprocess.SubprocessError):
                pass
        if not self.keep:
            remove_root(self.root)


def marked(world_id: str) -> list[int]:
    """Pids of the processes that carry ZC_E2E_ID=<world_id>."""
    mark = f"ZC_E2E_ID={world_id}".encode()
    pids = []
    for entry in os.listdir("/proc"):
        if not entry.isdigit() or int(entry) == os.getpid():
            continue
        try:
            with open(f"/proc/{entry}/environ", "rb") as f:
                if mark in f.read().split(b"\0"):
                    pids.append(int(entry))
        except OSError:
            continue
    return pids


def sweep(world_id: str) -> None:
    """Stop every process of the world: TERM, then KILL after 3 seconds."""
    for sig in (signal.SIGTERM, signal.SIGKILL):
        pids = marked(world_id)
        if not pids:
            return
        for pid in pids:
            try:
                os.kill(pid, sig)
            except OSError:
                pass
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and marked(world_id):
            time.sleep(0.05)


def remove_root(root: Path) -> None:
    """Remove a world folder. Only ever a folder this kit made."""
    root = root.resolve()
    if root.parent != TMP or not (
        root.name.startswith(PREFIX) or root.name == "zc-demo"
    ):
        raise SystemExit(f"e2e: refusing to remove {root}")
    shutil.rmtree(root, ignore_errors=True)


def sweep_stale() -> list[str]:
    """Clean the worlds of runs that died without cleanup (kill -9)."""
    cleaned = []
    for root in TMP.glob(f"{PREFIX}*"):
        try:
            if root.stat().st_uid != os.getuid():
                continue
            pid = int((root / "runner.pid").read_text())
            world_id = (root / "id").read_text().strip()
        except (OSError, ValueError):
            continue
        try:
            os.kill(pid, 0)
            continue  # its runner still runs
        except ProcessLookupError:
            pass
        except PermissionError:
            continue
        subprocess.run(
            ["tmux", "-L", root.name, "kill-server"],
            env={"TMUX_TMPDIR": str(root / "t"), "PATH": "/usr/bin:/bin"},
            capture_output=True,
            check=False,
        )
        sweep(world_id)
        remove_root(root)
        cleaned.append(str(root))
    return cleaned


def flock(path: Path):
    """The lock cockpit-pr takes for its tag files (flock on prs/.lock)."""

    class Lock:
        def __enter__(self):
            self.f = open(path, "a")
            fcntl.flock(self.f, fcntl.LOCK_EX)
            return self

        def __exit__(self, *exc):
            fcntl.flock(self.f, fcntl.LOCK_UN)
            self.f.close()

    return Lock()
