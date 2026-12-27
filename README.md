# zellij-cockpit

[![CI](https://github.com/AymericFerreira/zellij-cockpit/actions/workflows/ci.yml/badge.svg)](https://github.com/AymericFerreira/zellij-cockpit/actions/workflows/ci.yml)

An all-in-one [Zellij](https://zellij.dev) **top bar**: live system load, coding-agent
usage (Claude Code and/or Codex CLI), and per-tab attention icons — in the single
tab-bar row, so it costs no extra vertical space.

```
 1 edit ●  2 build ▶ ◐  3 logs ✓   CPU 12%  MEM 9.4/16G  SWAP 0  Claude $4.21·312k  5h ▓▓▓░░ 2h09m left  Codex $0.01·27k  5h ▓░░░ 3h25m left
 └──────── tabs + attention ──────┘   └───────────────────────── system + per-agent usage ─────────────────────────┘
  legend:  ● needs you    ◐ working    ✓ done    ✗ failed    ▶ command running    (no icon = idle)
```

When a Claude session opens a pull request, its pane name shows the PR and its state.
The tag updates as CI and reviews move, and goes away once the PR is merged or closed.

```
┌ #438 CI✓ ✓ready 💬2 · Fix camera… ─────────────────────────────────
│
  legend:  CI…/CI✓/CI✗ checks    ✓ready/✓approved/✗changes review    💬2 open threads and comments    ⚠conflict    draft
```

See [PR tags on pane names](#what-it-shows) for the details.

To see every agent session at once, run `cockpit-tree`.
It shows all coding-agent panes of all zellij sessions as a tree, grouped by repo, and Enter jumps to one.
`Alt r` opens the PR that is ready to merge.
See [Session tree](#session-tree).

![Alt t opens cockpit-tree over the agent panes: every agent, grouped by repo](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/tree.gif)

[Watch the features in one video](https://github.com/AymericFerreira/zellij-cockpit/raw/media/zellij-cockpit-features.mp4) (mp4).
Every repo, agent and PR in it is made up: see [Feature video](#feature-video).

## What it shows

- **Tabs** with the active tab highlighted, plus a per-tab **attention icon**.
  Click a tab to go to it, like in zellij's own tab bar.

  The icons come from zellij itself, which tracks each pane (zellij 0.46 or newer).
  Coding agents such as Claude Code and Codex report their state to zellij on their own.
  A tab shows its most urgent pane:
  - `●` needs you: an agent waits for your answer or permission, or a program rang the bell
  - `✗` failed: an agent reported an error
  - `✓` done: an agent finished, or a command that ran 10 seconds or more ended
  - `◐` working: an agent is working
  - `▶` a shell command is running in a pane on that tab.
    This one stays on the tab you are looking at: it tells you the command has not finished yet.

  ![A tab gets a check mark when its agent finishes, and a dot when an agent waits; a click on the tab goes there](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/attention.gif)
- **The focused pane's title**, after the tabs, with its PR tag when it has one.
  zellij 0.46 draws no title row above a tab's only pane, so the bar shows it.
  It is cut to fit the free space, and left out when the metrics need the room.

  The active tab never shows an attention icon.
  `✓`, `✗` and a bell clear once you have looked at the pane.
  `●` for a question stays until the agent gets its answer.
  A pane muted in zellij (`zellij action mute-pane`) shows no icon.
- **CPU %** and **Memory** (used/total), color-coded by load

  ![The right of the bar: CPU, memory, Claude's cost and tokens today, and the 5-hour window](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/usage.gif)
- **Swap** used, and on macOS the **memory pressure** that colors the MEM number.
  Used memory is a poor health signal on a Mac: the kernel keeps caches and compressible
  pages resident, so "used" sits near total even when everything is fine.
  Pressure measures the memory the kernel *cannot* reclaim cheaply, which is what
  Activity Monitor graphs, and swap is what tells you the machine is actually paging to disk.
- **Per coding agent** (Claude and Codex, each toggleable — see Config):
  - **today** — estimated list-price cost ($) and tokens since local midnight
  - **window** — the real rate-limit quota: percent actually used and the exact reset time,
    the same numbers Claude Code's `/usage` and Codex's own limits report. If the real quota
    can't be fetched, the bar shows the window **without a percentage** rather than guess (see
    [Rate-limit window](#rate-limit-window)).
- **Display presets** (`compact`, `balanced`, `full`) plus configurable glyphs,
  ASCII-safe icons, segment toggles, and color thresholds.

- **PR tags on pane names**: when a Claude session opens a pull request with `gh pr create`,
  its pane is renamed to show the PR and its state, for example `#438 CI✓ 💬2 · Fix camera…`:
  - `CI…` checks running, `CI✓` all passed, `CI✗` one failed
  - the review:
    - `✓ready` approved, and nothing blocks the merge: CI passed, no conflict, no other required check or review missing
    - `✓approved` approved, but something still blocks the merge, such as CI or an out-of-date branch
    - `✗changes` a reviewer asked for changes
    - nothing while the PR still waits for a review
  - `💬2` what still waits for you: unresolved review threads, plus top-level comments
    you have not answered yet.
    A review thread stops counting when someone resolves it.
    GitHub cannot resolve a top-level comment, so it stops counting once you push a commit
    or post a comment after it.
    Once answered, it stays answered, even when someone else pushes a commit after yours.
    Bot comments never count: bots post a summary on every PR.
  - `⚠conflict` for a merge conflict, `draft` for a draft PR
  - several PRs: `#438 CI✓ | #441 CI… · ...`

  The PR part comes first. The pane's own text is cut to 40 characters, because zellij cuts
  long names in the middle. The tag goes away once the PR is merged or closed.
  Its PR row in `cockpit-tree` goes away with it.
  Pane names show in the pane frames, so keep pane frames on (`Ctrl+p` then `z` toggles them).

  ![A PR tag in a pane frame: CI runs, then passes and the PR is approved, then the tag goes once merged](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/pr-tags.gif)

  ![One pane with two PRs, #482 and #490, each tag updating on its own](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/pr-tags-many.gif)

A provider is shown only when it's enabled *and* has data, so you get Claude-only, Codex-only,
or both. When the terminal is narrow, the right-hand segments drop one at a time so the tabs
always stay visible.

## Session tree

`cockpit-tree` shows every coding-agent pane in every zellij session, grouped by repo:

```
work  7 agents · 1 needs you
├─ untitled-idle-sprint-game  ~/Work/untitled-idle-sprint-game
│  └─ ● UISG  Animated coder room mock-up
│        needs you: permission prompt · 13m  claude
│        ↳ Run full npm run check  16m
├─ Zenith  ~/Work/Zenith
│  ├─ ✓ new config  New design waiting for feedback from team
│  │     done, not seen yet · 11m  claude
│  └─ · API  API future-proofing and cleanup
│        idle · 10m  claude
├─ probe-core  ~/Work/probe-core
│  └─ ◐ #195  PR #195 implementation status
│        working: Running scenario S1 in the arm64 container · 4s  claude
│        PR #453 CI✓ 💬1  https://github.com/you/Zenith/pull/453
├─ ▸ 3 idle for more than a day
└─ 4 open PRs without a pane
   ├─ you/api
   │  ├─ PR #481 CI…  Change the clock only when idle
   │  └─ PR #477 CI✓ ✓ready  A stop writes the saves
   ├─ you/docs
   │  └─ PR #12 draft  New config page
   └─ ▸ 1 with no change for 30 days
```

- **Repos** come from each pane's folder. A worktree groups with its main checkout.
  A folder in your home shows with `~`, like `~/Work/Zenith`.
  `--json` gives the full path.
  Repos and panes that need you come first.
- **Each pane** shows its tab, its title, and what zellij knows about it: its state, why, and since when.
  The tab gets its session name in front when more than one session runs.
  While Claude waits on a background shell, the state line shows that shell's title instead of "1 shell still running", with `(+N)` when more shells run.
- **↳ lines** are the agent's subagents and background tasks.
  A task not updated for an hour is left out: its "working" state outlived the work.
- **PR lines** come from the [PR tags](#what-it-shows), with the pane's own title instead of the tag.
  `✓ready` shows in green, so a PR you can merge stands out.
- **Panes idle for more than a day** fold into one row at the bottom, so what needs you stays on top.
  `z` shows them under that row, grouped by repo, and hides them again.
  A repo with only folded panes leaves the top part.
  Weekend time does not count: Saturday and Sunday, in your local time zone.
  So a pane idle since Friday 17:00 folds on Monday after 17:00.
  The time is real elapsed time: a weekday with a DST change counts 23 or 25 hours.
  Only idle panes fold.
  A pane that needs you, failed, is done or is working stays in view, however old.
  So does an idle pane with a running subagent or background task, and a pane in a state the tree does not know (`?`).
  After a session restart, zellij forgets when a pane went idle.
  The tree then uses the time the agent itself reported.
  A pane with neither time never folds.
- **Open PRs without a pane** go in their own group at the very bottom, grouped by GitHub repo.
  These are all the open PRs you wrote on GitHub, in every repo, that no pane in the tree shows.
  A PR whose pane holds its tag shows under that pane only.
  A row shows the PR number, its badges and its title.
  `cockpit-pr refresh` saves the list, see [How it works](#how-it-works): the tree never calls GitHub.
  When the list is older than 5 minutes, the group row adds `checked 12m ago`.
  The list holds the 50 open PRs that changed last. With more, the group row says `50 of 63`.
  PRs with no change for more than 30 days fold behind the last row of the group.
  The time is GitHub's "last updated", so a new comment or commit brings a PR back in view.
  `z` shows them, together with the idle panes.
  The count in the group row includes the folded PRs.
  On these rows, `o` opens the PR, `y` copies its link, and `m` opens its map.
  `Enter`, `x`, `→`, `n`, `R` and `b` say `this PR has no pane`.
  The preview shows the PR's title and its link.

Beside the tree, a preview shows the last lines of the selected pane.
You can read what an agent asks, or the permission it waits for, without jumping to it.
It leaves out Claude Code's input box and the status lines under it, which look the same in every pane.
On a narrow window, the preview goes under the tree.

When the selected pane waits on a numbered choice, such as Claude Code's permission prompt, the preview title shows `→ answer`.
Press `→` to see the question and its choices, pick one with `↑` `↓` and `Enter`, or press its number.
The tree reads the pane again right before it presses the key, and presses it only if the same question is still on screen.
Then it waits up to 5 seconds for the question to go away, and says what happened.
zellij cannot read a pane and press a key in one step, so a new question that appears in the few milliseconds between that last read and the key press could still get it.
In the pane, the tree presses the choice's number.
When the question has 10 choices or more, a number could be read as the start of "10", so the tree moves the pane's cursor to the choice with the arrow keys and presses Enter instead.

![The tree shows an agent's permission question, and → then Enter answers it](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/answer.gif)

This also works when Claude Code shows a side panel on the right, like the one `/diff` opens.
The tree leaves the panel out of the preview, and still finds the question.

![An agent with the /diff panel open asks for permission, and the tree answers it](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/answer-panel.gif)

#### Question forms

Claude Code's AskUserQuestion tool shows a question form: one tab per question, then a tab to submit the answers.
`→` shows it one question at a time, with "Question 2 of 3" on top, the choices, and their descriptions.
Each key goes to the pane at once, and the view stays open on the next question, read again from the screen:

- On a question with one answer, a number or `Enter` picks the choice, and the form opens the next question.
- On a question with boxes, a number or `Enter` checks or unchecks a box, and `→` presses "Next".
- A form with one question has no last tab.
  There, a number on a question with one answer sends the answer at once.
  On a question with boxes, `→` presses "Submit", which sends the answers at once.
- On "Type something else", `Enter` opens a text field in the tree.
  Type one line, then `Enter` sends it, and `Esc` stops typing without sending anything.
- The last tab lists your answers, with "Submit answers" and "Cancel".
  Nothing reaches Claude before you pick "Submit answers".
- `←` closes the view and sends nothing.

The same safety rules hold for each step:

- The tree reads the pane right before each key, and presses only if it shows the exact question you saw.
- The text goes only into the empty text field of that same question.
  `Enter` is pressed only when the field shows the text.
  If the form went away in between, the text can sit unsent in Claude's input box, and the tree says so.
- The tree only ever presses numbers, `↑`, `↓` and `Enter`.
  It never presses `Esc`, and it never submits the answers on its own.

The tree reads a form with `zellij action dump-screen --ansi`: the open tab and an empty text field only show in the styles.
If it does not fully know a form, it says to open the pane, and never guesses.
"Type something else" on a question with boxes, going back to an earlier tab, and forms with a preview box also need the pane.

PR links and the http and https links in the preview are clickable, also when the text is cut or wrapped.
On a PR line, the `PR #453` label is part of the same link, so you can click the number too.
A click opens the browser of the computer you sit at, so it works from a Mac attached over SSH.
Your terminal must support OSC 8 hyperlinks, and decides which click opens one, often Cmd+click on a Mac or Ctrl+click on Linux.
Inside zellij, also hold Shift: zellij takes the mouse, so the terminal sends it the plain click, and zellij does not open links.
With Shift, the terminal handles the click itself.
In Ghostty on a Mac, that is Shift+Cmd+click.
It does not work if your Ghostty config sets `mouse-shift-capture = true`.
Only plain links get through: http or https, made of printable ASCII, without `;`.
zellij links the other URLs it sees on screen on its own.

It refreshes every 2 seconds. Keys:

| Key | Does |
|-----|------|
| `↑` `↓` or `k` `j` | move between panes and PRs |
| `Enter` | jump to the pane: zellij switches to its tab, and to its session if needed |
| `o` | open the selected PR in a browser, and copy its link: on your Mac when you are attached from it over SSH, on this computer otherwise |
| `O` | open the next PR that is ready to merge, without moving to it, see below |
| `m` | open the selected PR's map page, where `o` opens the PR. Only when you set `map_url`, see [Map page of a PR](#map-page-of-a-pr) |
| `b` | open the board page of the selected row's repo, where `o` opens a PR. Only when a status file gives the link, see [Status file](#status-file) |
| `y` | copy the selected PR's link |
| `x` | close the selected pane, after you press `y` to confirm; on a PR row, its pane. This stops the agent in it. The footer says when its tab or session closes too. Any other key keeps the pane |
| `p` | show or hide the preview |
| `→` | answer the question the selected pane waits on; `←` goes back |
| `n` | open a new tab with a new Claude Code conversation in the selected row's repo |
| `R` | list the past Claude Code conversations of the selected row's repo, to resume one in a new tab; `Esc` goes back |
| `z` | show or hide the panes idle for more than a day, and the open PRs with no change for 30 days |
| `/` | filter the panes, see below |
| `r` | refresh now |
| `q` or `Esc` | quit; with a filter, `Esc` clears it first |

`n` and `R` work on any pane or PR row, and act on that row's repo.
`n` opens a tab named after the repo, in the repo folder, that runs `claude`.
`R` lists the repo's past conversations, newest first, with their title and how long ago they last changed.
The title is the name you gave with `/rename`, else the title Claude Code made, else your first message.
Conversations that run right now, in a pane or not, are left out.
The list holds the conversations started in the repo folder, in a folder inside it, or in one of its git worktrees.
A row started elsewhere than the repo folder shows where, in cyan: the worktree's folder name, or the path inside the repo.
A worktree you deleted still has its conversations.
They show with `(gone)` when the worktree was inside the repo folder, like the ones Claude Code makes in `.claude/worktrees/`.
A deleted worktree outside the repo folder cannot be told apart from another repo, so its conversations are not listed.
What a conversation does after it starts, like a `cd` into a worktree, does not count: only the folder it started in.
A repo of its own inside the repo folder keeps its conversations, as it keeps its panes.
A pane outside any git repo lists only the conversations started in its exact folder.
The work of a subagent in its own worktree is part of the conversation that started it, so resume that one.
Pick one with `↑` `↓` and `Enter`: a new tab runs `claude --resume <id>` in the folder the conversation started in.
When that folder is gone, the tab runs in the repo folder.
Claude Code still finds the conversation by its id, and says it now runs in another folder.
Both start Claude Code through a login shell, `bash -lc`, so it gets your usual environment, like `cockpit-restart` does.
The new tab opens in the session the tree runs in, so both keys need the tree inside zellij.
With `--popup`, the tree closes once the tab is open.

![n on a repo in the tree opens a new tab with a new conversation](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/new.gif)

![R lists the past conversations of a repo, and Enter resumes one in a new tab](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/resume.gif)

`x` closes only the pane you saw.
Right before it closes, the tree reads the session again.
If the pane is gone, or has another title, tab, or neighbours, it does not close it.
It never closes the pane the tree itself runs in.

![x on an agent in the tree asks first, and y closes its pane and its tab](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/close.gif)

The copy goes to the clipboard of the computer you type on, also over SSH.
It uses the OSC 52 escape sequence, which zellij sends on to your terminal.
Your terminal must allow it: some ask first, and some have a setting for it.
If your zellij config sets `copy_command`, zellij runs that command on the computer that runs zellij instead.

`o` opens the PR on the computer you sit at.
It looks at the terminals attached to the session.
When all of them came over SSH from the same computer, it runs `ssh <that computer> open <url>`, so the PR opens there.
That computer must be a Mac: `open` is the macOS command that opens a link in the browser.
Otherwise it opens the PR on the computer that runs zellij: nothing tells which of several terminals pressed the key.

To open PRs on your Mac this way, set it up once:

1. On the Mac, turn on Remote Login: System Settings, General, Sharing, Remote Login.
2. On the computer that runs zellij, copy your SSH key to the Mac: `ssh-copy-id <mac user>@<mac address>`.
3. If your user name on the Mac is not the same, add it to `~/.ssh/config` on the computer that runs zellij:

   ```
   Host <mac address>
       User <mac user>
   ```

4. Run `ssh <mac address> true` once by hand, and accept the Mac's host key.

The tree cannot show a password prompt, so the key must work on its own.
If something is missing, the footer says what ssh said, and the link is still copied.

`O` opens a PR that is ready to merge, the ones with `✓ready`, without moving to it first.
It opens the PR where `o` does, and copies its link too.
Each press opens the next ready PR, in the order of the tree, and the first one again after the last.
The footer says which one it opened, for example `opened #57 driftnote-cli, 1 of 2 ready`.
It looks at every pane: the panes idle for more than a day, and the panes a filter hides, count too.
The open PRs without a pane count too, after the PRs of the panes, folded or not.
With no ready PR, the footer says `no PR is ready to merge`.
A PR is ready when its last check said so: the tree reads the [PR tags](#what-it-shows), it does not ask GitHub.

`/` filters the tree as you type.
A pane stays when the text is in its repo name or folder, its session, tab, title or agent name, or one of its PRs: `#441`, `441` or the PR's link.
`session/tab`, as the tree shows it, matches too.
Case does not matter.
The tree keeps the repo line above each pane that stays, with the pane's PR and task lines.
Panes idle for more than a day show too, under their row, when they match.
An open PR without a pane stays when the text is in its number, its repo, its title or its link, folded or not.
The line at the top still counts every pane, so it still tells you when a pane needs you.
The footer shows the filter and how many panes and open PRs without a pane match, such as `/zen  3 of 9`.
`Backspace` edits the filter, `Enter` keeps it and gives the keys back to the tree, and `Esc` clears it.
Press `/` again to edit a filter you kept.
While you type, every key goes to the filter: `q` or `o` types a letter, it does not quit or open a PR.
The filter stays when the tree refreshes.
Folders match too, so a word like `home` can match almost every pane.

![/ then drift keeps one agent, copperfox keeps two, and Esc clears the filter](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/filter.gif)

`cockpit-tree --once` prints the tree once and exits. It does the same when its output is not a terminal, for example `cockpit-tree | less`.
It prints the folded row closed, with its count.
`cockpit-tree --json` prints it as JSON instead, see [JSON for scripts](#json-for-scripts).

When the tree cannot read zellij, it shows why in place of the panes.
For example, `zellij` is not on its `PATH`, or a session does not answer.
It tries again every 2 seconds, and `r` tries at once.
`cockpit-tree --once` prints the same reason and exits with 1 when nothing could be read.

To open it in a floating pane with a key, add a binding to your zellij config, for example in `shared_except "locked"`.
With `--popup`, a jump or a new tab also quits the tree, so the floating pane closes once you are on the pane.
On a Mac, Alt is the Option key (⌥): set your terminal to send Option as Alt, also when you reach zellij over SSH.

```kdl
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
```

`cockpit-setup` adds this binding for you, see [What setup does](#what-setup-does).

### Open the PR that is ready to merge

`cockpit-tree --open-ready` opens a PR that is ready to merge, without the tree in the way.
`cockpit-setup` binds it to `Alt r`, in a floating pane like `Alt t`.
What it does depends on how many PRs are ready:

- **One**: it opens it in the browser, where `o` would, and the floating pane closes.
- **Several**: the tree shows only the panes with a ready PR, and only those PRs, with the first one selected.
  `o` opens the selected one, and the floating pane closes.
  `Esc` shows the whole tree again.
- **None**: the tree shows, and the footer says `no PR is ready to merge`.
  `q` closes it.
- **The browser cannot open**: the tree stays, and the footer says why.
  The link is copied.

It does not open every ready PR at once: with many of them, a row of new browser tabs gets in the way, and you merge them one at a time anyway.

![Alt r opens the one ready PR in the browser; with two ready, it shows only those, and o opens one](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/ready.gif)
You still see the floating pane for a moment, even with one ready PR: zellij opens a pane for any program a key starts.
`--open-ready` needs a terminal, so it does not work with `--once` or `--json`.

`Alt r` is free in zellij's default keys.
It also means that the programs in your panes no longer get `Alt r`, outside the locked mode.
In bash, that is `revert-line`.
To use another key, bind it yourself:

```kdl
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
```

### Map page of a PR

You may run a tool of your own that shows a page about a PR, for example a picture of what it changes.
`m` opens that page for the selected PR, in the browser where `o` opens the PR.
It is off until you set `map_url` in `~/.config/zellij-cockpit/config.kdl` (or `$XDG_CONFIG_HOME/zellij-cockpit/config.kdl`):

```kdl
map_url "http://localhost:8080/map/{repo}/{number}"
// Optional: only these repos have a map page.
map_repos "acme/widgets" "acme/gears"
```

`map_url` is the link to open, with these placeholders:

| Placeholder | Becomes |
|-------------|---------|
| `{owner}` | the owner of the PR's repo, such as `acme` |
| `{repo}` | the repo name, such as `widgets` |
| `{number}` | the PR number, such as `42` |
| `{url}` | the PR's link, encoded to fit in a query, such as `?pr={url}` |

cockpit encodes each value, so a strange repo name cannot change the link.
The link must be a plain http or https link.

`map_repos` is optional.
When you set it, `m` works only on the PRs of these repos, and says `no map for <owner>/<repo>` on the others.
These are GitHub repos: a PR on another host, such as GitHub Enterprise, gets no map then.
Without it, `m` works on every PR.
Case does not matter.

Without `map_url`, `m` does nothing, and the footer does not show it.
The tree reads the file when it starts.
If the file is wrong, the footer says why, and `m` stays off.

cockpit never loads the page itself: it only gives the link to the browser.
Over SSH, the page opens on your Mac, like a PR, so there `localhost` is the Mac.
In the view of `--open-ready`, `m` keeps the floating pane open, so you can still open the PR with `o`.

### Status file

Another program, for example a task board, can tell cockpit what waits in each repo.
It writes one small file, `~/.config/zellij-cockpit/status.json` (or `$XDG_CONFIG_HOME/zellij-cockpit/status.json`).
cockpit only reads it.
With no file, nothing changes.

```json
{
  "version": 1,
  "updated": 1797540300,
  "bar": { "label": "tasks", "count": 57 },
  "repos": {
    "/home/me/src/shop": {
      "text": "2 need you · 1 plan waits",
      "url": "https://board.example.com/?show=shop"
    }
  }
}
```

- `updated` is when the writer wrote the file, in Unix seconds.
  A time more than 10 minutes in the future is an error, such as milliseconds by mistake.
- `bar` is optional.
  The bar shows `label count` as the first number on its right, such as `tasks 57`.
  It is the last one the bar drops when room is short, and it is hidden at 0.
- A key of `repos` is the main checkout of a repo, the folder the tree shows on its row.
- `text` shows on the repo's row, in yellow.
  It is cut to 40 characters.
- `url` is optional.
  `b` opens it for the selected row's repo, and a click on the text opens it too.
  It must be a plain http or https link, or cockpit drops it.
  With no link, `b` says `no board link for <repo>`.

```
├─ shop  ~/src/shop  2 need you · 1 plan waits
```

Old data:
- Up to 10 minutes old, it shows as is.
- From 10 minutes to 1 hour old, the row shows the text dim, with its age, such as `25m old`.
  The bar hides its count.
- Older than 1 hour, it shows nowhere, and `b` does nothing.

Write a temp file and rename it, so cockpit never reads half a file.
Write it again every few minutes, even when nothing changed, so it stays fresh.
The tree reads it at each refresh, and the bar every 3 seconds.
If the file is not valid JSON, its version is not 1, or it is bigger than 256 KiB, it counts as no file, and the tree's footer says why.

### JSON for scripts

`cockpit-tree --json` prints the tree once as JSON, then exits.
It is for scripts and assistants, for example to ask "what waits for me?" from a phone.
It only reads: it never sends keys, jumps, or changes a pane.

`--json --questions` also reads the question each waiting pane shows, with its numbered choices.
A question form shows its open question.
That costs a `zellij action dump-screen` for each pane that needs you, and a second one when a long question scrolled off its screen.
So it is off by default.
Without it, every `question` is `null`, and `questions_read` is `false`.

```json
{
  "version": 1,
  "generated_at": "2026-12-02T16:22:50-05:00",
  "generated_unix": 1796246570,
  "questions_read": true,
  "sessions": [{ "name": "work", "read": true, "pane_count": 2 }],
  "repos": [
    { "name": "shop", "path": "/home/me/Work/shop", "state": "needs_you", "pane_count": 2, "folded_count": 0 }
  ],
  "panes": [
    {
      "session": "work", "tab": "api", "tab_position": 0, "pane_id": 0,
      "title": "Fix the login page", "agent": "claude",
      "state": "needs_you", "state_text": "needs approval", "unseen": false,
      "state_since": "2026-12-02T16:22:10-05:00", "state_since_unix": 1796246530, "state_seconds": 40,
      "cwd": "/home/me/Work/shop-login", "repo_path": "/home/me/Work/shop", "branch": "feature-login",
      "own_pane": false, "folded": false, "tasks": [],
      "prs": [
        {
          "number": 42, "url": "https://github.com/you/shop/pull/42", "github_repo": "you/shop",
          "badges": "CI✓ ✓ready 💬1", "checked": true,
          "ci": "passed", "review": "approved", "ready": true,
          "conflict": false, "draft": false, "comments": 1
        }
      ],
      "question": {
        "id": "4d1c1a5e0f6b2c37",
        "lines": ["Bash command", "rm -rf build/cache", "Do you want to proceed?"],
        "choices": [
          { "number": 1, "text": "Yes", "detail": null, "checked": null },
          { "number": 2, "text": "No", "detail": null, "checked": null }
        ],
        "selected": 1,
        "form": null,
        "free_text": false
      }
    },
    {
      "session": "work", "tab": "docs", "tab_position": 1, "pane_id": 1,
      "title": "Write the guide", "agent": "claude",
      "state": "working", "state_text": "working", "unseen": true,
      "state_since": "2026-12-02T16:22:10-05:00", "state_since_unix": 1796246530, "state_seconds": 40,
      "cwd": "/home/me/Work/shop", "repo_path": "/home/me/Work/shop", "branch": "main",
      "own_pane": false, "folded": false,
      "tasks": [{ "title": "Run the tests", "updated_at": "2026-12-02T16:22:40-05:00", "updated_unix": 1796246560 }],
      "prs": [], "question": null
    }
  ],
  "open_prs_without_pane": [
    {
      "number": 12, "url": "https://github.com/you/docs/pull/12", "github_repo": "you/docs",
      "badges": "draft", "checked": true,
      "ci": null, "review": null, "ready": false,
      "conflict": false, "draft": true, "comments": 0,
      "title": "New config page",
      "updated_at": "2026-11-30T10:12:00-05:00", "updated_unix": 1796051520, "folded": false
    }
  ],
  "open_prs_checked_at": "2026-12-02T16:22:30-05:00", "open_prs_checked_unix": 1796246550,
  "open_prs_left_out": 0,
  "errors": []
}
```

The fields:

- `version`: the schema version, now 1.
  It changes only when a field is removed or changes its meaning.
  New fields can appear without a new version, so ignore the ones you do not know.
- `generated_at` and `generated_unix`: when the tree was read.
  Every time comes twice: RFC 3339 with your local offset, and unix seconds.
- `questions_read`: true when `--questions` read the waiting panes.
- `sessions`: each zellij session, with its `name`, whether it could be `read`, and its `pane_count` of agent panes.
- `repos`: each repo once, with its `name`, `path`, the most urgent `state` of its panes, its `pane_count`, and its `folded_count`.
  A folder outside git is its own repo.
- `panes`: every agent pane, in the order the tree shows them, the folded ones last.
  - `session`, `tab`, `tab_position` and `pane_id`.
    `tab_position` counts from 0, as zellij does.
  - `title`, without the PR tag that `cockpit-pr` adds.
  - `agent`: `claude`, `codex`, or the app zellij names.
  - `state`: `needs_you`, `failed`, `done`, `working`, `idle`, or `unknown` for a state the tree does not know.
  - `state_text`: why, as zellij says it.
  - `unseen`: you have not looked at the pane since its state changed.
  - `state_since`, `state_since_unix` and `state_seconds`: when the state started, and how long ago.
    They are `null` when zellij does not know.
  - `cwd`: the pane's folder.
  - `repo_path`: the `path` of its repo in `repos`.
    A worktree has the path of its main checkout.
  - `branch`: the git branch checked out in `cwd`.
    It is `null` outside git or on a detached HEAD.
  - `own_pane`: the pane this command runs in, from `ZELLIJ_SESSION_NAME` and `ZELLIJ_PANE_ID`.
    It is always false outside zellij.
  - `folded`: idle for more than a day, so the text view hides it under `z`.
  - `tasks`: its running subagents and background tasks, each with its `title`, `updated_at` and `updated_unix`.
  - `prs`: its PRs, from `cockpit-pr`, each with its `number`, `url`, and `github_repo` as `owner/name`.
    `badges` is the text the tree shows.
    `ci` (`running`, `passed` or `failed`), `review` (`approved` or `changes_requested`), `ready`, `conflict`, `draft` and `comments` say the same as fields.
    `ready` means approved, and nothing blocks the merge.
    `comments` counts the open review threads and the comments that wait for the author.
    All these fields are `null` until `cockpit-pr` got an answer from GitHub.
    Then `checked` is true, and `ci` or `review` is `null` only when there is no CI or no review decision.
  - `question`: the numbered question a pane that needs you shows, with `--questions`.
    `id` names this exact question: see `cockpit-tree answer` below.
    `lines` holds its title, the command or the file, and the question.
    A long command or file is cut after 12 lines, with a `…` line.
    Each of the `choices` has the `number` to press and its `text`.
    On a question form, `detail` is the description under a choice, and `checked` says if its box is checked.
    Both are `null` when there is none.
    `selected` is the number the cursor is on, or 0 when it is on no choice.
    `free_text` is true when the question takes typed text, with "Type something else".
    `form` is `null` for a permission dialog.
    For a question form, it has the `tabs`, each with its `name` and whether it is `answered`.
    It also has the open `question` number and how many `questions` there are.
    `review` is true on the last tab, which lists the answers.
    `multi` is true on a question with boxes, and `button` is "Next", or "Submit" in a form with one question.
    `on_button` says the cursor is on it, and `text` holds the text of the open text field.
    `question` is `null` when the pane shows no numbered question, or a form that cockpit cannot fully read.
- `open_prs_without_pane`: your open PRs on GitHub that no pane shows, in the order the tree shows them, the folded ones last.
  The tree shows them by repo name, and in each repo the last changed first.
  Each has the fields of a pane's PR, and also:
  - `title`.
  - `updated_at` and `updated_unix`: GitHub's "last updated" time.
  - `folded`: no change for more than 30 days, so the text view hides it under `z`.
- `open_prs_checked_at` and `open_prs_checked_unix`: when `cockpit-pr` last got the list of your open PRs from GitHub.
  They are `null` when it never did. Then `open_prs_without_pane` is empty because nobody looked, not because you have no open PR.
- `open_prs_left_out`: how many open PRs GitHub had beyond the 50 the list holds.
  These can be missing from `open_prs_without_pane`.
- `errors`: what could not be read, each with its `session`, its `pane_id` when only one pane failed, and a `message`.
  `session` is `null` when the sessions could not be listed at all.
  A session that could not be read has no panes in the report.

The exit code is 0 when the tree could be read, even if a session or a pane failed: see `errors`.
It is 1 when nothing could be read: the sessions cannot be listed, no zellij session runs, or every session failed.
Even then, the output is one JSON document, with the reason in `errors`.

The panes that wait for an answer, with their question:

```sh
cockpit-tree --json --questions | jq -r '
  .panes[] | select(.state == "needs_you")
  | "\(.session)/\(.tab): \(.title) - \(.question.lines[-1] // .state_text)"'
```

```
work/api: Fix the login page - Do you want to proceed?
```

![cockpit-tree --json piped to jq: the repos, then the question an agent waits on](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/json.gif)

### Answering from a script

Two commands read and answer the question of one pane, with the same safety rules as the tree.

`cockpit-tree question <session> <pane>` prints the pane's `question` as JSON, like `--json --questions` does, or `null`.

`cockpit-tree answer <session> <pane> --seen <id> <number>` does one step of the answer.
`<id>` is the `id` of the question you saw.
The command presses nothing when the pane shows another question now.
In place of the number:

- `--next` presses "Next" on a question with boxes.
- `--text "<text>"` types one line, at most 300 characters, into "Type something else", then presses `Enter`.

It prints what happened and the next question as JSON:

```json
{
  "pressed": true,
  "clear": true,
  "message": "answered \"Blue\"",
  "question": { "id": "9a0e3b1f5c2d7e48", "lines": ["Which toppings?"], "...": "..." }
}
```

The exit code is 0 when the step is done, and 1 when nothing was pressed.
It is 3 when a key was sent but the result is not clear: look at the pane.
It is 2 for wrong arguments.

```sh
id=$(cockpit-tree question work 3 | jq -r .id)
cockpit-tree answer work 3 --seen "$id" 2
```

## PR notifications

The [PR tags](#what-it-shows) change while you are away from the screen.
A notify hook tells you, for example on your phone.
It works like a git hook: you write a small program, and cockpit runs it.

Put an executable file at `~/.config/zellij-cockpit/notify` (or `$XDG_CONFIG_HOME/zellij-cockpit/notify`).
Each time a PR changes in a way worth knowing about, `cockpit-pr` runs it once, with the event as one JSON object on its stdin.
The same hook also hears about your [usage limits](#usage-alerts).
With no file there, nothing happens.

![A notify hook script, then a phone notification when CI fails and when a PR is merged](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/notify.gif)

The events:

| `event` | When |
|---------|------|
| `ci_failed` | `CI✗` appears |
| `ci_passed` | `CI✓` appears after `CI…` or `CI✗` |
| `ready` | `✓ready` appears: approved, and nothing blocks the merge |
| `changes_requested` | `✗changes` appears |
| `new_comments` | the `💬` count goes up |
| `conflict` | `⚠conflict` appears |
| `merged` | the PR is merged |
| `closed` | the PR is closed without a merge |

One refresh can send several events for the same PR, for example `ci_passed` and `ready`.
The first check of a new PR sends nothing, so tagging a pane does not fire a burst of events.

Each change runs the hook once per PR, even when several panes hold the same PR.
The JSON then names one pane and lists them all in `panes`.

An event fires when a badge changes between two states GitHub is sure of.
After a push, GitHub takes a moment to compute whether the PR can merge.
While it does, it says `UNKNOWN`, and the badges keep the last state GitHub knew.
So `✓ready` and `⚠conflict` do not blink, and their events do not fire again.
An event fires again only when its badge really went away and came back.
For example, `ready` fires again after a push made CI run again and pass.

The JSON:

```json
{
  "event": "ci_failed",
  "message": "PR #441 in Zenith: CI failed",
  "number": 441,
  "url": "https://github.com/you/Zenith/pull/441",
  "repo": "you/Zenith",
  "badges_before": "CI… 💬1",
  "badges_now": "CI✗ 💬1",
  "session": "work",
  "tab": "Zenith",
  "pane_id": 7,
  "pane_title": "Fix camera timeout",
  "panes": [
    { "session": "work", "tab": "Zenith", "pane_id": 7, "pane_title": "Fix camera timeout" }
  ]
}
```

- `message` is a short sentence for a person.
  Its wording can change: match on `event`, not on `message`.
- `badges_before` and `badges_now` are the PR's badges, as the pane name shows them.
  `badges_now` is empty for `merged` and `closed`.
- `session`, `tab` and `pane_id` say where the pane is.
  `tab` is null when zellij did not say.
- `pane_title` is the pane's own title, without the PR tag.
  It is null when the pane had no title.
- `panes` lists every pane that holds the PR, sorted by session, then pane id.
  Each entry has `session`, `tab`, `pane_id` and `pane_title`.
  The top-level `session`, `tab`, `pane_id` and `pane_title` are the first entry.
- `repo` is `owner/name`.

New fields may come later.
Event names and the fields above stay.

### Usage alerts

The Claude or Codex limit can stop every agent at the same moment, with no warning.
So the hook also gets two usage events:

| `event` | When |
|---------|------|
| `usage_warning` | the used share of a rate-limit window passes a level: 80% and 95% by default |
| `usage_reset` | a window that reached 100%, or stopped a pane, resets. It lists the panes its limit stopped |

Each level fires once per window.
A new window starts over.
If one reading jumps over two levels, only the highest one fires.
What was sent is saved in `~/.cache/zellij-cockpit/usage-alerts.json`, so a restart of zellij or of the bar does not send it again.

`usage_warning`:

```json
{
  "event": "usage_warning",
  "message": "Claude: 85% of the 5-hour limit used, resets at 15:20",
  "provider": "claude",
  "level": 80,
  "used_percent": 85,
  "resets_at": 1796637600,
  "window_minutes": 300
}
```

`usage_reset`:

```json
{
  "event": "usage_reset",
  "message": "Claude limit reset: 1 pane can go on",
  "provider": "claude",
  "resets_at": 1796637600,
  "window_minutes": 300,
  "panes_complete": true,
  "panes": [
    { "session": "work", "tab": "Zenith", "pane_id": 7, "pane_title": "Fix camera timeout", "folder": "/home/you/code/Zenith" }
  ]
}
```

- `provider` is `claude` or `codex`.
- `level` is the level it passed.
  `used_percent` is the share used now.
  Both are only in `usage_warning`.
- `resets_at` is when the window resets, as Unix time.
  `window_minutes` is its length.
- `panes` lists the agent panes of that provider that show the limit line, in every zellij session.
  For Claude, the line is "You've hit your 5-hour limit".
  For Codex, it is "You've hit your usage limit".
  The line must start its row, after spaces and the agent's own mark, such as Claude Code's `⎿`.
  So an agent's reply that quotes these words does not count.
  A line that a narrow pane cut over two rows still counts.
  A pane that works again is left out.
  Each entry has `session`, `tab`, `pane_id`, `pane_title` and `folder`, the pane's folder.
  `pane_title` is the pane's own title, without the PR tag.
  `tab`, `pane_title` and `folder` are null when zellij did not say.
- `panes_complete` is false when a session or a pane could not be read, so `panes` may miss some.
  The message then says so.
  The reasons go to `~/.cache/zellij-cockpit/alerts.log`.
- `usage_reset` is sent only for a window that reached a level.
  At its reset, it is sent when the window reached 100%, when at least one pane shows the limit line, or when some panes could not be read.
  It lists the panes.
  It does not type anything into them.

The levels are the `usage_alerts` key of the plugin block, in `assets/layout.kdl`:

```kdl
usage_alerts "80,95"   // the default
usage_alerts "50,90"   // other levels
usage_alerts ""        // no usage events
```

The bar passes the levels to `cockpit-helper` as `--alerts=80,95`.
A `cockpit-helper` you run by hand, without that flag, sends no usage event.

The numbers are the real quota, as the bar shows it (see [Rate-limit window](#rate-limit-window)).
So with `live "false"`, Claude sends no usage event: the bar then only has an estimate.
The Claude quota is read every 10 minutes, so a warning can come up to 10 minutes late, or later while the server rate limits the reads.
Codex writes its quota in its own logs, which the helper reads every 30 seconds.
Only the 5-hour Claude window is watched, not the weekly one.
The events come from `cockpit-helper`, which the bar runs every few seconds.
So they need at least one zellij session with the cockpit bar.
A window that resets early, before the time it gave, is caught too: the first reading of the new window ends the old one, also at 0%.
A reset found more than an hour late, for example after the computer slept, sends nothing.
This holds for an early reset too.
Each event is sent at most once.
If the hook fails, the event is not sent again: the failure goes to `alerts.log`.

### How the hook runs

The hook runs in the background, outside any pane.
It gets its stdin closed after the JSON, and what it prints is ignored.
It is killed, with everything it started, after 10 seconds.
If the hook fails, one line goes to `~/.cache/zellij-cockpit/pr.log` for PR events, or to `~/.cache/zellij-cockpit/alerts.log` for usage events.
The tags and the bar carry on as usual.
Each event runs the hook in its own process, at the same time as the other events.

Three small examples. They use [`jq`](https://jqlang.org) to read the JSON.

A desktop notification on Linux:

```sh
#!/bin/sh
notify-send "zellij-cockpit" "$(jq -r .message)"
```

A notification on a Mac:

```sh
#!/bin/sh
# The message goes in as an argument, so quotes in it cannot break the script.
osascript -e 'on run argv' -e 'display notification (item 1 of argv) with title "zellij-cockpit"' -e 'end run' "$(jq -r .message)"
```

A push to your phone with [ntfy](https://ntfy.sh), only for CI failures and PRs ready to merge:

```sh
#!/bin/sh
event=$(cat)
case "$(printf '%s' "$event" | jq -r .event)" in
  ci_failed | ready)
    printf '%s' "$event" | jq -r .message | curl -s -d @- https://ntfy.sh/your-own-topic-name >/dev/null ;;
esac
```

Anyone who knows an ntfy.sh topic name can read it, and the message names your repo.
Pick a long random topic name, or run your own ntfy server, if your repos are private.

Then make the file executable: `chmod +x ~/.config/zellij-cockpit/notify`.

## Restarting a session

Sometimes a zellij session has to restart, for example when a plugin runs out of memory after days of work.
A restart stops every Claude Code agent in the session.
`cockpit-restart` brings the conversations back where they were.

```bash
cockpit-restart                     # show the plan for the session "cockpit", change nothing
cockpit-restart work                # the same, for the session "work"
cockpit-restart --go                # restart "cockpit" and reopen its conversations
cockpit-restart --go --from FILE    # reopen the tabs saved in FILE, if a restart went wrong
cockpit-restart --go --before-boot  # after a reboot: reopen the last record saved before it
cockpit-restart --save              # save a record only if the session changed, for a timer
```

![cockpit-restart shows its plan: each tab, each pane, and the conversation it resumes](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/restart.gif)

Run it from a terminal outside that session: it refuses to restart the session it runs in.
From another computer, run it in a plain SSH shell.

What it keeps:

- The tabs that run Claude Code, in the same order and with the same names.
- Each Claude Code pane of these tabs, with its folder and its exact conversation.
  A tab with two Claude panes gets both back, split in two.
- The Claude Code version each pane ran.
  When that version is gone, it uses `claude` from your PATH.

What it cannot keep:

- The running agents stop.
  Each conversation is resumed with `claude --resume <id>`, so its history is back, but work in progress is not.
- Panes and tabs without Claude Code are not reopened.
- Background Claude sessions are not in a pane, so it does not reopen them.
  The plan lists each one with the command to resume it.
- The exact pane sizes.
  zellij splits a tab with two panes in its own way.

How it works:

1. It reads the tabs and panes with `zellij action list-panes --json`.
2. It finds the Claude Code conversations in `~/.claude/sessions/<pid>.json`, the registry Claude Code keeps of its running sessions.
   Each process has `ZELLIJ_SESSION_NAME` and `ZELLIJ_PANE_ID` in its environment, which tells the pane it runs in.
3. It saves a record, then prints the plan.
   Without `--go`, it stops there.
4. With `--go`, it kills and deletes the session, then attaches to a new one with your default layout.
5. A copy of it runs in the background.
   It waits for the new client, opens each tab with its conversations, then closes the tab of the default layout.
   Claude Code asks the terminal questions when it starts, so the tabs must open once a client is attached.
   It writes what it did to a `.log` file next to the record.

The records go to `$XDG_STATE_HOME/cockpit-restart/`, or `~/.local/state/cockpit-restart/` when that is not set.
Each one is named `<session>-<date>-<time>.json` and looks like this:

```json
{
  "version": 1,
  "session": "cockpit",
  "saved_at": "2026-12-02T14:05:00-05:00",
  "tabs": [
    {
      "name": "PR hub",
      "panes": [
        {
          "cwd": "/home/me/Work",
          "id": "5b4b72ba-c090-4d20-aa77-d1598ce5864d",
          "name": "work-f4",
          "program": "/home/me/.local/share/mise/installs/claude/2.1.334/claude"
        }
      ]
    }
  ],
  "background": [
    { "id": "9565cdcf-877f-44d6-bfc6-f7bab0b527fb", "name": "API cleanup", "cwd": "/home/me/Work/Zenith" }
  ]
}
```

`tabs` is in order, and the `panes` of a tab go top to bottom, then left to right.
`id` is the conversation id, `name` is the conversation name, and `program` is the Claude Code binary the pane ran.
You can edit a record before you pass it to `--from`, for example to leave out a tab.

### Saving a record every 5 minutes

A record only helps if it was saved before things went wrong.
On Linux, `just autosave` installs a systemd user timer that runs `cockpit-restart --save` every 5 minutes.
`just autosave work` does the same for the session "work", and `just autosave-off` stops it.
Run these in a clone of this repo: the release tarball does not have the timer.

`--save` writes a record only when the tabs or their conversations changed.
It skips a session that is not running, or that has no Claude Code pane.
Its records go to `$XDG_STATE_HOME/cockpit-restart/auto/<session>/`, or `~/.local/state/cockpit-restart/auto/<session>/` when that is not set.
It keeps the newest 100 there.
Records saved by hand stay where they are, and it never deletes them.

After a reboot, zellij can bring back the session, but a pane you started with a plain `claude` gets a new conversation.
Run this from a plain terminal, outside the session:

```bash
cockpit-restart --before-boot       # show the last record saved before the boot
cockpit-restart --go --before-boot  # restart the session with it
```

If the session already runs again, `--go` saves it as it is now before it replaces it.
If it cannot write that record, it stops and leaves the session alone.

The timer gets `PATH`, `XDG_STATE_HOME` and `ZELLIJ_SOCKET_DIR` from the shell that ran `just autosave`.
If one of them changes, or zellij moves, run `just autosave` again.

## How it works

No always-on daemon.
The only long-running process is the PR watcher, and it stops once no pane is tagged and you have no open PR.
Four pieces:

```
 ┌─ zellij top bar (default_tab_template, 1 row) ─┐
 │  zellij-cockpit.wasm  (renders the bar)        │
 └──────────────┬─────────────────────────────────┘
   Timer ~3s →  │ run_command("cockpit-helper")   ← system + Claude metrics, as JSON
   event     ←  │ PaneUpdate                      ← zellij: each pane's attention and command
   event     ←  │ CommandStarted / CommandFinished ← zellij: a command starts or ends
```

- **`cockpit-helper`** (native binary) reads CPU/MEM via `sysinfo` and computes per-agent
  usage by scanning each agent's local logs against a built-in price table.
  It also sends the [usage alerts](#usage-alerts) to your notify hook:
  - Claude — `~/.claude/projects/**/*.jsonl`
  - Codex — `~/.codex/sessions/**/rollout-*.jsonl` (also reads Codex's real `rate_limits`)

  It's short-lived — the plugin runs it on a timer; the log scans are cached for ~30s.
  Each bar runs one helper at a time, and one helper does the work for all bars with the same settings.
  That helper holds `helper-<settings>.lock` in the cache folder, and the others print its last result, `metrics-<settings>.json`, while it is less than 30s old.
  When no metrics come for a minute, or for 3 intervals if that is longer, the bar shows a dim `metrics stuck`.
  When an alert is due, it saves that in `usage-alerts.json` under a file lock, then starts
  `cockpit-helper notify` on its own, which runs the hook. So the bar never waits on the hook,
  and two helpers never send the same event.
  The today/window aggregation is shared (`src/usage.rs`); each agent just parses its own logs.
- **`zellij-cockpit.wasm`** (the plugin) renders the row, polls the helper, and reads the
  attention and command state that zellij keeps for every pane.
- **`cockpit-pr`** (native binary) handles the PR tags. Claude Code hooks call it directly:
  - `cockpit-pr opened` runs after each Bash call.
    If the command ran `gh pr create`, it reads the PR URL from the output and renames the pane
    with `zellij action rename-pane --pane-id`.
    It also runs when the call fails, so "a pull request already exists: <url>" tags the pane too.
    When the output has no URL, for example after `| tail -1`, it asks GitHub for the open PRs of the branch, in the folder the command ran in.
    It tags the pane only when exactly one of them is yours and was made in the last 2 minutes.
  - `cockpit-pr refresh` runs in the background when a Claude session stops.
    It asks GitHub about every tagged PR with one GraphQL call each (`gh api graphql`),
    at most once a minute per pane, and updates the state in the name.
    When all PRs of a pane are merged or closed, it gives the pane its old name back.
    A name you gave the pane by hand comes back as it was.
    A title the program set, like Claude Code's, shows again and keeps changing with the program.
    To tell the two apart, `opened` reads `zellij action dump-layout`, which lists the panes that have a name.
    When a PR changes in a way worth knowing about, it runs your [notify hook](#pr-notifications), if you have one.
    It also saves the list of all your open PRs, in every repo, at most once a minute.
    That is one more GraphQL call, on `viewer.pullRequests`, for the 50 PRs that changed last.
    It costs 3 of the 5000 points GitHub gives per hour.
    When `gh` fails, the old list stays.
    The tree shows the PRs of this list that no pane shows.
    When the list is missing or older than 3 minutes, the tree starts `cockpit-pr refresh` itself, at most once a minute.
    That covers the time after a reboot, before any Claude session stops.
    `--once` and `--json` only read the list: they never start a refresh.
    Only PRs on a pane send notify events.
  - `cockpit-pr watch` runs `refresh` every 20 seconds while any pane is tagged or you have an open PR, so CI
    results show up even when no Claude session is busy. `opened` and `refresh` start it.
    Only one runs at a time, and it stops by itself once no tag and no open PR is left.
  - It keeps one small JSON file per tagged pane in `~/.cache/zellij-cockpit/prs/`,
    the list of your open PRs in `~/.cache/zellij-cockpit/open-prs.json`,
    and logs what it does to `~/.cache/zellij-cockpit/pr.log`.
    When several panes hold the same PR, each refresh writes the same PR state to all of them.
    An answer from `gh` that is older than the one already saved is dropped,
    so two refreshes that ask at the same time cannot bring an old state back.
    PR links can name private repos, so these folders are owner-only (`0700`) and the files `0600`.
  - A file lock covers every change to these files, so hooks that run at the same time do not
    overwrite each other. The `gh` calls run outside the lock.
  - It only tags links to a host `gh` is logged in to, checked with `gh auth status --hostname`.
  - Each `gh` call stops after 20 seconds and each `zellij` call after 5 seconds.
  - If you rename a tagged pane by hand, it drops the tag and leaves your name alone.
    In the first minute after a PR opens, a hand rename back to the pane's old name is taken
    for a rename that did not finish, and the pane gets the PR name again.
  - It only sees PRs opened by a Bash call in the Claude session itself.
    A PR opened by another tool, for example inside a Codex run, is not tagged.
- **`cockpit-tree`** (native binary) draws the [session tree](#session-tree).
  It runs only while you look at it.
  Every 2 seconds it reads `zellij list-sessions`, then `zellij action list-panes --json` for each session, and the PR tag files.
  A thread does the reading, so a slow `zellij` or `git` call never freezes the keys.

### Running-command marker

zellij 0.46 tracks the command that runs in each pane.
It finds it from the shell's OSC 133 markers when the shell sends them, and from the pane's foreground process otherwise.
It tells the plugin when a command starts and finishes, and every pane update carries the current state.
So no shell setup is needed.

Two rules keep the marker honest:

- **No flicker.** A command draws the marker only if it is still running two refreshes later (about 6 seconds).
  `ls` and `cd` never show up.
- **Coding agents are skipped.** An agent session is one command that runs for hours.
  It would keep its tab marked the whole time, and the attention icons already cover it.
  An agent is a command whose pane reports its state to zellij.
  The plugin checks two things that zellij gives it.
  zellij "remembers" a pane whose program reports its state, and forgets it when that program exits.
  And a status report that came after the command started means the command is the one reporting.
  So `claude`, `codex` or any agent that reports never gets the marker, whatever you typed to start it.
  A plain command started after the agent exits gets the marker again.

The plugin never sees the command text.
zellij shows it only to plugins with the stronger `ReadPaneContents` permission, and the marker does not need it.

If a pane closes mid-command, its tab drops the marker on the next pane update.

## Install from a release

Each [GitHub release](https://github.com/AymericFerreira/zellij-cockpit/releases) from v1.1.0 on has these files:

- `zellij-cockpit.wasm`: the plugin. It runs wherever zellij runs.
- `zellij-cockpit-x86_64-unknown-linux-gnu.tar.gz`: the plugin, the helper binaries and `cockpit-setup` for Linux x86_64, and the cockpit theme.
- `SHA256SUMS`: the checksums of the two files above.

On Linux x86_64, this installs the latest release:

```bash
cd "$(mktemp -d)"
base=https://github.com/AymericFerreira/zellij-cockpit/releases/latest/download
curl -fsSLO "$base/zellij-cockpit-x86_64-unknown-linux-gnu.tar.gz"
curl -fsSLO "$base/SHA256SUMS"
sha256sum -c --ignore-missing SHA256SUMS
mkdir -p ~/.config/zellij
tar -xzf zellij-cockpit-x86_64-unknown-linux-gnu.tar.gz -C ~/.config/zellij
~/.config/zellij/plugins/cockpit-setup
```

The tarball holds a `plugins` and a `themes` folder.
So `tar` puts the files where `just install` puts them: `~/.config/zellij/plugins/` and `~/.config/zellij/themes/`.
`tar` replaces a running `cockpit-pr` without a "Text file busy" error.
The last line runs `cockpit-setup`, which sets up zellij and Claude Code: see [What setup does](#what-setup-does).
It needs no copy of the repo: the layout, the theme and the hooks are built into it.

The helpers need glibc 2.34 or newer, for example Ubuntu 22.04 or Debian 12.
On macOS, or on an older Linux, build from source as shown below.

## Build & install

Requires Rust 1.88+ (edition 2024), the `wasm32-wasip1` target
(`rustup target add wasm32-wasip1`), [`just`](https://github.com/casey/just),
and Zellij 0.46 or newer.

On Zellij 0.45 or older, use [v0.2.0](https://github.com/AymericFerreira/zellij-cockpit/releases/tag/v0.2.0): `git checkout v0.2.0`.
It tracks commands with its own shell hooks, and has no session tree.

```bash
just install
just setup
```

`just install` builds the binaries and copies them to `~/.config/zellij/plugins/`.
`just setup` runs `cockpit-setup`, which sets up zellij and Claude Code for you.
It shows each change as a diff, asks once, and backs up each file before it changes it.

Then start a new zellij session.
The first time, zellij asks for the bar's permissions: focus the bar and press `y`.
The bar needs them to run its helper, and to read and switch the tabs.
The [PR tags](#what-it-shows) also need the [`gh`](https://cli.github.com) CLI, logged in with `gh auth login`.

### What setup does

- It adds the cockpit layout as `layouts/cockpit.kdl`, and sets `default_layout "cockpit"` in your zellij config.
  The layout is [`assets/layout.kdl`](assets/layout.kdl): the cockpit bar on top, zellij's status bar at the bottom.
- It adds the [`cockpit` theme](assets/themes/cockpit.kdl) as `themes/cockpit.kdl`, and sets `theme "cockpit"`.
  It is zellij's default theme, with pane frames and their titles in your terminal's own colors.
- It binds `Alt t` to open [`cockpit-tree`](#session-tree) in a floating pane.
- It binds `Alt r` to open the PR that is ready to merge, see [Open the PR that is ready to merge](#open-the-pr-that-is-ready-to-merge).
  If you ran setup before this key existed, run it again: it adds only this key.
- It merges [`assets/cockpit-hooks.json`](assets/cockpit-hooks.json) into Claude Code's `settings.json`, for the PR tags.
  It keeps every other hook and setting you already have.
  It removes only the old `cockpit::attention` hooks, after your yes or with `--yes`.
- It links `cockpit-tree` and `cockpit-restart` into `~/.local/bin`, so you can run them by name.

It keeps your own choices.
When your config already sets another theme, another default layout, or another action on `Alt t` or `Alt r`, setup leaves that line alone and says what to do by hand.
It does not touch a file it cannot parse.
A second run changes nothing.
`just setup --dry-run` only shows the changes, and `just setup --yes` applies them without asking.

![cockpit-setup --dry-run lists the changes, then the diff of the zellij config, and writes nothing](https://raw.githubusercontent.com/AymericFerreira/zellij-cockpit/media/setup.gif)

Setup finds the zellij config the way zellij does: `ZELLIJ_CONFIG_FILE`, then `ZELLIJ_CONFIG_DIR`, then `~/.config/zellij` or `$XDG_CONFIG_HOME/zellij`.
It follows `layout_dir` and `theme_dir` in that config, and `CLAUDE_CONFIG_DIR` for Claude Code.

Use `theme`, not `theme_dark`, if you set the theme yourself.
Some terminals report light mode even with a dark background, for example when macOS is in light mode.
zellij then skips `theme_dark` and uses its light theme: pale purple and dark green titles, and dark text in the right-click menu.
With `theme`, zellij uses the cockpit theme whatever the terminal reports.

The attention icons and the running-command marker need no setup: zellij provides them.

**Upgrading to a cockpit with clickable tabs?** The bar now asks for one more permission, to switch tabs.
zellij asks again once: focus the bar and press `y`.

**Upgrading from a cockpit older than zellij 0.46?** Two old pieces are no longer used:

- The attention hooks in `~/.claude/settings.json`: the ones that run `zellij pipe --name "cockpit::attention::..."` on `UserPromptSubmit`, `Notification` and `Stop`.
  They do no harm, but each one starts a `zellij` process for nothing.
  `cockpit-setup` offers to remove them.
  It shows each removal in its diff, and backs up `settings.json` first.
  It keeps the other hooks of the same group.
- The line that sources `cockpit-shell.sh` in your `~/.zshrc` or `~/.bashrc`.
  `just install` deletes that file, so a line guarded with `[ -f ... ]` already does nothing.
  You can remove it.

### Platform support

Works on macOS and on Linux, including **WSL2** (Debian and friends). The only metric whose
meaning is platform-dependent is memory:

| Platform | What colors MEM | SWAP |
|----------|-----------------|------|
| macOS | **Memory pressure** (`vm_stat`: wired + compressor pages) | shown |
| Linux / WSL2 | **used / total** against `mem_warn` / `mem_crit` | shown when the system has swap |

macOS *needs* pressure because its "used" figure counts reclaimable caches. Linux does not have
that problem: there, used is `MemTotal - MemAvailable`, which already excludes the page cache, so
used/total is a truthful signal on its own and is what colors MEM.

On WSL2, every number describes the **WSL VM**, not Windows: the memory total is what WSL was
given, not your machine's RAM. WSL2 configures a swap file by default, so SWAP shows up; if you
set `swap=0` in `.wslconfig`, the segment hides itself.

Building on Debian additionally needs a C toolchain — to link the native helper, and to build the
TLS backend behind the live rate-limit lookup:

```bash
sudo apt install build-essential
rustup target add wasm32-wasip1
just install
just doctor        # prints exactly what the bar will show, including CPU/MEM/SWAP and the quota
```

### Reloading after a change

You don't need to restart Zellij or kill your session.

```bash
just reload                          # layout's plugin block has no config keys
just reload preset=full,interval=2   # layout's plugin block sets preset/interval
```

This rebuilds, installs, and hot-swaps the bar in place: same session, same panes, new code.

The `config` argument **must match the plugin block in your layout**. Zellij identifies a running
plugin by its url *and* its configuration, so if the config doesn't match it won't recognize the
bar that's already running and will open the plugin in a **new pane** instead of reloading it.
(If that happens, just close the stray pane.)

Changes to the **helper** alone need no reload at all: the plugin re-spawns it on every tick, so
`just install` is enough and the new numbers appear on the next refresh.

## Tests

```bash
just test          # the library and the helpers
```

CI runs it on every push, along with `cargo fmt --check`, clippy on both targets, and a build of
the WASM plugin.

The parts worth knowing about:

- **`src/activity.rs`** decides which panes get the running-command marker: when it appears,
  when it clears, and which commands are coding agents. That logic is invisible when it breaks -
  a wrong state draws nothing at all - so it is tested directly rather than through the bar.
- **`src/bar.rs`** renders the tab strip. Tests strip the color codes from the output and
  assert the exact text, so " edit ▶  build " is checked the way you read it.
- **`src/pr.rs`** turns badge changes into [notify hook](#pr-notifications) events, and builds the JSON the hook gets.
  Tests check each event, the changes that send nothing, the first check of a PR, and the exact JSON.
- **`src/alert.rs`** decides when a [usage alert](#usage-alerts) is due.
  Tests check each level, once per window, a new window, a reset, the setting, and the exact JSON.
- **`src/map.rs`** builds the link of the [map page](#map-page-of-a-pr) from `config.kdl`.
  Tests check each placeholder, the encoding of strange names, `map_repos`, and the message for each wrong setting.
- **`src/export.rs`** builds the JSON of [`cockpit-tree --json`](#json-for-scripts).
  A test checks the whole JSON of a fixed tree.
  Another reads back the badges that `pr::summarize` makes, so the two cannot drift apart.
- **`src/restart.rs`** builds the record of `cockpit-restart` from fixtures: tab and pane order,
  plugin panes, panes without Claude, background sessions, and the zellij commands that reopen them.

### End-to-end tests

```bash
just e2e                          # every scenario, about 1 minute
just e2e close_pane               # one scenario
just e2e --list                   # what each scenario checks
just e2e answer_dialog --keep     # keep the folder of a failed scenario
```

They run the real `cockpit-tree` and `cockpit-pr` in a throwaway zellij session, with fake repos and fake agents.
They need Linux, zellij 0.46, tmux, a C compiler, Python 3.11 or newer, `just`, and `systemd-escape` from systemd.
They also build the bar, so they need the `wasm32-wasip1` Rust target: `rustup target add wasm32-wasip1`.
Set `ZELLIJ_BIN` when the zellij on your PATH is not 0.46.
CI runs them in the `e2e` job.

Each scenario gets its own folder, `/tmp/zc-e2e-<id>`, and nothing outside it:

- `env -i` with a fake HOME and XDG folders, so your config, your cache, your `~/.claude` and your notify hook are never read.
- Its own `ZELLIJ_SOCKET_DIR`, so your zellij sessions are not even visible.
- Its own tmux server, which runs the zellij client. The test sends keys and reads the screen through it.
- A guard `zellij` first on PATH. It only passes calls for the test session, and read-only ones. It logs every call, and refuses the rest with a `BLOCKED` line. A scenario fails if the guard blocks a call it did not expect.
- A fake `claude`, a small C program from `tests/e2e/fakes/claude.c`. It registers in `~/.claude/sessions` like Claude Code, reports its state to zellij, and can show a permission dialog.
- A fake `gh` with scripted PR states, a notify hook that writes to a file, and fake `xdg-open`, `open` and `ssh`.

Every process of the folder carries `ZC_E2E_ID=<id>` in its environment.
Cleanup always runs, also on Ctrl+C: it kills the test session, the tmux server, then every process with that mark, then removes the folder.
It never kills a process by name.
A run killed with `kill -9` leaves its folder behind, and the next run cleans it.

To add a scenario, write a function in `tests/e2e/scenarios.py` with `@scenario` and a one-line docstring.
`office(w)` from `tests/e2e/fixture.py` gives the usual fake repos and agents.
Wait for a condition with `w.wait`, `w.wait_screen` or `w.wait_match`, never with a fixed sleep.

### Demo session

```bash
just demo          # start, attach, and stop when you detach (Ctrl+b then d)
just demo-start    # start it in the background
just demo-attach   # attach this terminal
just demo-shell    # a bash in the demo world, with a made-up prompt
just demo-stop     # stop it and remove it
just demo-check    # fail if a real user, host or path shows on any tab
```

The demo is the same isolated world, set up like a real user's zellij, for screen recordings.
It has the cockpit bar on top and no zellij status bar, the cockpit theme with full pane frames, and agent panes in tabs.
Alt t opens the tree as a floating pane, as `cockpit-setup` binds it.
Every name in it is made up: repos, PRs, conversation titles and the GitHub owner.
Each start gives the same state: the same tabs, panes, titles, PR badges and past conversations, with one pane waiting on a permission dialog, on the first tab.
It takes about 2 seconds, so a recording can start a fresh demo for each clip.
The "idle for" times count from the start, so a clip that waits the same time shows the same numbers.
The client starts at 160×45 and takes the size of the terminal that attaches.
The bar shows made-up CPU, memory and Claude usage numbers, the same in each clip.
The first `just demo-start` also builds the bar plugin, which takes about a minute: run it once before you record.

`just demo-shell` opens a bash that reaches the demo session, for clips of commands like `cockpit-tree --json`.
Its HOME is the demo's home.
With `--fresh`, it is a new user's folder: the cockpit binaries are in place, but setup has not run.
It needs a running demo: `just demo-start` first.

### Feature video

```bash
just video             # record every clip, and join them into one video
just clip attention    # record only these clips, without the video
```

The video is a list of short clips, one per feature.
Each clip is a [vhs](https://github.com/charmbracelet/vhs) tape in `demo/tapes/`.
`demo/clips.txt` lists the clips the video shows, in order.

- To add a feature, write `demo/tapes/<name>.tape` and add its name to `demo/clips.txt`.
- To remove one, delete both.
  `just video` fails when a tape is not in the list, or the list names a missing tape.

Each tape starts a fresh demo, hidden, records its clip, then stops the demo.
So clips never depend on each other, and each one starts from the same state.
A tape starts with the shared parts in `demo/common/`:

- `settings.tape` sets the size, the fonts, the colors and the window of every clip, so the joined video looks like one piece.
  The colors are those of a near-black Ghostty.
- `start.tape` runs `just demo` and waits for the first tab. `stop.tape` detaches, which stops the demo.
- `start-shell.tape` and `stop-shell.tape` do the same around `just demo-shell`.
  `just demo-shell --fresh` gives the home of a new user instead, for `cockpit-setup`.

Everything a viewer reads comes from the tape, so it cannot drift from what the clip does:

- `# Title:` and `# About:` at the top: the title card before the clip, a title and one sentence under it.
- `Env CAPTION "..."`: the caption, from that step on, in a dark pill over the terminal.
- `Env ZOOM "tabs"` right after a caption: the camera glides in on that area for that step, then back out.
  The area is a name, like `tabs`, `usage`, `tree`, `preview` or `footer`, or `cells R1 C1 R2 C2` for any block of cells.
  `AREAS` in `demo/record.py` lists the names.
  When the area is on the lower half, the pill moves to the top, so it never hides it.
  `Env PLACE "top"` puts the next caption at the top by hand.
- The key badge, on the right of the pill, shows each key the tape presses, and the short text it types.
  vhs prints each step when it starts it, and `demo/record.py` notes the time of each line.
  So badges, captions and zooms come when their step runs, also after a `Wait` of any length.
- `Env CUE "..."` then `Ctrl+]`: something that happens in the demo, like a click on a tab, an agent that finishes, or new usage numbers.
  vhs has no mouse, and cannot change the demo, so Ctrl+] makes `run.py demo cue` play the next cue of the tape.
  See `run.py demo cue --help` for the cues.
  A cue shows no key badge, unless an `Env KEY "Click"` before it names one.

Use `Wait+Screen /text/` after each key, never a long `Sleep` to wait for something.
A `Wait` that times out fails the clip.
Leave each step a few seconds, and keep captions short: one idea each.

`just video` writes everything to `demo/out/`:

- `clips/<name>.mp4`: the clip, with its title card, its captions, its zooms and its key badges.
- `clips/<name>.gif`: the clip without the card, smaller, for the README.
- `clips/<name>.txt`: the screen text after each step of the tape.
  `just video` fails when it holds a real name: your user, host, home folder, this checkout's path, your git name or email, or the GitHub owner of the repo.
- `zellij-cockpit-features.mp4`: every clip in a row, after an intro card.

It needs vhs 0.12, ttyd, ffmpeg and `fc-match`, plus what `just e2e` needs.
The look depends on the fonts: install JetBrains Mono, DejaVu Sans Mono (or Adwaita Mono), Noto Sans and Noto Color Emoji.
`just video` fails when Noto Sans or JetBrains Mono is missing.
Recording takes about a minute per clip.

The README shows the GIFs from the [`media` branch](https://github.com/AymericFerreira/zellij-cockpit/tree/media), not from `main`.
GIFs weigh hundreds of KB each, and every new recording would add them again to the history of `main`.
The `media` branch holds a single commit.
On each release, the [release workflow](.github/workflows/release.yml) records the clips again, attaches the video to the release, and replaces that commit.
So the history keeps no old GIFs, and the README follows the latest release.

CI records every clip on each pull request, so a change that breaks a clip fails there.
It splits the clips into 4 shards, `demo / clips (1)` to `demo / clips (4)`, and records them at the same time.
`python3 demo/record.py --shard 2/4` records the second shard, and `--list` only prints its clips.
The split uses the seconds each clip takes, in `SECONDS` in `demo/record.py`, so the shards end at about the same time.
A new clip that is not in `SECONDS` counts as an average one, so it still lands in a shard.
When you rename or remove a clip, change `SECONDS` too: `record.py` stops when it names a clip that is not in `demo/clips.txt`.
It also stops when the shards do not hold every clip exactly once, and CI checks that before it records.
A PR does not join the video: only a release does.
The GIFs and the clips of a PR are in the `demo-clips-1` to `demo-clips-4` artifacts of its CI run, one per shard.

A PR skips the clips when it changes only Markdown files at the top of the repo, such as this README, or `LICENSE`.
No clip reads those files.
Any other change records the clips, also a change in `demo/`, `tests/`, `src/`, `assets/` or a workflow.

## Releases

Versions come from the commit titles on `main`, which follow [Conventional Commits](https://www.conventionalcommits.org).
A `fix:` commit makes a patch release, and a `feat:` commit makes a minor release.
A `!` after the type, as in `feat!:`, or a `BREAKING CHANGE:` footer makes a major release.
Other types, such as `docs:` or `chore:`, make no release and do not show in the changelog.

[release-please](https://github.com/googleapis/release-please) keeps one open pull request with the next release.
That PR sets the new version in `Cargo.toml` and `Cargo.lock`, and adds the new entries to `CHANGELOG.md`.
It updates itself after each merge to `main`.
To make a release, merge that PR.
The [release workflow](.github/workflows/release.yml) then tags `vX.Y.Z`, creates the GitHub release, and uploads the files listed in [Install from a release](#install-from-a-release).

release-please writes `CHANGELOG.md`, so do not edit it by hand.
To see the release files before a release, run `just dist`: it builds them into `dist/`.

## Configuration

`cockpit-tree` has its own settings file, see [Map page of a PR](#map-page-of-a-pr).

Optional keys in the plugin block (see `assets/layout.kdl`):

| Key        | Default                                       | Meaning                              |
|------------|-----------------------------------------------|--------------------------------------|
| `interval` | `3`                                           | seconds between metric refreshes     |
| `helper`   | `$HOME/.config/zellij/plugins/cockpit-helper` | path to the helper binary            |
| `preset`   | `balanced`                                    | `compact`, `balanced`, or `full`     |
| `claude`   | `true`                                        | show Claude usage                    |
| `codex`    | `true`                                        | show Codex usage (when `~/.codex` has logs) |

Preset defaults:

| Preset     | Behavior |
|------------|----------|
| `compact`  | CPU/MEM/SWAP plus provider rate-limit windows; hides cost and token totals |
| `balanced` | current default: CPU/MEM/SWAP, cost, tokens, window bar, percent, provider labels |
| `full`     | everything `balanced` shows, plus the memory-pressure bar and percentage next to MEM |

Any explicit toggle overrides the preset:

| Toggle | Meaning |
|--------|---------|
| `cpu`, `mem`, `swap` | show or hide system segments |
| `pressure` | show the memory-pressure bar and percentage next to MEM (macOS). Pressure colors the MEM number either way; this only controls whether the number itself is drawn |
| `cost`, `tokens`, `window`, `percent`, `provider_labels` | show or hide provider segment details |
| `activity` | show the running-command marker on tabs (default `true`) |
| `pane_title` | show the focused pane's title between the tabs and the metrics (default `true`). zellij 0.46 draws no title row above a tab's only pane, so this keeps its name and PR tag in view. It is cut to fit, and left out when the metrics need the room |
| `live` | fetch the real rate-limit quota (default `true`). `false` keeps the helper offline: no credentials read, no network, window falls back to an estimate. See [Rate-limit window](#rate-limit-window) |
| `usage_alerts` | the used shares, in percent, that send a [usage alert](#usage-alerts) to the notify hook (default `"80,95"`). `""` turns them off |

The SWAP segment is hidden on systems with no swap configured.
Where memory pressure is unavailable (everything but macOS), MEM falls back to being colored
by used/total against `mem_warn` / `mem_crit`.

Booleans accept `true/false`, `1/0`, `yes/no`, and `on/off`.

Glyph and threshold keys:

| Key | Meaning |
|-----|---------|
| `ascii` | use ASCII-safe default glyphs (`~`, `!`, `+`, `x`, `>`) |
| `glyph_working`, `glyph_waiting`, `glyph_done`, `glyph_failed` | override attention glyphs |
| `glyph_running` | override the running-command marker (default `▶`, `>` with `ascii`) |
| `cpu_warn`, `cpu_crit`, `mem_warn`, `mem_crit`, `window_warn`, `window_crit` | warning/critical percentages |
| `pressure_warn`, `pressure_crit` | memory-pressure percentages that color MEM on macOS (default `50` / `75`) |
| `swap_warn_gb`, `swap_crit_gb` | swap thresholds in **gigabytes**, not percent (default `1` / `4`). macOS grows its swap file on demand, so a percentage of total swap means nothing |

The layout also keeps zellij's built-in `status-bar` (keybinding hints) at the bottom — see
[`assets/layout.kdl`](assets/layout.kdl).

Examples:

```kdl
// Minimal and portable.
preset "compact"
ascii "true"
```

```kdl
// Keep the default density but hide money.
preset "balanced"
cost "false"
```

```kdl
// Explicit high-detail layout with custom attention markers.
preset "full"
glyph_working "..."
glyph_waiting "!"
glyph_done "ok"
window_crit "90"
```

## Rate-limit window

The percentage in the `5h` segment is **quota actually used**, fetched from the provider - not a
guess. For Claude it comes from `GET /api/oauth/usage`, the same endpoint behind Claude Code's
`/usage` command; for Codex it comes from the `rate_limits` its session logs already record.

This matters because the obvious local substitute is wrong. From the logs alone you can only tell
how much of the 5-hour window has *elapsed*, and elapsed time is not spent quota: a window can be
72% elapsed while you have used 12% of it. Showing that as "72%" reads like you are nearly out
when you are barely started.

So when the real quota is unavailable, the bar **shows no percentage at all** and dims the bar:

```
Claude · $4.21 · 312k | 5h ▓░░░░ 14% 4h05m left   ← real quota, colored
Claude · $4.21 · 312k | 5h ▓▓▓▓░ 4h05m left       ← estimate: bar dimmed, no percentage
```

The reset countdown is shown either way, because that part of the estimate is sound.

**What this costs you.** The helper reads the OAuth token Claude Code already stored (macOS
Keychain; `~/.claude/.credentials.json` elsewhere), sends it to Anthropic, and drops it - it is
never logged or written anywhere.

The endpoint is undocumented and **rate limits hard**: a handful of requests in a few minutes is
enough to trip it, and it then stays tripped for a long time. Being locked out is worse than being
slightly stale, since a lockout costs the percentage entirely. So the helper polls it slowly and
gives up quickly:

- a successful read is cached for **10 minutes** (six requests an hour, however fast the bar ticks)
- a `429` waits at least **30 minutes** before trying again
- any other failure backs off from 5 minutes, doubling to at most an hour
- a window older than **30 minutes** is discarded rather than presented as current

The countdown stays exact between fetches regardless, because what gets cached is the absolute
reset time, not a duration. Staleness therefore only ever affects the percentage, and only by
minutes.

Set `live "false"` to switch all of this off: no credentials are read, no request is made, and the
window falls back to the estimate. `just doctor` reports which one you are getting.

The same numbers drive the [usage alerts](#usage-alerts).

## Pricing

Model prices live in the per-agent `pricing.rs` files
([`src/claude/pricing.rs`](src/claude/pricing.rs), [`src/codex/pricing.rs`](src/codex/pricing.rs)),
in USD per 1M tokens with cache multipliers. These are list-price estimates for
display, not a billing authority; subscription plans, credits, regional pricing,
fast modes, and provider price changes can make real account cost differ. Update
them there when prices change.

## Troubleshooting

- **No metrics / blank right side** — run `just helper` (or `cockpit-helper`) directly; it should
  print one JSON line. If not, check the helper path in your plugin config.
- **Install/config uncertainty** — run `just doctor`; it checks the helper, cache
  directory, Zellij on PATH, installed plugin files, Claude settings, and local agent logs.
- **Attention icons never appear**: check that you run zellij 0.46 or newer (`zellij --version`).
  Then check that zellij sees the agent: `zellij action list-panes --json` shows an `attention`
  and a `program_status` for each pane.
  Claude Code turns its reporting off if zellij answers its first query too late.
  `claude --debug` logs `Terminal capabilities: programStatus=yes|no`.
- **A PR did not tag its pane**: read `~/.cache/zellij-cockpit/pr.log`.
  The PR tags need `zellij` 0.46+ (for `rename-pane --pane-id`) and `gh` on PATH inside Claude Code.
- **The notify hook never runs**: check that it is executable (`chmod +x`), then read `~/.cache/zellij-cockpit/pr.log`.
  It logs a line when the hook is not executable, fails, or runs past 10 seconds.
  For usage alerts, read `~/.cache/zellij-cockpit/alerts.log`: it has one line per event sent.
- **Permission errors** — reload the plugin and accept the RunCommands and
  ReadApplicationState prompts.

## Background

Started as a fix/rewrite after [zellij-load](https://github.com/Christian-Prather/zellij-load)'s
daemon turned out to be broken on macOS. zellij-cockpit keeps the good idea (system load in the
bar), drops the fragile daemon/lock-file design, moves everything to the top row, and adds Claude
usage + tab attention. Design owes thanks to
[zellaude](https://github.com/ishefi/zellaude) (top-bar via `default_tab_template`, hook bridge)
and [zellij-attention](https://github.com/KiryuuLight/zellij-attention) (broadcast-pipe attention).

## License

MIT — see [LICENSE](LICENSE).
