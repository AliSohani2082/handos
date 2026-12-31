#!/usr/bin/env python3
"""Film your hands while you follow an animated figure. handOs is tested with the takes.

Run this where the takes should be kept, and open the address it prints in a browser on the
computer with the camera. record.sh does both at once when these are two computers.

Every take goes through tools/testbench as soon as it arrives, and the page says what came of it.
"""

import argparse
import json
import os
import re
import secrets
import signal
import subprocess
import sys
import time
import webbrowser
from contextlib import suppress
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Lock, Thread

HERE = Path(__file__).resolve().parent
REPOSITORY = HERE.parent.parent
SCENARIOS = REPOSITORY / "scenarios"
BENCH = REPOSITORY / "tools/testbench/bench.py"
# What to begin with: something easy, then the most important one.
FIRST = ["pointer", "air_strings"]
PAGE = {".html": "text/html", ".css": "text/css", ".js": "text/javascript"}
FILMS = {"video/webm": ".webm", "video/mp4": ".mp4"}
RESULTS = {**PAGE, ".mp4": "video/mp4", ".log": "text/plain", ".json": "application/json", ".jsonl": "text/plain"}
LARGEST = 1_000_000_000  # bytes
PIECE = 1 << 20  # bytes of a film at a time
COOKIE = "handos-recorder"
# The page may load nothing from elsewhere, and nobody may frame it.
POLICY = "default-src 'self'; img-src data:; media-src 'self' blob:; frame-ancestors 'none'"


class Refused(Exception):
    def __init__(self, status: HTTPStatus, why: str):
        super().__init__(why)
        self.status = status


def scenes(takes: Path) -> list[dict]:
    """Every choreography, with its name and how often it was recorded."""
    files = sorted(SCENARIOS.glob("*.json"), key=lambda file: (FIRST + [file.stem]).index(file.stem))
    return [
        {**json.loads(file.read_text()), "name": file.stem, "takes": count(takes, file.stem)}
        for file in files
    ]


def count(takes: Path, scene: str) -> int:
    return len(list((takes / scene).glob("*.json")))


def result(takes: Path, scene: str) -> dict | None:
    """What the test bench found out with a take of this scene. Its rehearsals do not count."""
    with suppress(FileNotFoundError, json.JSONDecodeError):
        found = json.loads((takes / "results" / scene / "result.json").read_text())
        return found if found["take"] else None
    return None


def untested(takes: Path) -> list[str]:
    """The scenes whose last take was never tested, because the recorder ended first."""
    last = {scene["name"]: max((file.stem for file in (takes / scene["name"]).glob("*.json")), default=None)
            for scene in scenes(takes)}
    return [name for name, take in last.items() if take and (result(takes, name) or {}).get("take") != take]


def key(takes: Path) -> str:
    """Whoever has it may see the films: other accounts on this computer do not. It stays the same, so
    a page that is still open goes on after the recorder was started again."""
    file = takes / ".key"
    if not (file.exists() and file.read_text()):
        file.touch(mode=0o600)
        file.write_text(secrets.token_urlsafe(16))
    return file.read_text()


def described(header: str | None) -> dict:
    """What the page says about a take, checked."""
    try:
        about = json.loads(header or "")
        take = {
            "scene": str(about["scene"]),
            # The page's name for it: a take that is sent twice is kept once.
            "id": str(about["id"]),
            "speed": float(about["speed"]),
            # How far into the film the scene begins.
            "zero_ms": int(about["zero_ms"]),
            "width": int(about["width"]),
            "height": int(about["height"]),
        }
        take["film"] = FILMS[about["type"].split(";")[0]]
    except (ValueError, TypeError, KeyError, AttributeError) as error:
        raise Refused(HTTPStatus.BAD_REQUEST, f"X-Take is not as expected: {error!r}") from error
    if not re.fullmatch("[0-9a-f]{8}", take["id"]):
        raise Refused(HTTPStatus.BAD_REQUEST, f"{take['id']!r} is no name for a take")
    if not (SCENARIOS / f"{take['scene']}.json") in SCENARIOS.glob("*.json"):
        raise Refused(HTTPStatus.BAD_REQUEST, f"there is no scene {take['scene']!r}")
    return take


