#!/usr/bin/env python3
"""Record the feature clips with vhs, and join them into one video.

    record.py              record every clip of clips.txt, then join them
    record.py NAME ...     record only these clips, without the join
    record.py --shard I/N  record part I of N of the clips, without the join
    record.py --list ...   only print the clips it would record

CI records the clips of a pull request in 4 jobs at once, one shard each.
`shards` splits the clips by the seconds each one takes, so the jobs end at
about the same time. Every clip lands in exactly one shard.

Each clip is one tape in demo/tapes/. clips.txt says which clips the video
shows, and in which order. Everything else about a clip is in its tape:

    # Title: Attention on every tab           the title card, large
    # About: See which agent needs you, ...   one sentence under it
    Env CAPTION "Press Alt t to open the tree"
                    a caption from now on, in a pill over the terminal
    Env ZOOM "tabs"
                    zoom on an area until the next caption or zoom: a name
                    of AREAS below, or "cells ROW COL ROW COL", the top-left
                    and bottom-right cells. A negative number counts from
                    the end: -1 is the last row or column.
    Env PLACE "top" put the next caption at the top of the window. It goes
                    there on its own when the zoom is on the lower half.
    Env PHONE "PR #482 in copperfox-api: CI failed"
                    a phone notification card slides in at the top right,
                    with this message, as a notify hook would send it
    Env BROWSER "https://github.com/..."
                    a browser card slides in with this address: what a key
                    that opens a link would show
    Env KEY "Click" the badge of the next key, for a key a viewer must not
                    see as such: Ctrl+] plays a cue
    Env CUE "click ashgrove-docs"
                    what the next Ctrl+] does, see `run.py demo cue`

The key badges come from the keys the tape presses. vhs prints each step
of a tape when it starts it. This script stamps each printed line with the
time, so the captions, the zooms and the badges come when their step runs.
A `Wait` takes as long as it takes, and the times still match.

For each clip, demo/out/clips/ gets:
    NAME.mp4   the title card, then the clip with captions, zooms and keys
    NAME.gif   the clip without the card, smaller, for the README
    NAME.txt   the screen text after each step, scanned for real names:
               the user, the host, the home folder, this checkout's path,
               the git name and email, and the GitHub owner.

The joined video is demo/out/zellij-cockpit-features.mp4.

Needs vhs, ttyd, ffmpeg and fc-match on PATH, plus what `just e2e` needs.
"""

from __future__ import annotations

import argparse
import itertools
import os
import re
import shutil
import subprocess
import sys
import threading
import time
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
RUN = REPO / "tests" / "e2e" / "run.py"
OUT = HERE / "out"
CLIPS = OUT / "clips"
WORK = OUT / "work"
VIDEO = OUT / "zellij-cockpit-features.mp4"

sys.dont_write_bytecode = True
sys.path.insert(0, str(REPO / "tests" / "e2e"))

import kit

