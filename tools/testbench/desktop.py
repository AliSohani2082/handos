"""Runs handOs on a desktop of its own and writes down what arrives there. For the container.

    desktop.py xfce|labwc WIDTHxHEIGHT SCENE-FILE (--trace FILE | --film FILE) OUT-FOLDER

The hands come from a trace or a choreography, or from the tracker that looks at a film in place of
a camera. OUT-FOLDER gets `events.jsonl`, `screen.mp4`, `handos.log` and `run.json`."""

import argparse
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import time
from contextlib import ExitStack, suppress
from pathlib import Path
from threading import Thread

BENCH = Path(__file__).resolve().parent
HOME = Path.home()
RUN = Path("/tmp/run")
TRACKER = BENCH.parent.parent / "trackers/mediapipe-py"
TOPICS = ["mode.changed", "script.log", "script.error", "process.started", "process.ended"]
SLOW = 90  # seconds that something may take to start on a busy machine
SETTLE = 1.5  # seconds after the last picture for what is still under way
LAG = 2.5  # seconds by which a recording may be behind when it is told to end


class Programs(ExitStack):
    """What runs beside each other. Whatever was started last ends first."""

    def __init__(self, logs: Path):
        super().__init__()
        self.logs = logs

    def start(self, name: str, *command, end=signal.SIGTERM, wait: float = 10, **options) -> subprocess.Popen:
        with (self.logs / f"{name}.log").open("w") as log:
            options = {"stdout": log, "stderr": subprocess.STDOUT, "stdin": subprocess.DEVNULL, **options}
            program = subprocess.Popen([str(part) for part in command], **options)
        self.callback(stop, program, end, wait)
        return program


def stop(program: subprocess.Popen, how=signal.SIGTERM, wait: float = 10) -> int:
    if program.poll() is None:
        program.send_signal(how)
        with suppress(subprocess.TimeoutExpired):
            program.wait(wait)
        if program.poll() is None:
            program.kill()
    return program.wait()


def until(what: str, done, seconds: float = SLOW):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if found := done():
            return found
        time.sleep(0.1)
    raise SystemExit(f"{what}: not after {seconds:.0f} s")


def says(*command) -> str:
    """What a program prints, or nothing if it fails."""
    done = subprocess.run(command, capture_output=True, text=True, check=False)
    return done.stdout if done.returncode == 0 else ""


def loudspeaker(programs: Programs):
    """A sound card that only the recording hears."""
    programs.start("pulseaudio", "pulseaudio", "-n", "--daemonize=no", "--exit-idle-time=-1",
                   "-L", "module-native-protocol-unix", "-L", "module-null-sink sink_name=handos")
    until("the sound server", lambda: "handos.monitor" in says("pactl", "list", "short", "sources"))
    (HOME / ".asoundrc").write_text("pcm.!default pulse\nctl.!default pulse\n")


def xfce(programs: Programs, width: int, height: int) -> list:
    """Starts XFCE on X11 and returns the command that films it."""
    os.environ.update(DISPLAY=":7", XDG_CURRENT_DESKTOP="XFCE", XDG_SESSION_TYPE="x11")
    settings = HOME / ".config/xfce4/xfconf/xfce-perchannel-xml/xfwm4.xml"
    settings.parent.mkdir(parents=True, exist_ok=True)
    # Without a graphics card there is nothing to wait for between two pictures.
    settings.write_text("""<?xml version="1.0" encoding="UTF-8"?>
<channel name="xfwm4" version="1.0">
  <property name="general" type="empty">
    <property name="vblank_mode" type="string" value="off"/>
    <property name="use_compositing" type="bool" value="true"/>
  </property>
</channel>
""")
    programs.start("xvfb", "Xvfb", ":7", "-screen", "0", f"{width}x{height}x24", "-nolisten", "tcp", "-noreset")
    until("the X server", lambda: says("xdpyinfo"))
    programs.start("xfce", "dbus-run-session", "--", "xfce4-session")
    until("the window manager", lambda: "window id" in says("xprop", "-root", "_NET_SUPPORTING_WM_CHECK"))
    until("the panel", lambda: says("xdotool", "search", "--onlyvisible", "--class", "xfce4-panel"))
    return ["ffmpeg", "-y", "-loglevel", "warning", "-f", "x11grab", "-framerate", "25",
            "-video_size", f"{width}x{height}", "-draw_mouse", "1", "-i", ":7",
            "-f", "pulse", "-i", "handos.monitor",
            "-c:v", "libx264", "-preset", "ultrafast", "-crf", "24", "-pix_fmt", "yuv420p", "-c:a", "aac"]


