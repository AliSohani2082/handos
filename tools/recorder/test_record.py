"""python3 -m unittest discover tools/recorder"""

import http.client
import json
import os
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

import record

TAKE = {"scene": "pointer", "id": "0123abcd", "speed": 0.6, "zero_ms": 3010, "width": 640, "height": 480,
        "type": "video/webm;codecs=vp8"}


# Stands in for the test bench: told the scene and the folder, it writes down what went wrong.
BENCH = """
import json, pathlib, sys, time
scene, takes = sys.argv[1], pathlib.Path(sys.argv[3])
print(f"{scene}:", file=sys.stderr)
print("   the tracker looks for hands …", file=sys.stderr, flush=True)
while scene == "things" and not (takes / "go").exists():
    time.sleep(0.01)
if scene == "leaving":
    sys.exit("docker: no space")
out = takes / "results" / scene
out.mkdir(parents=True, exist_ok=True)
runs = [{"faults": []}, {"faults": ["missing: click"] if scene == "things" else []}]
take = max(file.stem for file in (takes / scene).glob("*.json"))
(out / "result.json").write_text(json.dumps({"take": take, "runs": runs}))
(out / "xfce.mp4").write_bytes(bytes(range(100)))
(out.parent / "index.html").write_text("the report")
"""


class Served(unittest.TestCase):
    """The recorder with an empty folder."""

    bench = None

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.takes = Path(folder.name) / "recordings"
        self.serve()

    def serve(self):
        self.server = record.serve(0, self.takes, self.bench)
        self.addCleanup(self.server.server_close)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.shutdown)

    def ask(self, method, path, body=None, **headers):
        connection = http.client.HTTPConnection("127.0.0.1", self.server.server_port)
        self.addCleanup(connection.close)
        headers = {"Cookie": f"other=1; {record.COOKIE}={record.key(self.takes)}", **headers}
        connection.request(method, path, body, {name.replace("_", "-"): value for name, value in headers.items()})
        answer = connection.getresponse()
        self.headers = answer.headers
        return answer.status, answer.read()

    def send(self, body=b"film", **about):
        return self.ask("POST", "/takes", body, X_Take=json.dumps({**TAKE, **about}))


class Requests(Served):
    def test_the_page_and_its_parts_are_served(self):
        status, page = self.ask("GET", "/")
        self.assertEqual(status, 200)
        for part in ("app.js", "style.css"):
            self.assertIn(f'"{part}"'.encode(), page)
            self.assertEqual(self.ask("GET", f"/{part}")[0], 200)

    def test_nothing_else_is(self):
        for path in ("/../record.py", "/record.py", "/web", "/%2e%2e/record.py", "/etc/passwd"):
            self.assertEqual(self.ask("GET", path)[0], 404, path)

    def test_a_take_is_kept_with_what_the_tests_need(self):
        status, answer = self.send(b"the film")
        self.assertEqual((status, json.loads(answer)), (200, {"takes": 1}))
        [film] = self.takes.glob("pointer/*-0123abcd.webm")
        self.assertEqual(film.read_bytes(), b"the film")
        kept = json.loads(film.with_suffix(".json").read_text())
        self.assertEqual(kept, {"scene": "pointer", "speed": 0.6, "zero_ms": 3010, "width": 640, "height": 480})
        listed = {scene["name"]: scene["takes"] for scene in json.loads(self.ask("GET", "/scenes")[1])}
        self.assertEqual(listed["pointer"], 1)
        self.assertEqual(listed["air_strings"], 0)

    def test_a_take_that_is_sent_again_is_kept_once_and_two_at_a_time_both(self):
        self.assertEqual(json.loads(self.send(b"one")[1]), {"takes": 1})
        self.assertEqual(json.loads(self.send(b"one")[1]), {"takes": 1})
        self.assertEqual(json.loads(self.send(b"two", id="4567cdef")[1]), {"takes": 2})
        films = sorted(film.read_bytes() for film in self.takes.glob("pointer/*.webm"))
        self.assertEqual(films, [b"one", b"two"])
        self.assertEqual(list(self.takes.glob("pointer/*.part")), [])

    def test_only_who_has_the_key_gets_in(self):
        key = record.key(self.takes)
        for cookie in ("", f"{record.COOKIE}=", f"{record.COOKIE}={key}x", f"other={key}"):
            for path in ("/", "/scenes", "/results/"):
                self.assertEqual(self.ask("GET", path, Cookie=cookie)[0], 403, (cookie, path))
            self.assertEqual(self.ask("POST", "/takes", b"film", X_Take=json.dumps(TAKE), Cookie=cookie)[0], 403)
        self.assertEqual(self.ask("GET", f"/?key={key}x", Cookie="")[0], 403)
        self.assertEqual(self.ask("GET", f"/?key={key}", Cookie="")[0], 303)
        self.assertEqual(self.headers["Location"], "/")
        cookie, _, how = self.headers["Set-Cookie"].partition(";")
        self.assertEqual(how, " Path=/; HttpOnly; SameSite=Strict")
        self.assertEqual(self.ask("GET", "/", Cookie=cookie)[0], 200)
        self.assertEqual((self.takes / ".key").stat().st_mode & 0o777, 0o600)

    def test_what_another_page_can_send_is_refused(self):
        self.assertEqual(self.ask("POST", "/takes", b"film", Content_Type="text/plain")[0], 400)
        self.assertEqual(self.ask("OPTIONS", "/takes")[0], 501)

    def test_what_was_cut_off_is_gone_the_next_time(self):
        (self.takes / "pointer").mkdir()
        (self.takes / "pointer/20270101-000000-0123abcd.part").touch()
        self.serve()
        self.assertEqual(list((self.takes / "pointer").iterdir()), [])

    def test_odd_takes_are_refused(self):
        for odd in ({"scene": "../../etc"}, {"scene": "nothing"}, {"speed": "fast"}, {"type": "text/html"},
                    {"zero_ms": None}, {"id": "../0123"}, {"id": "*"}):
            self.assertEqual(self.send(**odd)[0], 400, odd)
        self.assertEqual(self.send(b"")[0], 413)
        self.assertEqual([file.name for file in self.takes.iterdir()], [".key"])

    def test_without_a_bench_takes_are_only_kept(self):
        self.send()
        nothing = {"running": None, "step": "", "waiting": [], "troubles": {}, "faults": {}, "report": False}
        self.assertEqual(json.loads(self.ask("GET", "/tests")[1]), nothing)
        self.assertEqual(self.ask("GET", "/results/")[0], 404)