# A clip that takes longer than this has a stuck step.
CLIP_TIMEOUT = 300
# The frame of every clip, as common/settings.tape draws it: the terminal
# is a window on the backdrop. INSET is the Margin plus the Padding there:
# where the first cell starts.
WIDTH, HEIGHT = 1920, 1080
INSET = 48 + 22
FPS = 30
BACKDROP = "0x141518"
TEXT = "0xe6e6e6"
DIM = "0x8b9096"
# The caption pill: dark, a little see-through, over the terminal.
PILL = (1500, 84)
PILL_COLOR = (14, 15, 17)
PILL_ALPHA = 0.88
# The pill sits this far from the top or the bottom of the frame. A zoom
# keeps its area out of that band.
PILL_GAP = 26
# The bottom pill leaves zellij's status bar, the last row, in view.
STATUS_ROW = 26
PILL_BAND = INSET + PILL_GAP + STATUS_ROW + 84 + 20
# The cards: their size, and the small title over their text.
CARDS = {
    "PHONE": ((640, 116), "ntfy  ·  zellij-cockpit  ·  now"),
    "BROWSER": ((860, 116), "Opens in your browser"),
}
CARD_COLOR = (44, 48, 56)
CARD_SHOWN = 4.5
KEY_COLOR = "0xa1c281"
SANS = "Noto Sans"
MONO = "JetBrains Mono"
CARD_SECONDS = 3.0
INTRO = (
    "zellij-cockpit",
    "A top bar and a session tree for your coding agents in zellij",
)
# Typed text longer than this gets no badge.
LONGEST_TYPED = 24
# How long a key badge stays, at least, after its key.
BADGE_SECONDS = 1.4
# A zoom eases in and out over this time, and goes no closer than ZOOM_MAX.
EASE_SECONDS = 0.5
ZOOM_MAX = 2.0
# Room around a zoomed area, in pixels of the frame.
ZOOM_ROOM = 70
# The names of the keys vhs prints, as a badge shows them.
KEY_NAMES = {
    "Enter": "Enter",
    "Escape": "Esc",
    "Backspace": "⌫",
    "Tab": "Tab",
    "Space": "Space",
    "Up": "↑",
    "Down": "↓",
    "Left": "←",
    "Right": "→",
    "PageUp": "PgUp",
    "PageDown": "PgDn",
}
# Areas a tape can zoom on, by name: (top row, left column, bottom row,
# right column), from the terminal's columns C and rows R. The tree opens at
# 5% from the top left, 90% wide and high, with the preview on its right.
AREAS: dict[str, Callable[[int, int], tuple[int, int, int, int]]] = {
    "bar": lambda c, r: (0, 0, 0, c - 1),
    "tabs": lambda c, r: (0, 0, 0, 72),
    "usage": lambda c, r: (0, c - 78, 0, c - 1),
    "left-frame": lambda c, r: (1, 0, 2, c // 2 - 30),
    "right-frame": lambda c, r: (1, c // 2, 2, c - 30),
    "left-pane": lambda c, r: (1, 0, r // 2, c // 2),
    "right-pane": lambda c, r: (1, c // 2, r - 1, c - 1),
    "tree": lambda c, r: (2, c // 20, r // 2, c // 2),
    "popup-top": lambda c, r: (2, c // 20, 12, c - c // 20),
    "preview": lambda c, r: (r // 2, c // 2 + 1, r - 4, c - c // 20),
    "footer": lambda c, r: (r - 5, c // 20, r - 2, c - c // 20),
    "shell": lambda c, r: (0, 0, 20, c * 2 // 3),
    "status": lambda c, r: (r - 3, 0, r - 1, c * 2 // 3),
}


@dataclass
class Clip:
    name: str
    title: str = ""
    about: str = ""

    @property
    def tape(self) -> Path:
        return HERE / "tapes" / f"{self.name}.tape"

    def out(self, ext: str) -> Path:
        return CLIPS / f"{self.name}.{ext}"

    def work(self, ext: str) -> Path:
        return WORK / f"{self.name}.{ext}"


@dataclass
class Overlay:
    """A text drawn from `start` to `end`, in seconds of the clip, at the
    top of the window or at its bottom."""

    text: str
    start: float
    end: float
    top: bool = False


@dataclass
class Zoom:
    """A zoom on the frame point (x, y), `scale` times, from `start` to
    `end`, easing in after `start` and out after `end`. The point shows at
    (sx, sy) of the frame: the middle of the room the caption leaves."""

    x: float
    y: float
    scale: float
    start: float
    end: float
    sx: float
    sy: float


@dataclass
class Notes:
    captions: list[Overlay] = field(default_factory=list)
    keys: list[Overlay] = field(default_factory=list)
    zooms: list[Zoom] = field(default_factory=list)
    # Cards that slide in: (kind, text, start, end), kind PHONE or BROWSER.
    cards: list[tuple[str, str, float, float]] = field(default_factory=list)


@dataclass
class Grid:
    """Where the terminal cells are in the frame."""

    cols: int
    rows: int

    @property
    def cell(self) -> tuple[float, float]:
        return (
            (WIDTH - 2 * INSET) / self.cols,
            (HEIGHT - 2 * INSET) / self.rows,
        )

    def area(self, spec: str) -> tuple[float, float, float, float]:
        """The frame rectangle (x1, y1, x2, y2) of a ZOOM value."""
        words = spec.split()
        if words and words[0] == "cells" and len(words) == 5:
            r1, c1, r2, c2 = (int(w) for w in words[1:])
        elif spec in AREAS:
            r1, c1, r2, c2 = AREAS[spec](self.cols, self.rows)
        else:
            raise SystemExit(
                f"ZOOM {spec!r}: use 'cells R1 C1 R2 C2' or one of {sorted(AREAS)}"
            )
        r1, r2 = (r % self.rows for r in (r1, r2))
        c1, c2 = (c % self.cols for c in (c1, c2))
        cw, ch = self.cell
        return (
            INSET + c1 * cw,
            INSET + r1 * ch,
            INSET + (c2 + 1) * cw,
            INSET + (r2 + 1) * ch,
        )


def read_clips() -> list[Clip]:
    """The clips of clips.txt, in order. Every tape must be listed, so a
    feature you remove cannot leave its tape behind."""
    names = []
    for line in (HERE / "clips.txt").read_text().splitlines():
        line = line.strip()
        if line and not line.startswith("#"):
            names.append(line.split()[0])
    missing = [n for n in names if not (HERE / "tapes" / f"{n}.tape").exists()]
    if missing:
        raise SystemExit(f"clips.txt names tapes that do not exist: {missing}")
    unlisted = sorted(
        p.stem for p in (HERE / "tapes").glob("*.tape") if p.stem not in names
    )
    if unlisted:
        raise SystemExit(f"tapes not in clips.txt: {unlisted}. List or delete them.")
    if len(set(names)) != len(names):
        raise SystemExit("clips.txt names a tape twice")
    clips = []
    for name in names:
        clip = Clip(name)
        for line in clip.tape.read_text().splitlines():
            if line.startswith("# Title:"):
                clip.title = line.split(":", 1)[1].strip()
            elif line.startswith("# About:"):
                clip.about = line.split(":", 1)[1].strip()
        if not clip.title or not clip.about:
            raise SystemExit(f"{clip.tape}: needs a '# Title:' and an '# About:' line")
        clips.append(clip)
    return clips


def missing_glyphs(clips: list[Clip]) -> list[str]:
    """The texts the caption font cannot draw. drawtext has no fallback
    font: it would draw an empty box, for an arrow or a check mark."""
    path = font(SANS)
    charset = subprocess.run(
        ["fc-query", "-f", "%{charset}", path], capture_output=True, text=True, check=True
    ).stdout
    ranges = []
    for part in charset.split():
        first, _, last = part.partition("-")
        ranges.append((int(first, 16), int(last or first, 16)))
    drawn = re.compile(r'(?:Env (?:CAPTION|PHONE|BROWSER) "|# (?:Title|About): )(.*?)"?\s*$')
    found = []
    for text in [*INTRO, *(l for c in clips for l in c.tape.read_text().splitlines())]:
        m = drawn.match(text)
        text = m.group(1) if m else text if text in INTRO else ""
        bad = sorted({ch for ch in text if not any(a <= ord(ch) <= b for a, b in ranges)})
        if bad:
            found.append(f"{' '.join(bad)} in: {text}")
    return found


# About how many seconds CI takes to record each clip, from the run of PR #68.
# `shards` uses them to balance the jobs. A clip that is not here counts as
# DEFAULT_SECONDS, so a new clip still lands in a shard. "basics" took 156 s
# there, as the first clip of the run, with some one-time work in it. Every
# shard pays that once, so 75 here is a guess for the clip alone.
SECONDS = {
    "basics": 75,
    "attention": 102,
    "usage": 70,
    "pr-tags": 71,
    "pr-tags-many": 63,
    "ready": 105,
    "notify": 79,
    "restart": 51,
    "tree": 74,
    "filter": 70,
    "answer": 70,
    "answer-panel": 81,
    "close": 61,
    "new": 46,
    "resume": 55,
    "json": 66,
    "setup": 69,
}
DEFAULT_SECONDS = 75


def shards(names: list[str], count: int) -> list[list[str]]:
    """Split the clips into `count` shards of about the same time. The
    longest clip goes first, to the shard with the least time so far. Each
    shard keeps the order of clips.txt."""
    parts: list[list[str]] = [[] for _ in range(count)]
    totals = [0] * count
    longest_first = sorted(
        range(len(names)), key=lambda i: (-SECONDS.get(names[i], DEFAULT_SECONDS), i)
    )
    for i in longest_first:
        shard = min(range(count), key=lambda s: (totals[s], s))
        parts[shard].append(i)
        totals[shard] += SECONDS.get(names[i], DEFAULT_SECONDS)
    return [[names[i] for i in sorted(part)] for part in parts]


def parse_shard(text: str) -> tuple[int, int]:
    """'2/4' gives (2, 4): the second of 4 shards."""
    m = re.fullmatch(r"(\d+)/(\d+)", text)
    if not m or not 1 <= int(m[1]) <= int(m[2]):
        raise argparse.ArgumentTypeError(f"want I/N with 1 <= I <= N, not {text!r}")
    return int(m[1]), int(m[2])


def need_tools() -> None:
    missing = [
        t
        for t in ["vhs", "ttyd", "ffmpeg", "ffprobe", "fc-match", "fc-query"]
        if not shutil.which(t)
    ]
    if missing:
        raise SystemExit(
            f"missing on PATH: {', '.join(missing)}. "
            "See the Feature video part of the README."
        )


def font(family: str, bold: bool = False) -> str:
    """The font file of `family`. fc-match always answers, with another
    font when the family is missing: fail then, the look would change."""
    out = subprocess.run(
        ["fc-match", "-f", "%{family}|%{file}", f"{family}:bold" if bold else family],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    found, _, path = out.partition("|")
    # JetBrains Mono also comes as "JetBrainsMono Nerd Font".
    squash = family.replace(" ", "").lower()
    if squash not in found.replace(" ", "").lower():
        raise SystemExit(f"font {family!r} is not installed: fc-match gave {found!r}")
    return path


def vhs_env(cues: Path) -> dict[str, str]:
    """The environment of the shell vhs starts. Nothing of the zellij or
    tmux session you run this from must reach the demo. ZELLIJ_BIN stays:
    it names the zellij the demo runs."""
    env = {
        k: v
        for k, v in os.environ.items()
        if k == "ZELLIJ_BIN"
        or not (k.startswith("ZELLIJ") or k in {"TMUX", "TMUX_PANE"})
    }
    env["DEMO_CUES"] = str(cues)
    return env


def expand(tape: Path) -> list[str]:
    """The lines of `tape`, with each `Source` replaced by the lines of its
    tape, as vhs runs them. Paths are from the repo, where vhs runs."""
    lines = []
    for line in tape.read_text().splitlines():
        found = re.match(r"\s*Source\s+(\S+)", line)
        if found:
            lines += expand(REPO / found.group(1).strip('"'))
        else:
            lines.append(line)
    return lines


def env_value(line: str, name: str) -> str | None:
    """The value of `Env NAME "value"` in a tape line."""
    found = re.match(rf'\s*Env\s+{name}\s+"(.*)"\s*$', line)
    return found.group(1) if found else None


def record(clip: Clip) -> str | None:
    """Record one clip. Returns why it failed, or None."""
    for path in [clip.out("mp4"), clip.out("gif"), clip.out("txt")]:
        path.unlink(missing_ok=True)
    lines = expand(clip.tape)
    cues = clip.work("cues")
    cues.write_text(
        "".join(f"{v}\n" for v in (env_value(l, "CUE") for l in lines) if v)
    )
    raw = clip.work("mp4")
    raw.unlink(missing_ok=True)
    tape = clip.work("tape")
    # Paths from the repo, where vhs runs: an absolute path does not parse.
    # vhs writes a txt only for an Output line, not for -o.
    outputs = [
        f'Output "{raw.relative_to(REPO)}"',
        f'Output "{clip.out("txt").relative_to(REPO)}"',
    ]
    tape.write_text("\n".join(outputs + lines) + "\n")
    stamped: list[tuple[float, str]] = []
    try:
        proc = subprocess.Popen(
            ["vhs", str(tape)],
            cwd=REPO,
            env=vhs_env(cues),
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
        )
        started = time.monotonic()

        def read() -> None:
            for line in proc.stdout:
                stamped.append((time.monotonic() - started, line.rstrip("\n")))

        reader = threading.Thread(target=read, daemon=True)
        reader.start()
        try:
            code = proc.wait(timeout=CLIP_TIMEOUT)
        except subprocess.TimeoutExpired:
            proc.kill()
            return f"vhs ran for more than {CLIP_TIMEOUT}s"
        reader.join(5)
    finally:
        # The tape stops the demo itself. This is for a tape that failed.
        subprocess.run(
            [sys.executable, str(RUN), "demo", "stop"],
            capture_output=True,
            check=False,
        )
    clip.work("log").write_text("".join(f"{t:8.3f} {l}\n" for t, l in stamped))
    if code != 0:
        return "vhs failed:\n" + "\n".join(l for _, l in stamped[-30:])
    for path in [raw, clip.out("txt")]:
        if not path.exists():
            return f"vhs wrote no {path.name}"
    error = scan(clip)
    if error:
        return error
    notes = timeline(stamped, seconds(raw), grid(clip))
    finish(clip, raw, notes)
    return None


def grid(clip: Clip) -> Grid:
    """The columns and rows of the terminal, from the screen text: the bar
    fills the first row, and each screen has one line per row."""
    screens = [
        s.strip("\n").split("\n")
        for s in clip.out("txt").read_text().split("─" * 80)
        if s.strip()
    ]
    cols = max(len(s[0]) for s in screens)
    rows = max(len(s) for s in screens)
    return Grid(cols, rows)


def timeline(stamped: list[tuple[float, str]], length: float, cells: Grid) -> Notes:
    """The captions, zooms and key badges, in seconds of the clip, from the
    steps vhs printed. The clip runs from the first Show to the last Hide."""
    steps = [(t, l.strip()) for t, l in stamped]
    show = next(t for t, l in steps if l == "Show")
    hide = max((t for t, l in steps if l == "Hide" and t > show), default=None)
    if hide is None:
        hide = show + length
    # Video time can run a little slower than the clock: scale to match.
    scale = length / (hide - show) if hide > show else 1.0
    notes = Notes()
    label = None
    place_top = False
    for t, line in steps:
        if not show <= t < hide:
            continue
        at = (t - show) * scale
        value = re.match(r"Env (\w+)=(.*)", line)
        if value:
            name, text = value.groups()
            if name == "CAPTION":
                notes.captions.append(Overlay(text, at, length, place_top))
                place_top = False
                # A zoom lasts until the next caption.
                if notes.zooms and notes.zooms[-1].end > at:
                    notes.zooms[-1].end = at
            elif name == "ZOOM":
                if notes.zooms and notes.zooms[-1].end > at:
                    notes.zooms[-1].end = at
                if text:
                    area = cells.area(text)
                    # The caption of this step goes where it hides nothing:
                    # at the top when the area is on the lower half.
                    caption = None
                    if notes.captions and abs(notes.captions[-1].start - at) < 0.05:
                        caption = notes.captions[-1]
                        if (area[1] + area[3]) / 2 > HEIGHT * 0.55:
                            caption.top = True
                    elif notes.captions:
                        # A zoom later in the step keeps the pill where it is.
                        caption = notes.captions[-1]
                    top = caption.top if caption else False
                    zoom = zoom_on(area, at, length, top)
                    last = notes.zooms[-1] if notes.zooms else None
                    if zoom and last and same_view(last, zoom) and at - last.end < 0.05:
                        # The next step zooms on the same thing: the camera
                        # stays, rather than zoom out and in again.
                        last.end = length
                    elif zoom:
                        notes.zooms.append(zoom)
            elif name == "PLACE":
                place_top = text == "top"
            elif name == "KEY":
                label = text
            elif name in CARDS:
                notes.cards.append((name, text, at, at + CARD_SHOWN))
            continue
        text = badge(line)
        if text is None:
            continue
        if label is not None:
            text, label = label, None
        elif text == "Ctrl ]":
            # A cue, not a key a person presses.
            continue
        if not text:
            continue
        typed = len(text) if line.startswith("Type") else 0
        end = at + max(BADGE_SECONDS, typed * 0.12 + 1.0)
        notes.keys.append(Overlay(text, at, end))
    # Each one ends where the next one starts.
    for items in [notes.captions, notes.keys]:
        for a, b in itertools.pairwise(items):
            a.end = min(a.end, b.start)
    # A key shows in the pill of the caption it comes with.
    for k in notes.keys:
        now = [c for c in notes.captions if c.start <= k.start + 0.05]
        k.top = now[-1].top if now else False
    return notes


def same_view(a: Zoom, b: Zoom) -> bool:
    """Whether two zooms show the same part of the frame at the same place."""
    return all(
        abs(p - q) < 0.5
        for p, q in [(a.x, b.x), (a.y, b.y), (a.scale * 100, b.scale * 100), (a.sx, b.sx), (a.sy, b.sy)]
    )


def zoom_on(
    area: tuple[float, float, float, float], at: float, end: float, top: bool
) -> Zoom | None:
    """Fit `area` in the part of the frame the caption pill leaves free."""
    x1, y1, x2, y2 = area
    room = HEIGHT - PILL_BAND
    scale = min(
        ZOOM_MAX,
        WIDTH / (x2 - x1 + 2 * ZOOM_ROOM),
        room / (y2 - y1 + 2 * ZOOM_ROOM),
    )
    if scale < 1.1:
        return None
    sy = PILL_BAND + room / 2 if top else room / 2
    return Zoom((x1 + x2) / 2, (y1 + y2) / 2, scale, at, end, WIDTH / 2, sy)


def badge(line: str) -> str | None:
    """The badge of a key step vhs printed, or None for another step."""
    found = re.match(r"Type(?:@\S+)? (.*)", line)
    if found:
        # A long command shows on screen as it is typed: no badge.
        text = found.group(1)
        return text if len(text) <= LONGEST_TYPED else ""
    found = re.match(r"(Ctrl|Alt|Shift)((?: \S+)+)$", line)
    if found:
        return f"{found.group(1)} {found.group(2).strip()}"
    found = re.match(r"(\w+) (\d+)$", line)
    if found and found.group(1) in KEY_NAMES:
        name, count = KEY_NAMES[found.group(1)], int(found.group(2))
        return name if count == 1 else f"{name} ×{count}"
    return None


def scan(clip: Clip) -> str | None:
    """Fail when a real name shows in the clip's screen text."""
    text = clip.out("txt").read_text(errors="replace").lower()
    found = sorted(n for n in kit.real_names() if n.lower() in text)
    if found:
        return f"the clip shows real names: {found}"
    return None


def probe(path: Path, entry: str) -> str:
    return subprocess.run(
        [
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            entry,
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            str(path),
        ],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()


def seconds(path: Path) -> float:
    return float(probe(path, "format=duration"))


def ffmpeg(*args: str) -> None:
    subprocess.run(
        ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *args],
        cwd=WORK,
        check=True,
    )


def text_file(name: str, text: str) -> str:
    """Write `text` for drawtext's textfile, so no character needs
    escaping. Returns its path from WORK, where ffmpeg runs."""
    path = WORK / "text" / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    return str(path.relative_to(WORK))


def drawtext(file: str, **opts: str | int) -> str:
    args = [f"textfile={file}", "expansion=none"]
    args += [f"{k}={v}" for k, v in opts.items()]
    return "drawtext=" + ":".join(args)


def card(name: str, title: str, about: str) -> Path:
    """A title card: the title large, one sentence under it, fading in
    and out on the backdrop."""
    out = WORK / f"card-{name}.mp4"
    fade = CARD_SECONDS - 0.4
    ffmpeg(
        "-f",
        "lavfi",
        "-i",
        f"color=c={BACKDROP}:s={WIDTH}x{HEIGHT}:r={FPS}:d={CARD_SECONDS}",
        "-vf",
        ",".join(
            [
                drawtext(
                    text_file(f"{name}.title", title),
                    fontfile=f"'{font(SANS, bold=True)}'",
                    fontsize=76,
                    fontcolor=TEXT,
                    x="(w-text_w)/2",
                    y="h/2-text_h-14",
                ),
                drawtext(
                    text_file(f"{name}.about", about),
                    fontfile=f"'{font(SANS)}'",
                    fontsize=38,
                    fontcolor=DIM,
                    x="(w-text_w)/2",
                    y="h/2+30",
                ),
                "fade=t=in:st=0:d=0.4",
                f"fade=t=out:st={fade}:d=0.4",
                "format=yuv420p",
            ]
        ),
        "-c:v",
        "libx264",
        "-crf",
        "18",
        out.name,
    )
    return out


def pill() -> Path:
    """The caption pill: a rounded dark rectangle, a little see-through,
    with smooth edges."""
    return rounded("pill", PILL, PILL[1] / 2, PILL_COLOR, PILL_ALPHA)


def rounded(
    name: str,
    size: tuple[int, int],
    r: float,
    color: tuple[int, int, int],
    alpha_max: float,
) -> Path:
    """A rounded rectangle with smooth edges, as a PNG with alpha."""
    out = WORK / f"{name}.png"
    w, h = size
    # How far a pixel is outside the rounded rectangle: <= 0 inside.
    dx = f"max(max({r}-X,X-({w - 1}-{r})),0)"
    dy = f"max(max({r}-Y,Y-({h - 1}-{r})),0)"
    edge = f"(hypot({dx},{dy})-{r - 0.5})"
    alpha = f"{255 * alpha_max}*clip(1-{edge},0,1)"
    red, green, blue = color
    ffmpeg(
        "-f",
        "lavfi",
        "-i",
        f"color=c=black:s={w}x{h},format=rgba",
        "-vf",
        f"geq=r={red}:g={green}:b={blue}:a='{alpha}'",
        "-frames:v",
        "1",
        out.name,
    )
    return out


def zoom_filters(zooms: list[Zoom], rate: str) -> list[str]:
    """Zoom and pan with zoompan: the scale and the point ease in and out, so
    the camera glides. One expression of the time for each, built from the
    zooms.

    zoompan cuts its window at whole pixels of its input. The frame is twice
    as large first, so the camera moves in half pixels and does not shake.
    A scale filter with eval=frame then a crop does not work: the crop keeps
    the size the frame had at the start, and every zoom goes to the top
    left corner. zoompan makes one frame of each frame at `rate`, the rate
    of the clip: another rate would change the clip's length."""
    if not zooms:
        return []

    def eased(z: Zoom) -> str:
        d = EASE_SECONDS
        up = f"(it-{z.start:.3f})/{d}"
        down = f"1-(it-{z.end:.3f})/{d}"
        smooth = "({u})*({u})*(3-2*({u}))"
        return (
            f"if(lt(it,{z.start:.3f}),0,"
            f"if(lt(it,{z.start + d:.3f}),{smooth.format(u=up)},"
            f"if(lt(it,{z.end:.3f}),1,"
            f"if(lt(it,{z.end + d:.3f}),{smooth.format(u=down)},0))))"
        )

    def glide(rest: float, values: list[tuple[float, Zoom]]) -> str:
        """`rest` with no zoom, each zoom's value as it eases in."""
        return f"{rest:.2f}" + "".join(
            f"+({v - rest:.2f})*{eased(z)}" for v, z in values
        )

    scale = glide(1.0, [(z.scale, z) for z in zooms])
    cx = glide(WIDTH / 2, [(z.x, z) for z in zooms])
    cy = glide(HEIGHT / 2, [(z.y, z) for z in zooms])
    sx = glide(WIDTH / 2, [(z.sx, z) for z in zooms])
    sy = glide(HEIGHT / 2, [(z.sy, z) for z in zooms])
    # The top left of the window, in pixels of the frame: the zoom point
    # lands on (sx, sy), and the window stays inside the frame.
    x = f"2*clip(({cx})-({sx})/zoom,0,{WIDTH}-{WIDTH}/zoom)"
    y = f"2*clip(({cy})-({sy})/zoom,0,{HEIGHT}-{HEIGHT}/zoom)"
    return [
        f"scale={2 * WIDTH}:{2 * HEIGHT}:flags=bicubic",
        f"zoompan=z='{scale}':x='{x}':y='{y}':d=1:s={WIDTH}x{HEIGHT}:fps={rate}",
        # zoompan's frames have no duration: the fps filter at the end then
        # adds frames without end. New timestamps fix it.
        "setpts=N/FRAME_RATE/TB",
    ]


def finish(clip: Clip, raw: Path, notes: Notes) -> None:
    """The clip with its zooms, captions and key badges, then the final mp4
    with the title card first, and the GIF without it."""
    w, h = int(probe(raw, "stream=width")), int(probe(raw, "stream=height"))
    if (w, h) != (WIDTH, HEIGHT):
        raise SystemExit(f"{raw}: {w}x{h}, not {WIDTH}x{HEIGHT}")
    pw, ph = PILL
    px = (WIDTH - pw) // 2
    # Inside the window, clear of its edges.
    ys = {False: HEIGHT - INSET - ph - PILL_GAP - STATUS_ROW, True: INSET + PILL_GAP}
    rate = probe(raw, "stream=r_frame_rate")
    graph = [f"[0:v]{','.join([*zoom_filters(notes.zooms, rate), 'format=yuv420p'])}[z]"]
    last = "z"
    for top in (False, True):
        spans = [c for c in notes.captions if c.top == top]
        if not spans:
            continue
        on = "+".join(f"between(t,{c.start:.3f},{c.end:.3f})" for c in spans)
        out = f"p{int(top)}"
        graph.append(f"[{last}][1:v]overlay={px}:{ys[top]}:enable='{on}'[{out}]")
        last = out
    texts = []
    for i, c in enumerate(notes.captions):
        fade = f"min(1,(t-{c.start:.3f})/0.25)"
        texts.append(
            drawtext(
                text_file(f"{clip.name}.caption{i}", c.text),
                fontfile=f"'{font(SANS)}'",
                fontsize=36,
                fontcolor=TEXT,
                alpha=f"'{fade}'",
                x=px + 40,
                y=f"{ys[c.top] + ph // 2}-text_h/2-4",
                enable=f"'between(t,{c.start:.3f},{c.end:.3f})'",
            )
        )
    for i, k in enumerate(notes.keys):
        texts.append(
            drawtext(
                text_file(f"{clip.name}.key{i}", k.text),
                fontfile=f"'{font(MONO, bold=True)}'",
                fontsize=32,
                fontcolor=KEY_COLOR,
                x=f"{px + pw - 40}-text_w",
                y=f"{ys[k.top] + ph // 2}-text_h/2",
                enable=f"'between(t,{k.start:.3f},{k.end:.3f})'",
            )
        )
    inputs = ["-i", str(raw), "-i", pill().name]
    for kind, text, start, end in notes.cards:
        size, title = CARDS[kind]
        cw = size[0]
        # Slide in from the right edge, stay, slide back out.
        rest = WIDTH - INSET - 24 - cw
        d = 0.45
        u_in = f"(t-{start:.3f})/{d}"
        u_out = f"(t-{end:.3f})/{d}"
        ease = "({u})*({u})*(3-2*({u}))"
        x = (
            f"if(lt(t,{start:.3f}),{WIDTH},"
            f"if(lt(t,{start + d:.3f}),{WIDTH}-({WIDTH - rest})*{ease.format(u=u_in)},"
            f"if(lt(t,{end:.3f}),{rest},"
            f"{rest}+({WIDTH - rest})*{ease.format(u=u_out)})))"
        )
        on = f"between(t,{start:.3f},{end + d:.3f})"
        y = INSET + 24
        n = len(inputs) // 2
        inputs += ["-i", rounded(kind.lower(), size, 22, CARD_COLOR, 0.97).name]
        out = f"c{n}"
        graph.append(f"[{last}][{n}:v]overlay=x='{x}':y={y}:enable='{on}'[{out}]")
        last = out
        texts.append(
            drawtext(
                text_file(f"{clip.name}.{kind}{n}.title", title),
                fontfile=f"'{font(SANS, bold=True)}'",
                fontsize=24,
                fontcolor=DIM,
                x=f"'{x}+28'",
                y=y + 22,
                enable=f"'{on}'",
            )
        )
        texts.append(
            drawtext(
                text_file(f"{clip.name}.{kind}{n}.text", text),
                fontfile=f"'{font(MONO if kind == 'BROWSER' else SANS)}'",
                fontsize=26 if kind == "BROWSER" else 30,
                fontcolor=TEXT,
                x=f"'{x}+28'",
                y=y + 62,
                enable=f"'{on}'",
            )
        )
    graph.append(f"[{last}]{','.join([*texts, f'fps={FPS}', 'format=yuv420p'])}[out]")
    body = clip.work("body.mp4")
    ffmpeg(
        *inputs,
        "-filter_complex",
        ";".join(graph),
        "-map",
        "[out]",
        "-c:v",
        "libx264",
        "-crf",
        "20",
        body.name,
    )
    head = card(clip.name, clip.title, clip.about)
    concat([head, body], clip.out("mp4"))
    ffmpeg(
        "-i",
        body.name,
        "-vf",
        "fps=12,scale=1024:-2:flags=lanczos,split[a][b];"
        "[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=none",
        str(clip.out("gif")),
    )


def concat(parts: list[Path], out: Path) -> None:
    inputs = []
    for p in parts:
        inputs += ["-i", str(p)]
    chain = "".join(f"[{i}:v]" for i in range(len(parts)))
    ffmpeg(
        *inputs,
        "-filter_complex",
        f"{chain}concat=n={len(parts)}:v=1:a=0[out]",
        "-map",
        "[out]",
        "-c:v",
        "libx264",
        "-crf",
        "20",
        "-preset",
        "medium",
        "-movflags",
        "+faststart",
        str(out),
    )


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("names", nargs="*", help="record only these clips")
    parser.add_argument(
        "--shard",
        type=parse_shard,
        metavar="I/N",
        help="record only part I of N of the clips, without the join",
    )
    parser.add_argument(
        "--list",
        action="store_true",
        help="print the clips to record, with their seconds, and stop",
    )
    args = parser.parse_args()
    if args.shard and args.names:
        parser.error("give clip names or --shard, not both")
    # One line per clip as it ends, also in a CI log.
    sys.stdout.reconfigure(line_buffering=True)
    every = read_clips()
    stale = sorted(set(SECONDS) - {c.name for c in every})
    if stale:
        raise SystemExit(f"SECONDS names clips not in clips.txt: {stale}")
    clips = every
    if args.names:
        unknown = [n for n in args.names if n not in {c.name for c in clips}]
        if unknown:
            raise SystemExit(f"not in clips.txt: {unknown}")
        clips = [c for c in clips if c.name in args.names]
    if args.shard:
        index, count = args.shard
        all_names = [c.name for c in clips]
        parts = shards(all_names, count)
        # A clip in no shard would never be recorded on a PR.
        split = sorted(n for part in parts for n in part)
        if len(parts) != count or split != sorted(all_names):
            raise SystemExit(
                f"the {count} shards do not hold every clip exactly once: {parts}"
            )
        names = parts[index - 1]
        clips = [c for c in clips if c.name in names]
    if args.list:
        for c in clips:
            print(f"{c.name:<14} {SECONDS.get(c.name, DEFAULT_SECONDS):4d}s")
        total = sum(SECONDS.get(c.name, DEFAULT_SECONDS) for c in clips)
        print(f"{len(clips)} clips, about {total}s")
        return 0
    need_tools()
    for family in [SANS, MONO]:
        font(family)
    bad = missing_glyphs(every)
    if bad:
        raise SystemExit(
            f"{SANS} cannot draw these characters. Say them in words:\n  "
            + "\n  ".join(bad)
        )
    # A cold build takes minutes: do it before the first tape waits.
    print("building the demo binaries")
    kit.build(wasm=True)
    CLIPS.mkdir(parents=True, exist_ok=True)
    WORK.mkdir(parents=True, exist_ok=True)
    failed = []
    for clip in clips:
        started = time.monotonic()
        error = record(clip)
        took = time.monotonic() - started
        if error:
            failed.append(clip.name)
            print(f"FAIL  {clip.name:<10} {took:5.1f}s\n      {error}")
            continue
        gif_kb = clip.out("gif").stat().st_size // 1024
        print(
            f"PASS  {clip.name:<10} {took:5.1f}s  "
            f"clip {seconds(clip.out('mp4')):4.1f}s  gif {gif_kb:5d} KB  {clip.title}"
        )
    if failed:
        print(f"\n{len(failed)} of {len(clips)} clips failed: {', '.join(failed)}")
        return 1
    print(f"\n{len(clips)} clips in {CLIPS}")
    if args.names or args.shard:
        return 0
    intro = card("intro", *INTRO)
    concat([intro, *(c.out("mp4") for c in clips)], VIDEO)
    print(f"video: {VIDEO} ({seconds(VIDEO):.0f}s, {VIDEO.stat().st_size // 1024} KB)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
