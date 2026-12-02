#!/usr/bin/env python3
"""Record the feature clips with vhs, and join them into one video.

    record.py              record every clip of clips.txt, then join them
    record.py NAME ...     record only these clips, without the join

Each clip is one tape in demo/tapes/. clips.txt says which clips the video
shows, in which order, and the title shown before each one. Each tape starts
its own fresh demo, so clips never depend on each other.

For each clip, demo/out/clips/ gets an mp4 for the video, a GIF for the
README, and a txt of the screen text after each step of the tape. The txt
is scanned for real names: the user, the host, the home folder, this
checkout's path, the git name and email, and the GitHub owner. A clip that
shows one fails.

The joined video is demo/out/zellij-cockpit-features.mp4, and a webm of it.
Before each clip, it shows a title card made with ffmpeg.

Needs vhs, ttyd, ffmpeg and fc-match on PATH, plus what `just e2e` needs.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import time
from dataclasses import dataclass
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
RUN = REPO / "tests" / "e2e" / "run.py"
OUT = HERE / "out"
CLIPS = OUT / "clips"
VIDEO = OUT / "zellij-cockpit-features"

sys.dont_write_bytecode = True
sys.path.insert(0, str(REPO / "tests" / "e2e"))

import kit

# A clip that takes longer than this has a stuck step.
CLIP_TIMEOUT = 300
# The title cards use the colors of the vhs theme in common/settings.tape,
# Catppuccin Mocha: its background, text and dim text.
CARD_BG = "0x1e1e2e"
CARD_FG = "0xcdd6f4"
CARD_DIM = "0x7f849c"
CARD_FONT = "JetBrains Mono:bold"
CARD_SECONDS = 2.2
FPS = 30
INTRO = (
    "zellij-cockpit",
    "A top bar and a session tree for coding agents in zellij",
)


@dataclass
class Clip:
    name: str
    title: str

    @property
    def tape(self) -> Path:
        return HERE / "tapes" / f"{self.name}.tape"

    def out(self, ext: str) -> Path:
        return CLIPS / f"{self.name}.{ext}"


def read_clips() -> list[Clip]:
    """The clips of clips.txt, in order. Every tape must be listed, so a
    feature you remove cannot leave its tape behind."""
    clips = []
    for n, line in enumerate((HERE / "clips.txt").read_text().splitlines(), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        name, _, title = line.partition(" ")
        if not title.strip():
            raise SystemExit(f"clips.txt:{n}: no title after {name!r}")
        clips.append(Clip(name, title.strip()))
    names = [c.name for c in clips]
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


def vhs_env() -> dict[str, str]:
    """The environment of the shell vhs starts. Nothing of the zellij or
    tmux session you run this from must reach the demo. ZELLIJ_BIN stays:
    it names the zellij the demo runs."""
    return {
        k: v
        for k, v in os.environ.items()
        if k == "ZELLIJ_BIN"
        or not (k.startswith("ZELLIJ") or k in {"TMUX", "TMUX_PANE"})
    }


def record(clip: Clip) -> str | None:
    """Record one clip. Returns why it failed, or None."""
    for ext in ["mp4", "gif", "txt"]:
        clip.out(ext).unlink(missing_ok=True)
    tape = OUT / "tapes" / f"{clip.name}.tape"
    tape.parent.mkdir(parents=True, exist_ok=True)
    # vhs writes a txt only for an Output line in the tape, not for -o.
    # Paths from the repo, where vhs runs: an absolute path does not parse.
    outputs = "".join(
        f'Output "{clip.out(ext).relative_to(REPO)}"\n' for ext in ["mp4", "gif", "txt"]
    )
    tape.write_text(outputs + clip.tape.read_text())
    try:
        out = subprocess.run(
            ["vhs", "-q", str(tape)],
            cwd=REPO,
            env=vhs_env(),
            capture_output=True,
            text=True,
            timeout=CLIP_TIMEOUT,
            check=False,
        )
    except subprocess.TimeoutExpired:
        return f"vhs ran for more than {CLIP_TIMEOUT}s"
    finally:
        # The tape stops the demo itself. This is for a tape that failed.
        subprocess.run(
            [sys.executable, str(RUN), "demo", "stop"],
            capture_output=True,
            check=False,
        )
    if out.returncode != 0:
        lines = (out.stdout + out.stderr).strip().splitlines()
        return "vhs failed:\n" + "\n".join(lines[-30:])
    for ext in ["mp4", "gif", "txt"]:
        if not clip.out(ext).exists():
            return f"vhs wrote no {ext}"
    return scan(clip)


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
        cwd=OUT,
        check=True,
    )


def card(name: str, small: str, big: str, size: str) -> Path:
    """A title card: a small line, a big line, centered, fading in and out.
    The text goes through files, so no character needs escaping."""
    font = subprocess.run(
        ["fc-match", "-f", "%{file}", CARD_FONT],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()
    cards = OUT / "cards"
    cards.mkdir(exist_ok=True)
    (cards / f"{name}.small.txt").write_text(small)
    (cards / f"{name}.big.txt").write_text(big)
    out = cards / f"{name}.mp4"
    text = (
        f"drawtext=fontfile='{font}':expansion=none:textfile=cards/{name}.{{part}}.txt"
        ":x=(w-text_w)/2:fontcolor={color}:fontsize={px}:y={y}"
    )
    fade = CARD_SECONDS - 0.3
    ffmpeg(
        "-f",
        "lavfi",
        "-i",
        f"color=c={CARD_BG}:s={size}:r={FPS}:d={CARD_SECONDS}",
        "-vf",
        ",".join(
            [
                text.format(part="small", color=CARD_DIM, px=30, y="h/2-70"),
                text.format(part="big", color=CARD_FG, px=46, y="h/2"),
                "fade=t=in:st=0:d=0.3",
                f"fade=t=out:st={fade}:d=0.3",
                "format=yuv420p",
            ]
        ),
        "-c:v",
        "libx264",
        "-crf",
        "18",
        str(out.relative_to(OUT)),
    )
    return out


def join(clips: list[Clip]) -> None:
    """The intro card, then a title card and the clip for each clip."""
    first = clips[0].out("mp4")
    size = f"{probe(first, 'stream=width')}x{probe(first, 'stream=height')}"
    parts = [card("intro", INTRO[0], INTRO[1], size)]
    for clip in clips:
        parts.append(card(clip.name, "zellij-cockpit", clip.title, size))
        parts.append(clip.out("mp4"))
    inputs = []
    for p in parts:
        inputs += ["-i", str(p)]
    # The same frame rate, size and pixel format for every part.
    filters = [
        f"[{i}:v]fps={FPS},scale={size.replace('x', ':')},setsar=1,format=yuv420p[v{i}]"
        for i in range(len(parts))
    ]
    chain = "".join(f"[v{i}]" for i in range(len(parts)))
    filters.append(f"{chain}concat=n={len(parts)}:v=1:a=0[out]")
    mp4 = VIDEO.with_suffix(".mp4")
    ffmpeg(
        *inputs,
        "-filter_complex",
        ";".join(filters),
        "-map",
        "[out]",
        "-c:v",
        "libx264",
        "-crf",
        "22",
        "-preset",
        "medium",
        "-movflags",
        "+faststart",
        str(mp4),
    )
    ffmpeg(
        "-i",
        str(mp4),
        "-c:v",
        "libvpx-vp9",
        "-crf",
        "36",
        "-b:v",
        "0",
        "-row-mt",
        "1",
        "-deadline",
        "good",
        "-cpu-used",
        "5",
        str(VIDEO.with_suffix(".webm")),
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
    join(clips)
    mp4 = VIDEO.with_suffix(".mp4")
    print(
        f"video: {mp4} ({seconds(mp4):.0f}s, {mp4.stat().st_size // 1024} KB)"
        f" and {VIDEO.with_suffix('.webm').name}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
