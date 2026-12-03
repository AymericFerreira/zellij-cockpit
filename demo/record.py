#!/usr/bin/env python3
"""Record the feature clips with vhs, and join them into one video.

    record.py              record every clip of clips.txt, then join them
    record.py NAME ...     record only these clips, without the join

Each clip is one tape in demo/tapes/. clips.txt says which clips the video
shows, and in which order. Everything else about a clip is in its tape:

    # Title: Attention on every tab           the title card, large
    # About: See which agent needs you, ...   one sentence under it
    Env CAPTION "Press Alt t to open the tree"
                    a caption from now on, under the terminal
    Env KEY "Click"   the badge of the next key, for a key a viewer must
                    not see as such: Ctrl+] plays a cue
    Env CUE "click ashgrove-docs"
                    what the next Ctrl+] does, see `run.py demo cue`

The key badges come from the keys the tape presses. vhs prints each step
of a tape when it starts it. This script stamps each printed line with the
time, so the captions and the badges show when their step runs. A `Wait`
takes as long as it takes, and the times still match.

For each clip, demo/out/clips/ gets:
    NAME.mp4   the title card, then the clip with captions and key badges
    NAME.gif   the clip alone, smaller, for the README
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
# The frame of every clip. vhs draws the terminal window on the backdrop,
# with the size of common/settings.tape. The strip under it holds the
# captions and the key badges, so they never cover the terminal.
WIDTH, HEIGHT = 1920, 1080
FPS = 30
BACKDROP = "0x141518"
TEXT = "0xe6e6e6"
DIM = "0x8b9096"
BADGE = "0x2c3036"
SANS = "Noto Sans"
MONO = "JetBrains Mono"
CARD_SECONDS = 3.0
INTRO = (
    "zellij-cockpit",
    "A top bar and a session tree for your coding agents in zellij",
)
# How long a key badge stays, at least, after its key.
BADGE_SECONDS = 1.4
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
    """A text drawn from `start` to `end`, in seconds of the clip."""

    text: str
    start: float
    end: float


@dataclass
class Notes:
    captions: list[Overlay] = field(default_factory=list)
    keys: list[Overlay] = field(default_factory=list)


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


def need_tools() -> None:
    missing = [
        t
        for t in ["vhs", "ttyd", "ffmpeg", "ffprobe", "fc-match"]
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
    notes = timeline(stamped, seconds(raw))
    finish(clip, raw, notes)
    return None


def timeline(stamped: list[tuple[float, str]], length: float) -> Notes:
    """The captions and key badges, in seconds of the clip, from the steps
    vhs printed. The clip runs from the first Show to the last Hide."""
    steps = [(t, l.strip()) for t, l in stamped]
    show = next(t for t, l in steps if l == "Show")
    hide = max((t for t, l in steps if l == "Hide" and t > show), default=None)
    if hide is None:
        hide = show + length
    # Video time can run a little slower than the clock: scale to match.
    scale = length / (hide - show) if hide > show else 1.0
    notes = Notes()
    label = None
    for t, line in steps:
        if not show <= t < hide:
            continue
        at = (t - show) * scale
        caption = re.match(r"Env CAPTION=(.*)", line)
        key = re.match(r"Env KEY=(.*)", line)
        if caption:
            notes.captions.append(Overlay(caption.group(1), at, length))
            continue
        if key:
            label = key.group(1)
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
        typed = len(line) - len("Type ") if line.startswith("Type ") else 0
        end = at + max(BADGE_SECONDS, typed * 0.12 + 1.0)
        notes.keys.append(Overlay(text, at, end))
    # Each one ends where the next one starts.
    for items in [notes.captions, notes.keys]:
        for a, b in itertools.pairwise(items):
            a.end = min(a.end, b.start)
    return notes


def badge(line: str) -> str | None:
    """The badge of a key step vhs printed, or None for another step."""
    if line.startswith("Type "):
        return line[len("Type ") :]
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


def finish(clip: Clip, raw: Path, notes: Notes) -> None:
    """The clip with its captions and key badges, under the terminal, then
    the final mp4 with the title card first, and the GIF without it."""
    w, h = int(probe(raw, "stream=width")), int(probe(raw, "stream=height"))
    if w != WIDTH or h > HEIGHT:
        raise SystemExit(f"{raw}: {w}x{h} does not fit {WIDTH}x{HEIGHT}")
    # The strip under the terminal: captions on the left, keys on the right.
    middle = h + (HEIGHT - h) // 2
    filters = [f"pad={WIDTH}:{HEIGHT}:0:0:color={BACKDROP}"]
    for i, c in enumerate(notes.captions):
        filters.append(
            drawtext(
                text_file(f"{clip.name}.caption{i}", c.text),
                fontfile=f"'{font(SANS)}'",
                fontsize=38,
                fontcolor=TEXT,
                x=64,
                y=f"{middle}-text_h/2",
                enable=f"'between(t,{c.start:.3f},{c.end:.3f})'",
            )
        )
    for i, k in enumerate(notes.keys):
        filters.append(
            drawtext(
                text_file(f"{clip.name}.key{i}", k.text),
                fontfile=f"'{font(MONO, bold=True)}'",
                fontsize=34,
                fontcolor=TEXT,
                box=1,
                boxcolor=BADGE,
                boxborderw=18,
                x="w-text_w-82",
                y=f"{middle}-text_h/2",
                enable=f"'between(t,{k.start:.3f},{k.end:.3f})'",
            )
        )
    filters += [f"fps={FPS}", "format=yuv420p"]
    body = clip.work("body.mp4")
    ffmpeg(
        "-i",
        str(raw),
        "-vf",
        ",".join(filters),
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
        "fps=15,scale=1280:-2:flags=lanczos,split[a][b];"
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
    args = parser.parse_args()
    # One line per clip as it ends, also in a CI log.
    sys.stdout.reconfigure(line_buffering=True)
    need_tools()
    for family in [SANS, MONO]:
        font(family)
    clips = read_clips()
    if args.names:
        unknown = [n for n in args.names if n not in {c.name for c in clips}]
        if unknown:
            raise SystemExit(f"not in clips.txt: {unknown}")
        clips = [c for c in clips if c.name in args.names]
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
    if args.names:
        return 0
    intro = card("intro", *INTRO)
    concat([intro, *(c.out("mp4") for c in clips)], VIDEO)
    print(f"video: {VIDEO} ({seconds(VIDEO):.0f}s, {VIDEO.stat().st_size // 1024} KB)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
