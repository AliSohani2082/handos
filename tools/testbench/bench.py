#!/usr/bin/env python3
"""Plays your recordings to handOs and shows what it makes of them.

A take from tools/recorder goes the whole way: the tracker finds the hands in the film, handOs runs
the scene's script on XFCE and on a Wayland desktop, each in a container, and a window there writes
down which clicks and keys arrive. The report puts that beside what the scene should do.

It needs cargo, ffmpeg and Docker; without Docker there is only a run without a desktop."""

import argparse
import fcntl
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager, suppress
from pathlib import Path

import acts
import report

BENCH = Path(__file__).resolve().parent
REPOSITORY = BENCH.parent.parent
PYTHON_TRACKER = REPOSITORY / "trackers/mediapipe-py/.venv/bin/handos-tracker-mp"
SCENARIOS = REPOSITORY / "scenarios"
IMAGE = "handos-testbench"
DESKTOPS = {"xfce": "XFCE (X11)", "labwc": "labwc (Wayland)"}
FILMS = (".webm", ".mp4")
# Who may complain in the log of handOs: scripts are heard through the control socket, and the
# container has no graphics card.
EXPECTED = ("script", "handos_platform_wayland::vulkan")


class Broken(Exception):
    """A step failed, and what it said."""


def run(*command, **options) -> str:
    try:
        done = subprocess.run([str(part) for part in command], text=True, check=False, capture_output=True, **options)
    except FileNotFoundError as error:
        raise Broken(f"this needs {command[0]}, which is not installed") from error
    if done.returncode:
        words = (done.stderr.strip() or done.stdout.strip()).splitlines()
        raise Broken(f"{Path(str(command[0])).name}: " + "\n".join(words[-6:]))
    return done.stdout


def newest(folder: Path) -> Path | None:
    """The film of the last take."""
    takes = [film for about in folder.glob("*.json") for film in map(about.with_suffix, FILMS) if film.exists()]
    return max(takes, key=lambda film: film.stem, default=None)


def find_hands(film: Path, tracker: Path) -> tuple[Path, dict]:
    """The hands in a film, as a trace beside it, and how many pictures have some. Done once."""
    trace, about = film.with_suffix(".htrace"), film.with_suffix(".hands")
    known = json.loads(about.read_text()) if about.exists() else {}
    sources = [film, tracker]
    if tracker.resolve() == PYTHON_TRACKER.resolve():
        sources.extend((PYTHON_TRACKER.parents[2] / "src").rglob("*.py"))
    changed = max(file.stat().st_mtime_ns for file in sources)
    if not trace.is_file() or known.get("tracker") != str(tracker) or about.stat().st_mtime_ns < changed:
        said = run(tracker, "--film", film, "--trace", trace)
        known = {"tracker": str(tracker), **json.loads(said.splitlines()[-1])}
        about.write_text(json.dumps(known))
    return trace, known


def complaints(log: Path) -> list[str]:
    """What went wrong inside handOs, whatever became of the scene."""
    lines = log.read_text().splitlines() if log.exists() else []
    found = [re.match(r"\S+ +(?:WARN|ERROR) ([\w:]+): (.*)", line) for line in lines]
    return [f"handOs: {line[2]}" for line in found if line and line[1] not in EXPECTED]


