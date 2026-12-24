"""The fake team the tests and the demo use.

Every name here is made up: the repos, the GitHub owner, the PR and the
conversation titles. Keep it that way, so the demo video shows nothing real.
The order and the text are fixed, so each start looks the same.
"""

from __future__ import annotations

import json

from kit import Agent, Failure, Scene, World

OWNER = "fernlight-labs"

RETRY = "Retry uploads with backoff"
RATE = "Rate limit the public endpoints"
DARK = "Dark mode for the settings page"
ENV = "Read config from env vars"
GUIDE = "Rewrite the install guide"

# PRs the demo starts with: (pane title, repo, number, what gh says).
DEMO_PRS = [
    (RETRY, "copperfox-api", 482, {"ci": "SUCCESS", "threads": 2}),
    (DARK, "mossgate-web", 131, {"ci": "FAILURE"}),
    (ENV, "driftnote-cli", 57, {"ci": "SUCCESS", "review": "APPROVED"}),
]

DIALOG_CHOICES = [
    "Yes",
    "Yes, and don't ask again for cargo test commands in copperfox-api",
    "No, and tell Claude what to do differently (esc)",
]


def pr_url(repo: str, number: int) -> str:
    return f"https://github.com/{OWNER}/{repo}/pull/{number}"


def office(w: World) -> None:
    """Four repos, five agents: one works with a subagent, one waits on a
    permission dialog, one is done, one works, one is idle."""
    w.tab(
        "copperfox-api",
        Agent(
            "copperfox-api",
            Scene(
                title=RETRY,
                state="working",
                msg="Running cargo test",
                session="c-live-a",
                tasks=[("explore-1", "Read the storage client")],
                lines=[
                    "> Retry failed uploads with exponential backoff",
                    "",
                    "● Read(src/storage/client.rs)",
                    "● Update(src/storage/client.rs)",
                    "  ⎿  Added 42 lines, removed 7 lines",
                    "● Bash(cargo test storage::)",
                    "  ⎿  Running…",
                ],
            ),
        ),
        Agent(
            "copperfox-api",
            Scene(
                title=RATE,
                session="c-live-b",
                lines=[
                    "> Add a rate limiter to the public endpoints",
                    "",
                    "● Read(src/http/routes.rs)",
                    "● Write(src/http/rate_limit.rs)",
                    "  ⎿  Wrote 88 lines",
                ],
                dialog="Bash command",
                body=[
                    "cargo test --package api rate_limit",
                    "Run the rate limiter tests",
                ],
                question="Do you want to proceed?",
                choices=DIALOG_CHOICES,
            ),
        ),
    )
    w.tab(
        "mossgate-web",
        Agent(
            "mossgate-web",
            Scene(
                title=DARK,
                state="done",
                msg="6 files changed",
                session="c-live-c",
                lines=[
                    "> Add a dark mode to the settings page",
                    "",
                    "● Update(src/settings/theme.css)",
                    "● Update(src/settings/Settings.tsx)",
                    "",
                    "Dark mode is in. The toggle saves to local storage.",
                ],
            ),
        ),
    )
    w.tab(
        "driftnote-cli",
        Agent(
            "driftnote-cli",
            Scene(
                title=ENV,
                state="working",
                msg="Editing src/config.rs",
                session="c-live-d",
                lines=[
                    "> Let every config key come from an env var too",
                    "",
                    "● Read(src/config.rs)",
                    "● Update(src/config.rs)",
                ],
            ),
        ),
    )
    w.tab(
        "ashgrove-docs",
        Agent(
            "ashgrove-docs",
            Scene(
                title=GUIDE,
                state="idle",
                session="c-live-e",
                lines=[
                    "> Rewrite the install guide for the new package names",
                    "",
                    "The guide now covers Homebrew, apt and the tarball.",
                ],
            ),
        ),
    )

    # Past conversations, for R. The running ones have files too: R must
    # leave them out.
    w.conversation(
        "copperfox-api",
        "c-7f3a",
        age_s=2 * 3600,
        first="keyring",
        custom_title="Move auth tokens to the keyring",
    )
    w.conversation(
        "copperfox-api",
        "c-21bd",
        age_s=26 * 3600,
        first="the upload test fails",
        ai_title="Flaky upload test on CI",
    )
    w.conversation(
        "copperfox-api",
        "c-90e4",
        age_s=3 * 86400,
        first="Add OpenAPI docs for the billing routes",
    )
    w.conversation("copperfox-api", "c-live-a", age_s=60, ai_title=RETRY)
    w.conversation(
        "ashgrove-docs",
        "c-5d12",
        age_s=5 * 3600,
        first="Fix the broken links in the FAQ",
    )


def tag(
    w: World,
    title: str,
    repo: str,
    number: int,
    *,
    command: str | None = None,
    stdout: str | None = None,
    cwd: str | None = None,
    event: str = "PostToolUse",
) -> None:
    """What the PostToolUse hook does after `gh pr create` in a pane: run
    `cockpit-pr opened` with the hook JSON, in the pane's environment.

    By default the command is a plain `gh pr create` and its output is the
    PR URL. With `event="PostToolUseFailure"`, the output goes to `error`,
    as Claude Code sends it for a command that failed."""
    pane = w.pane(title)
    if command is None:
        command = f'gh pr create --title "{title}" --body "..."'
    if stdout is None:
        stdout = pr_url(repo, number) + "\n"
    hook: dict = {
        "hook_event_name": event,
        "tool_name": "Bash",
        "cwd": cwd if cwd is not None else str(w.home),
        "tool_input": {"command": command},
    }
    if event == "PostToolUseFailure":
        hook["error"] = stdout
    else:
        hook["tool_response"] = {"stdout": stdout, "stderr": ""}
    out = w.run(
        ["cockpit-pr", "opened"],
        input=json.dumps(hook),
        ZELLIJ="0",
        ZELLIJ_SESSION_NAME=w.session,
        ZELLIJ_PANE_ID=str(pane["id"]),
    )
    if out.returncode != 0:
        raise Failure(f"cockpit-pr opened failed: {out.stderr}")