class Tested(Served):
    bench = [sys.executable, "-c", BENCH]

    def state(self):
        return json.loads(self.ask("GET", "/tests")[1])

    def until(self, done):
        end = time.monotonic() + 30
        while not done(state := self.state()):
            self.assertLess(time.monotonic(), end, state)
            time.sleep(0.02)
        return state

    def test_takes_are_tested_one_after_the_other(self):
        for scene in ("things", "pointer", "pointer"):
            self.assertEqual(self.send(scene=scene)[0], 200)
        state = self.until(lambda state: state["step"] == "the tracker looks for hands")
        self.assertEqual((state["running"], state["waiting"], state["faults"]), ("things", ["pointer"], {}))
        (self.takes / "go").touch()
        state = self.until(lambda state: not state["running"])
        self.assertEqual((state["faults"], state["troubles"]), ({"things": 1, "pointer": 0}, {}))

    def test_a_bench_that_breaks_off_says_why_and_the_old_result_is_gone(self):
        old = self.takes / "results/leaving/result.json"
        old.parent.mkdir(parents=True)
        old.write_text('{"take": "20260101-000000", "runs": []}')
        self.send(scene="leaving")
        self.send(scene="pointer")
        state = self.until(lambda state: not state["running"] and state["troubles"])
        self.assertEqual((state["faults"], state["troubles"]), ({"pointer": 0}, {"leaving": "docker: no space"}))

    def test_a_rehearsal_is_no_test_of_a_take(self):
        rehearsed = self.takes / "results/gestures/result.json"
        rehearsed.parent.mkdir(parents=True)
        rehearsed.write_text('{"take": null, "runs": [{"faults": ["missing: click"]}]}')
        (rehearsed.parent.parent / "index.html").touch()
        state = self.state()
        self.assertEqual((state["faults"], state["report"]), ({}, True))

    def test_what_was_not_tested_is_tested_the_next_time(self):
        self.send()
        self.until(lambda state: state["faults"])
        before = (self.takes / "results/pointer/result.json").stat().st_mtime_ns
        for name in ("20260101-000000-0123abcd", "20270101-000000-0123abcd"):
            (self.takes / "things").mkdir(exist_ok=True)
            (self.takes / f"things/{name}.json").touch()
        (self.takes / "go").touch()
        self.serve()
        state = self.until(lambda state: not state["running"])
        self.assertEqual(state["faults"], {"pointer": 0, "things": 1})
        self.assertEqual((self.takes / "results/pointer/result.json").stat().st_mtime_ns, before)

    def test_the_report_is_served_in_pieces(self):
        self.send()
        self.until(lambda state: state["faults"])
        self.assertEqual(self.ask("GET", "/results/"), (200, b"the report"))
        film = "/results/pointer/xfce.mp4"
        self.assertEqual(self.ask("GET", film), (200, bytes(range(100))))
        self.assertEqual(self.ask("GET", film, Range="bytes=10-19"), (206, bytes(range(10, 20))))
        self.assertEqual(self.headers["Content-Range"], "bytes 10-19/100")
        self.assertEqual(self.ask("GET", film, Range="bytes=90-"), (206, bytes(range(90, 100))))
        self.assertEqual(self.ask("GET", film, Range="bytes=200-")[0], 416)

    def test_only_the_report_is_served(self):
        self.send()
        self.until(lambda state: state["faults"])
        (self.takes / "secret.json").write_text("{}")
        for path in ("/results/../secret.json", "/results/%2e%2e/secret.json", "/results/pointer", "/results//etc/passwd"):
            self.assertEqual(self.ask("GET", path)[0], 404, path)