@contextmanager
def alone(results: Path):
    """Two tests at a time would take each other's time."""
    results.mkdir(parents=True, exist_ok=True)
    with (results / ".lock").open("w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            say("   waiting for another test …")
            fcntl.flock(lock, fcntl.LOCK_EX)
        yield


class Bench:
    def __init__(self, args):
        self.handos = args.handos.absolute()
        self.tracker = args.tracker.absolute()
        self.size = args.size
        self.desktops = args.desktops
        self.live = args.live
        self.results = args.takes / "results"

    def test(self, scene: Path, film: Path | None) -> dict:
        """Runs one scene everywhere. Without a film the choreography stands in for the hands."""
        about = json.loads(scene.read_text())
        out = self.results / scene.stem
        shutil.rmtree(out, ignore_errors=True)
        out.mkdir(parents=True)
        result = {
            "scene": scene.stem, "title": about["title"], "about": about["about"],
            "take": film.stem if film else None, "when": time.strftime("%Y-%m-%d %H:%M"), "runs": [],
        }
        trace = scene
        if film:
            say("   the tracker looks for hands …")
            try:
                trace, result["hands"] = find_hands(film, self.tracker)
            except Broken as error:
                result["runs"].append({"name": "tracker", "title": "The tracker", "pairs": [], "faults": [str(error)]})
        if not result["runs"]:
            say("   a run without a desktop …")
            verdict, model = self.judge("offline", "No desktop", about, lambda: self.offline(scene, trace, film, out))
            result["runs"].append(verdict)
            for desktop in self.desktops:
                say(f"   {DESKTOPS[desktop]} …")
                verdict, _ = self.judge(desktop, DESKTOPS[desktop], about,
                                        lambda name=desktop: self.on(name, scene, trace, film, out), model)
                result["runs"].append(verdict)
        (out / "result.json").write_text(json.dumps(result, indent=1, ensure_ascii=False))
        return result

    def judge(self, name: str, title: str, about: dict, run, model: list | None = None) -> tuple[dict, list | None]:
        """What came of a run beside what should, and the pairs that make it a model for others."""
        verdict = {"name": name, "title": title}
        try:
            events, more = run()
        except Broken as error:
            return {**verdict, "pairs": [], "faults": [str(error)]}, None
        pairs = acts.compare(about["expect"], acts.acts(events))
        misplaced = acts.misplaced(pairs, model) if model else []
        return {
            **verdict, **more,
            "faults": acts.faults(pairs) + misplaced + more.get("faults", []),
            "pairs": [
                {"wanted": wanted, "t": act and act.t, "act": act and act.words, "counts": act is not None and act.counts}
                for wanted, act in pairs
            ],
        }, pairs

    def offline(self, scene: Path, trace: Path, film: Path | None, out: Path) -> tuple[list, dict]:
        events, video = out / "offline.jsonl", out / "offline.mp4"
        render = [self.handos, "--config", os.devnull, "trace", "render", trace, "--scene", scene]
        run(*render, "--events", events)
        # The picture of the camera needs its own frame for the hands to fit on it.
        looks = ["--camera", film, "--size", "960x720"] if film else ["--captions", "--size", "1280x720"]
        run(*render, "--out", video, "--fps", "30", *looks)
        return acts.read(events), {"video": video.name}

    def on(self, desktop: str, scene: Path, trace: Path, film: Path | None, out: Path) -> tuple[list, dict]:
        with tempfile.TemporaryDirectory(prefix="handos-bench-") as private:
            # The takes are private: only the container, where somebody else runs the desktop, gets
            # to what is inside.
            work = Path(private) / "work"
            work.mkdir()
            work.chmod(0o755)
            there = work / "out"
            there.mkdir()
            there.chmod(0o777)
            hands = ["--trace", trace]
            if film:
                hands = ["--film", film] if self.live else hands
                hands[1] = Path(shutil.copy(hands[1], work))
                hands[1].chmod(0o644)
            try:
                run("docker", "run", "--rm", "--init", "--name", f"{IMAGE}-{os.getpid()}",
                    "--network", "none", "--shm-size", "512m", "--security-opt", "label=disable",
                    *self.mounts(work), IMAGE,
                    "python3", BENCH / "desktop.py", desktop, self.size, scene, *hands, there)
                about = json.loads((there / "run.json").read_text())
                events = acts.read(there / "events.jsonl")
                video = out / f"{desktop}.mp4"
                compose(there / "screen.mp4", about["start_s"], film, video)
            finally:
                # Copied, because they belong to whoever runs the desktop.
                for name in ("events.jsonl", "handos.log", "run.json"):
                    if (there / name).exists():
                        shutil.copyfile(there / name, out / f"{desktop}-{name}")
                if (there / "logs").exists():
                    shutil.copytree(there / "logs", out / f"{desktop}-logs", copy_function=shutil.copyfile)
        log = out / f"{desktop}-handos.log"
        faults = complaints(log) + ([] if about["exit"] == 0 else [f"handOs ended with {about['exit']}"])
        return events, {"video": video.name, "log": log.name, "faults": faults}

    def mounts(self, work: Path) -> list:
        """Everything under test, at the place where it is here."""
        places = {REPOSITORY: REPOSITORY, work: work, self.handos: "/usr/local/bin/handos"}
        if self.live:
            data = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
            places |= {self.tracker: "/usr/local/bin/handos-tracker",
                       data / "handos/models": "/home/hand/.local/share/handos/models"}
            if self.tracker.resolve() == PYTHON_TRACKER.resolve():
                # The launcher's shebang points into the repo, but uv's interpreter lives outside it.
                python = PYTHON_TRACKER.with_name("python")
                if python.is_symlink():
                    runtime = (python.parent / python.readlink()).parents[1]
                    if runtime not in (Path("/"), Path("/usr"), Path("/usr/local")):
                        places[runtime] = runtime
        mounts = [f"{here.resolve()}:{there}:{'rw' if here == work else 'ro'}" for here, there in places.items()]
        return [part for mount in mounts for part in ("-v", mount)]


def compose(screen: Path, start: float, film: Path | None, out: Path):
    """The desktop from the first picture on, and in its corner the camera's film as in a mirror."""
    if film:
        inputs = ["-ss", max(start, 0), "-i", screen, "-i", film]
        corner = ("[0:v]scale=1280:-2[desktop];[1:v]hflip,scale=300:-2,pad=iw+4:ih+4:2:2:white[camera];"
                  "[desktop][camera]overlay=16:H-h-16:eof_action=pass[v]")
        chosen = ["-filter_complex", corner, "-map", "[v]", "-map", "0:a?"]
    else:
        inputs, chosen = ["-ss", max(start, 0), "-i", screen], ["-vf", "scale=1280:-2"]
    run("ffmpeg", "-y", "-loglevel", "error", *inputs, *chosen, "-c:v", "libx264", "-preset", "veryfast",
        "-crf", "24", "-pix_fmt", "yuv420p", "-c:a", "aac", "-movflags", "+faststart", out)


def say(what: str):
    with suppress(BrokenPipeError):  # the recorder ended, but its test goes on
        print(what, file=sys.stderr, flush=True)


def summary(result: dict) -> str:
    runs = [f"{run['title']}: {'; '.join(run['faults']) or 'as expected'}" for run in result["runs"]]
    return "\n".join([f"{result['title']} ({result['take'] or 'rehearsal'})", *(f"   {run}" for run in runs)])


def main():
    scenes = {file.stem: file for file in sorted(SCENARIOS.glob("*.json"))}
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("scene", nargs="*", metavar="SCENE",
                        help=f"one of {', '.join(scenes)} (default: all that were recorded)")
    parser.add_argument("--rehearse", action="store_true", help="use the choreographies instead of your recordings")
    parser.add_argument("--live", action="store_true",
                        help="the tracker looks at the film while handOs runs, as at a camera; needs a fast computer "
                             "or a small --size")
    parser.add_argument("--desktop", choices=[*DESKTOPS, "none"], help="only this one (default: both)")
    parser.add_argument("--size", default="1920x1080", help="of the screen (default: %(default)s)")
    parser.add_argument("--takes", type=Path, default=REPOSITORY / "recordings", metavar="FOLDER",
                        help="where the recorder keeps the films (default: %(default)s)")
    parser.add_argument("--handos", type=Path, metavar="PROGRAM", help="test this one instead of building it")
    parser.add_argument("--tracker", type=Path, metavar="PROGRAM",
                        help="find the hands with this one instead of building it")
    args = parser.parse_args()
    if unknown := set(args.scene) - set(scenes):
        parser.error(f"there is no scene {', '.join(sorted(unknown))}, only {', '.join(scenes)}")
    if gone := [program for program in (args.handos, args.tracker) if program and not program.is_file()]:
        parser.error(f"there is no program {gone[0]}")
    args.takes = args.takes.resolve()
    # Where the installer puts cargo. A shell that is not a login shell looks elsewhere.
    os.environ["PATH"] += f":{Path.home() / '.cargo/bin'}"
    if not args.desktop and not shutil.which("docker"):
        say("There is no Docker, so no desktop is tested.")
        args.desktop = "none"
    args.desktops = [name for name in DESKTOPS if args.desktop in (name, None)]

    films = {} if args.rehearse else {name: film for name in scenes if (film := newest(args.takes / name))}
    chosen = args.scene or (list(scenes) if args.rehearse else list(films))
    if missing := [name for name in chosen if not args.rehearse and name not in films]:
        raise SystemExit(f"nobody has recorded {', '.join(missing)} yet; try --rehearse")
    if not chosen:
        raise SystemExit("there are no recordings yet: make some with tools/recorder, or try --rehearse")
    try:
        programs = {"handos": args.handos, "handos-tracker": args.tracker}
        if missing := [f"--package={name}" for name, given in programs.items() if not given]:
            say("Building handOs …")
            run("cargo", "build", "--release", *missing, cwd=REPOSITORY)
        args.handos = args.handos or REPOSITORY / "target/release/handos"
        args.tracker = args.tracker or REPOSITORY / "target/release/handos-tracker"
        if args.desktops:
            say("Building the desktops …")
            run("docker", "build", "-q", "-t", IMAGE, BENCH)
    except Broken as error:
        raise SystemExit(str(error)) from error
    bench = Bench(args)
    fine = True
    args.takes.mkdir(mode=0o700, parents=True, exist_ok=True)
    with alone(bench.results):
        for name in chosen:
            say(f"{name}:")
            result = bench.test(scenes[name], films.get(name))
            print(summary(result), flush=True)
            fine &= not any(run["faults"] for run in result["runs"])
        print(f"Report: {report.write(bench.results)}")
    sys.exit(not fine)


if __name__ == "__main__":
    main()