class Tests:
    """Runs the test bench for one scene after the other."""

    def __init__(self, takes: Path, command: list | None):
        self.takes = takes
        # `None`: takes are only kept.
        self.command = command
        self.lock = Lock()
        self.waiting = []
        self.running = None
        self.step = ""
        # Why the last test of a scene broke off.
        self.troubles = {}

    def add(self, scene: str):
        with self.lock:
            if self.command is None or scene in self.waiting:
                return
            self.waiting.append(scene)
            if self.running is None:
                self.running = self.waiting[0]
                Thread(target=self.work, daemon=True).start()

    def work(self):
        while True:
            with self.lock:
                self.running = self.waiting.pop(0) if self.waiting else None
                if self.running is None:
                    return
                self.step = "starting"
                self.troubles.pop(self.running, None)
            self.test(self.running)

    def test(self, scene: str):
        (self.takes / "results" / scene / "result.json").unlink(missing_ok=True)
        last = ""
        # In a session of its own it goes on to the end, even if the recorder does not.
        with subprocess.Popen([*self.command, scene, "--takes", self.takes], text=True, start_new_session=True,
                              stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as bench:
            for line in bench.stderr:
                print(f"         {line.rstrip()}", flush=True)
                last = line.strip() or last
                if line.startswith("   "):
                    self.step = last.removesuffix(" …")
        if result(self.takes, scene) is None:
            self.troubles[scene] = last or f"the test bench ended with {bench.returncode}"

    def state(self) -> dict:
        """What is going on, and what became of the last take of every scene."""
        report = self.takes / "results/index.html"
        found = {file.parent.name: result(self.takes, file.parent.name) for file in report.parent.glob("*/result.json")}
        faults = {scene: sum(len(run["faults"]) for run in each["runs"]) for scene, each in found.items() if each}
        with self.lock:
            return {"running": self.running, "step": self.step, "waiting": self.waiting[:],
                    "troubles": self.troubles.copy(), "faults": faults, "report": report.exists()}


class Recorder(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    takes: Path
    tests: Tests
    key: str

    def do_GET(self):
        if secrets.compare_digest(self.path.encode(), f"/?key={self.key}".encode()):
            welcome = {"Location": "/", "Set-Cookie": f"{COOKIE}={self.key}; Path=/; HttpOnly; SameSite=Strict"}
            self.head(HTTPStatus.SEE_OTHER, "text/plain", 0, welcome)
        elif self.path.startswith("/results/"):
            self.respond(self.show)
        else:
            self.respond(self.read)

    def do_POST(self):
        self.respond(self.keep)

    def respond(self, action):
        try:
            shown = [part.strip().encode() for part in self.headers.get("Cookie", "").split(";")]
            if not any(secrets.compare_digest(part, f"{COOKIE}={self.key}".encode()) for part in shown):
                raise Refused(HTTPStatus.FORBIDDEN, "open the address that the recorder prints; it ends with a key")
            answer = action()
            if answer is None:
                return
            kind, body = answer
            status = HTTPStatus.OK
        except Refused as refused:
            status, kind, body = refused.status, "application/json", as_json({"error": str(refused)})
            self.close_connection = True  # the rest of the request was not read
        except OSError as error:
            status = HTTPStatus.INTERNAL_SERVER_ERROR
            kind, body = "application/json", as_json({"error": str(error)})
            self.close_connection = True
        self.head(status, f"{kind}; charset=utf-8", len(body))
        self.wfile.write(body)

    def head(self, status: HTTPStatus, kind: str, size: int, more: dict | None = None):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(size))
        self.send_header("Content-Security-Policy", POLICY)
        self.send_header("Cache-Control", "no-store")
        for name, value in (more or {}).items():
            self.send_header(name, value)
        self.end_headers()

    def show(self) -> None:
        """A part of the report. Films come piece by piece, or one could not jump around in them."""
        folder = self.takes / "results"
        file = (folder / (self.path.split("?")[0].removeprefix("/results/") or "index.html")).resolve()
        if not (file.is_relative_to(folder.resolve()) and file.is_file() and file.suffix in RESULTS):
            raise Refused(HTTPStatus.NOT_FOUND, "there is no such result; was anything tested yet?")
        kind, size = RESULTS[file.suffix], file.stat().st_size
        if kind.startswith("text/"):
            kind += "; charset=utf-8"
        with file.open("rb") as part:
            wanted = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
            if not wanted:
                self.head(HTTPStatus.OK, kind, size, {"Accept-Ranges": "bytes"})
            else:
                first, last = int(wanted[1]), min(int(wanted[2] or size - 1), size - 1)
                if first > last:
                    raise Refused(HTTPStatus.REQUESTED_RANGE_NOT_SATISFIABLE, "the film is shorter")
                part.seek(first)
                size, whole = last - first + 1, size
                self.head(HTTPStatus.PARTIAL_CONTENT, kind, size, {"Content-Range": f"bytes {first}-{last}/{whole}"})
            while size and (piece := part.read(min(size, PIECE))):
                try:
                    size -= self.wfile.write(piece)
                except ConnectionError:  # the browser jumped to somewhere else
                    self.close_connection = True
                    return

    def read(self) -> tuple[str, bytes]:
        name = self.path.split("?")[0].removeprefix("/") or "index.html"
        if name == "scenes":
            return "application/json", as_json(scenes(self.takes))
        if name == "tests":
            return "application/json", as_json(self.tests.state())
        file = next((file for file in (HERE / "web").iterdir() if file.name == name), None)
        if file is None:
            raise Refused(HTTPStatus.NOT_FOUND, f"there is no {name}")
        return PAGE[file.suffix], file.read_bytes()

    def keep(self) -> tuple[str, bytes]:
        if self.path != "/takes":
            raise Refused(HTTPStatus.NOT_FOUND, "takes go to /takes")
        # Other pages cannot send this header without asking first, and nobody answers them.
        take = described(self.headers.get("X-Take"))
        size = int(self.headers.get("Content-Length") or 0)
        if not 0 < size <= LARGEST:
            raise Refused(HTTPStatus.REQUEST_ENTITY_TOO_LARGE, f"a film of {size} bytes")
        folder = self.takes / take["scene"]
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        name = f"{time.strftime('%Y%m%d-%H%M%S')}-{take.pop('id')}"
        film = folder / (name + take.pop("film"))
        part = film.with_suffix(".part")
        out = part.open("xb")
        try:
            with out:
                while size and (piece := self.rfile.read(min(size, PIECE))):
                    size -= out.write(piece)
            if size:
                raise Refused(HTTPStatus.BAD_REQUEST, "the connection broke")
            # It is here already if only the answer got lost.
            if not list(folder.glob(f"*-{name.rsplit('-', 1)[1]}.json")):
                part.rename(film)
                film.with_suffix(".json").write_text(json.dumps(take, indent=2) + "\n")
                print(f"{film.stat().st_size / 1e6:6.1f} MB  {film}", flush=True)
                self.tests.add(take["scene"])
        finally:
            part.unlink(missing_ok=True)
        return "application/json", as_json({"takes": count(self.takes, take["scene"])})

    def log_message(self, *_):
        pass


def as_json(value) -> bytes:
    return json.dumps(value).encode()


def serve(port: int, takes: Path, bench: list | None = None) -> ThreadingHTTPServer:
    """Only this computer can reach it, others through SSH. `bench` is the command that tests a scene."""
    takes.mkdir(mode=0o700, parents=True, exist_ok=True)
    bound = {"takes": takes, "tests": Tests(takes, bench), "key": key(takes)}
    server = ThreadingHTTPServer(("127.0.0.1", port), type("Bound", (Recorder,), bound))
    for part in takes.glob("*/*.part"):
        part.unlink()
    for scene in untested(takes):
        bound["tests"].add(scene)
    return server


def retire(port: int, takes: Path) -> bool:
    """Tells the recorder to end that is still there after its connection broke, if it is one."""
    with suppress(FileNotFoundError, ValueError, ProcessLookupError):
        pid = int((takes / f".port-{port}").read_text())
        if b"record.py" in Path(f"/proc/{pid}/cmdline").read_bytes():
            os.kill(pid, signal.SIGTERM)
            return True
    return False


def take_over(port: int, takes: Path, bench: list | None) -> ThreadingHTTPServer:
    try:
        return serve(port, takes, bench)
    except OSError:
        if not retire(port, takes):
            raise
    end = time.monotonic() + 5
    while True:
        try:
            return serve(port, takes, bench)
        except OSError:
            if time.monotonic() > end:
                raise
            time.sleep(0.1)


def taken_over(*_):
    raise SystemExit("Another recorder took over.")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--port", type=int, default=8765, help="(default: %(default)s)")
    parser.add_argument("--takes", type=Path, default=REPOSITORY / "recordings", metavar="FOLDER",
                        help="where to keep the films (default: %(default)s)")
    parser.add_argument("--no-browser", action="store_true", help="only print the address")
    parser.add_argument("--no-tests", action="store_true", help="only keep the films")
    args = parser.parse_args()
    takes = args.takes.resolve()
    bench = None if args.no_tests else [sys.executable, BENCH]
    try:
        server = take_over(args.port, takes, bench)
    except OSError as error:
        raise SystemExit(f"port {args.port}: {error.strerror}. Try another one: --port {args.port + 1}, "
                         f"or PORT={args.port + 1} in front of record.sh.") from error
    signal.signal(signal.SIGTERM, taken_over)
    (takes / f".port-{args.port}").write_text(str(os.getpid()))
    address = f"http://localhost:{args.port}/?key={key(takes)}"
    print(f"Open {address} on the computer with the camera. Ctrl+C ends the recorder.")
    print(f"Your films stay in {takes}")
    if bench:
        print("handOs is tested with each of them, and the page says what came of it.")
    sys.stdout.flush()
    if not args.no_browser:
        webbrowser.open(address)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        print()
    if server.RequestHandlerClass.tests.running:
        print("The test that is running goes on without the recorder. The others come when you start it again.")


if __name__ == "__main__":
    main()