class Programs(unittest.TestCase):
    """The recorder as a program of its own, and the script that starts it from another computer."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)
        with socket.socket() as free:
            free.bind(("127.0.0.1", 0))
            self.port = free.getsockname()[1]

    def start(self, *command, **more):
        program = subprocess.Popen([str(part) for part in command], text=True, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True,
                                   env={**os.environ, "HOME": str(self.home), **more})
        self.addCleanup(program.communicate)
        self.addCleanup(program.kill)
        return program

    def record(self):
        return self.start(sys.executable, record.HERE / "record.py", "--no-browser", "--no-tests",
                          "--port", self.port, "--takes", self.home / "takes")

    def test_a_new_recorder_takes_over_from_one_that_nobody_reaches(self):
        old = self.record()
        address = old.stdout.readline()
        self.assertIn(f"http://localhost:{self.port}/?key=", address)
        new = self.record()
        self.assertEqual(new.stdout.readline(), address, "an open page goes on")
        self.assertIn("Another recorder took over", old.communicate(timeout=10)[1])
        new.send_signal(signal.SIGINT)
        self.assertEqual(new.wait(10), 0)

    def test_a_port_that_something_else_has_is_left_alone(self):
        with socket.create_server(("127.0.0.1", self.port)):
            said = self.record().communicate(timeout=10)[1]
        self.assertIn(f"PORT={self.port + 1}", said)

    def script(self, ssh: str):
        """record.sh on a computer with little on it, where ssh does this."""
        programs = self.home / "bin"
        programs.mkdir()
        (self.home / "here").mkdir()
        # The server is this computer, where handOs lies in the home folder.
        (self.home / "handos").symlink_to(record.REPOSITORY)
        for name, does in {
            "ssh": ssh,
            "xdg-open": 'printf %s "$1" > "$HOME/opened.new"; mv "$HOME/opened.new" "$HOME/opened"',
        }.items():
            (programs / name).write_text(f"#!/bin/bash\n{does}\n")
            (programs / name).chmod(0o755)
        for name in ("bash", "python3", "mv"):
            found = subprocess.run(["which", name], capture_output=True, text=True, check=True).stdout.strip()
            (programs / name).symlink_to(found)
        return self.start(record.HERE / "record.sh", "me@server", self.home / "handos",
                          PATH=str(programs), PORT=str(self.port))

    def test_the_script_opens_the_page_from_a_computer_with_little_on_it(self):
        script = self.script('printf "%s\\n" "$@" > "$HOME/asked"; cd "$HOME"; '
                             'eval "${@: -1} --no-tests --takes $HOME/takes"')
        end = time.monotonic() + 20
        while not (opened := self.home / "opened").exists():
            self.assertLess(time.monotonic(), end, "no page was opened")
            time.sleep(0.02)
        self.assertRegex(opened.read_text(), rf"^http://localhost:{self.port}/\?key=[\w-]+$")
        asked = (self.home / "asked").read_text()
        self.assertIn(f"127.0.0.1:{self.port}:127.0.0.1:{self.port}\nme@server\nexec python3 handos/tools", asked)
        # What Ctrl+C becomes, which ssh passes on.
        os.kill(int((self.home / f"takes/.port-{self.port}").read_text()), signal.SIGINT)
        out, err = script.communicate(timeout=10)
        self.assertIn("Open http://localhost", out)
        self.assertEqual((script.returncode, err), (0, ""))

    def test_the_script_says_what_to_do_when_the_connection_broke(self):
        script = self.script("echo Open http://localhost:1/?key=x on the computer; exit 255")
        err = script.communicate(timeout=10)[1]
        self.assertIn("The connection broke. Start this again", err)
        self.assertEqual(script.returncode, 255)

    def test_the_script_leaves_it_to_ssh_to_say_why_there_was_no_connection(self):
        script = self.script("echo Permission denied >&2; exit 255")
        self.assertEqual(script.communicate(timeout=10), ("", "Permission denied\n"))
        self.assertEqual(script.returncode, 1)

    def test_the_script_names_another_port_if_this_one_is_taken(self):
        with socket.create_server(("127.0.0.1", self.port)):
            script = self.script("echo asked")
            out, err = script.communicate(timeout=10)
        self.assertIn(f"PORT={self.port + 1}", err)
        self.assertEqual((script.returncode, out), (1, ""))


if __name__ == "__main__":
    unittest.main()