def labwc(programs: Programs, width: int, height: int) -> list:
    """Starts a Wayland desktop and returns the command that films it."""
    os.environ.update(
        WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER="pixman",
        XDG_CURRENT_DESKTOP="labwc:wlroots", XDG_SESSION_TYPE="wayland", GDK_BACKEND="wayland")
    programs.start("labwc", "dbus-run-session", "--", "labwc")
    display = until("the compositor", lambda: next(RUN.glob("wayland-?"), None))
    os.environ["WAYLAND_DISPLAY"] = display.name
    until("the screen", lambda: "HEADLESS-1" in says("wlr-randr"))
    subprocess.run(["wlr-randr", "--output", "HEADLESS-1", "--custom-mode", f"{width}x{height}@30"], check=True)
    # `-D`: otherwise it takes no picture while nothing changes, and then does not even end.
    return ["wf-recorder", "-y", "-D", "-r", "25", "-a", "handos.monitor",
            "-c", "libx264", "-p", "preset=ultrafast", "-p", "crf=24", "-x", "yuv420p", "-f"]


class Client:
    """Talks to the control socket and keeps what it announces."""

    def __init__(self, path: Path):
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.connect(str(path))
        self.lines = self.socket.makefile("rw", encoding="utf-8")
        self.events = []
        self.asked = 0
        self.answers = {}
        Thread(target=self.listen, daemon=True).start()

    def listen(self):
        with suppress(OSError, ValueError):
            for line in self.lines:
                message = json.loads(line)
                now = time.monotonic()
                if "method" in message:
                    self.events.append({**message["params"], "t": now, "what": message["method"]})
                else:
                    self.answers[message["id"]] = message
        self.answers = None  # nothing more will come

    def ask(self, method: str, **params) -> dict:
        self.asked += 1
        ask = {"jsonrpc": "2.0", "id": self.asked, "method": method, "params": params}
        try:
            self.lines.write(json.dumps(ask) + "\n")
            self.lines.flush()
        except OSError as error:
            raise SystemExit(f"handOs is gone: {error}") from error
        end = time.monotonic() + SLOW
        while time.monotonic() < end:
            if self.answers is None:
                raise SystemExit("handOs is gone; see handos.log")
            if answer := self.answers.pop(self.asked, None):
                if "error" in answer:
                    raise SystemExit(f"{method}: {answer['error']['message']}")
                return answer["result"]
            time.sleep(0.005)
        raise SystemExit(f"{method}: no answer after {SLOW} s")


def configure(scene: Path, film: Path | None):
    """The scene's script takes the place of the user's, and its answers that of real providers."""
    about = json.loads(scene.read_text())
    folder = HOME / ".config/handos"
    folder.mkdir(parents=True, exist_ok=True)
    names = sorted({method.split(".")[0] for method in about.get("answers", {})})
    settings = {"providers": {
        name: {"command": ["python3", str(BENCH / "answers.py"), str(scene), name]} for name in names
    }}
    if film:
        python = TRACKER / ".venv/bin/python"
        settings["tracker"] = {"command": [str(python), "-m", "handos_tracker_mp"], "camera": str(film)}
    (folder / "handos.yaml").write_text(json.dumps(settings))  # JSON is YAML, too
    if script := about.get("script"):
        shutil.copy(scene.parent / script, folder / "init.luau")


def handos(programs: Programs, trace: Path | None, log: Path) -> tuple[subprocess.Popen, list]:
    """Starts the daemon. The list grows with the notes it plays."""
    replay = ["--replay", str(trace)] if trace else []
    os.environ["HANDOS_LOG"] = "info,handos_services=debug"
    daemon = programs.start("daemon", "handos", "daemon", *replay, stdout=subprocess.DEVNULL,
                            stderr=subprocess.PIPE, text=True, end=signal.SIGINT)
    sounds = []

    def listen():
        with log.open("w") as out:
            for line in daemon.stderr:
                if found := re.search(r"\bnote pitch=([\d.]+)", line):
                    sounds.append({"t": time.monotonic(), "what": "sound", "pitch": float(found[1])})
                out.write(line)
                out.flush()

    Thread(target=listen, daemon=True).start()
    return daemon, sounds


def began(client: Client) -> float | None:
    """When the first picture was due, on this computer's clock."""
    before = time.monotonic()
    tracker = client.ask("status")["tracker"]
    now = (before + time.monotonic()) / 2
    if (replayed := tracker["replayed_s"]) is not None:
        return now - replayed
    # Close enough: what the tracker found in the film's first pictures has arrived.
    return now if tracker["state"] == "running" and tracker["frames"] else None


def seconds(film: Path) -> float:
    return float(says("ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(film)))


def lines(file: Path) -> list[dict]:
    return [json.loads(line) for line in file.read_text().splitlines()]


def clapped(film: Path) -> float:
    """Where in the film the test window stopped being black."""
    look = ["-vf", "scale=320:-2,blackdetect=d=0.1:pic_th=0.8", "-an", "-f", "null", "-"]
    done = subprocess.run(["ffmpeg", "-nostdin", "-t", "60", "-i", str(film), *look],
                          capture_output=True, text=True, check=False)
    if found := re.search(r"black_end:([\d.]+)", done.stderr):
        return float(found[1])
    print("the clap is not in the film, which may be a little off", file=sys.stderr)
    return 0.0


def perform(args, programs: Programs) -> dict:
    out = args.out
    loudspeaker(programs)
    record = {"xfce": xfce, "labwc": labwc}[args.desktop](programs, *args.size)
    notes = out / "witness.jsonl"
    fullscreen = ["--fullscreen"] if args.desktop == "labwc" else []
    witness = programs.start("witness", "python3", BENCH / "witness.py", notes, *args.size, *fullscreen)
    until("the test window", lambda: notes.exists() and notes.read_text())
    time.sleep(2)  # for the desktop to become quiet
    configure(args.scene, args.film)

    film = out / "screen.mp4"
    camera = programs.start("screen", *record, film, end=signal.SIGINT)
    until("the recording", lambda: film.exists() and film.stat().st_size)
    witness.send_signal(signal.SIGUSR1)
    clap = until("the clap", lambda: [note["t"] for note in lines(notes) if note["what"] == "clap"])[0]
    daemon, sounds = handos(programs, args.trace, out / "handos.log")
    control = RUN / "handos/control.sock"
    until("handOs", lambda: control.exists() or daemon.poll() is not None)
    client = Client(control)
    client.ask("subscribe", topics=TOPICS)
    start = until("the first picture", lambda: began(client))
    if args.trace:
        until("the end", lambda: client.ask("status")["tracker"]["state"] == "replay-done", 600)
    else:
        time.sleep(seconds(args.film))
    time.sleep(SETTLE)
    status = client.ask("status")
    heard = [*client.events]
    code = stop(daemon, signal.SIGINT, 15)
    time.sleep(LAG)
    stop(camera, signal.SIGINT, 60)

    events = [event for event in heard + sounds + lines(notes) if event["what"] not in ("ready", "clap")]
    events = [{**event, "t": round(event["t"] - start, 3)} for event in events]
    events.sort(key=lambda event: event["t"])
    with (out / "events.jsonl").open("w") as listed:
        listed.writelines(json.dumps(event, ensure_ascii=False) + "\n" for event in events)
    notes.unlink()
    return {
        "exit": code,
        "mode": status["mode"],
        "tracker": status["tracker"],
        "outputs": status["outputs"],
        # Where in the recording the first picture was due.
        "start_s": round(start - clap + clapped(film), 2),
    }


def size(text: str) -> tuple[int, int]:
    width, height = text.split("x")
    return int(width), int(height)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("desktop", choices=["xfce", "labwc"])
    parser.add_argument("size", type=size)
    parser.add_argument("scene", type=Path)
    hands = parser.add_mutually_exclusive_group(required=True)
    hands.add_argument("--trace", type=Path)
    hands.add_argument("--film", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    os.umask(0)  # somebody else tidies up what is left here
    RUN.mkdir(mode=0o700, exist_ok=True)
    os.environ["XDG_RUNTIME_DIR"] = str(RUN)
    logs = args.out / "logs"
    logs.mkdir(exist_ok=True)
    with Programs(logs) as programs:
        run = perform(args, programs)
    (args.out / "run.json").write_text(json.dumps(run, indent=2) + "\n")
    sys.exit(0)


main()
