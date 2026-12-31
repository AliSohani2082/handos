"""Drives the provider as the daemon does, with a stand-in for whisper.cpp."""

import json
import os
import queue
import signal
import subprocess
import sys
import threading
import time
import wave
from pathlib import Path

import pytest

# Seconds. An idle machine needs less than one to stop a provider and its child; a busy one gets
# more, but not as many as the child would run.
SOON = 4.0

# Records how it was called, then writes what `plan.json` next to it says.
FAKE_CLI = """
import json, os, sys, time, wave
here = os.path.dirname(os.path.abspath(__file__))
plan = json.load(open(os.path.join(here, "plan.json")))
args = sys.argv[1:]
def value(flag):
    return args[args.index(flag) + 1]
with wave.open(value("-f"), "rb") as sound:
    format = [sound.getnchannels(), sound.getsampwidth(), sound.getframerate()]
    format.append(sound.getnframes())
with open(os.path.join(here, "calls.jsonl"), "a") as calls:
    call = {"pid": os.getpid(), "args": args, "wav": format}
    calls.write(json.dumps(call) + "\\n")
print("noise on stdout")
print(plan.get("stderr", "whisper_init: loading model"), file=sys.stderr, flush=True)
time.sleep(plan.get("sleep", 0))
if "output" in plan:
    with open(value("-of") + ".json", "wb") as out:
        out.write(plan["output"].encode("utf-8", "surrogateescape"))
sys.exit(plan.get("code", 0))
"""


def output(*segments: str, language: str = "en") -> str:
    """A result file as `whisper-cli -oj` writes it."""
    transcription = [{"text": text} for text in segments]
    return json.dumps(
        {"result": {"language": language}, "transcription": transcription}
    )


class FakeCli:
    def __init__(self, directory: Path):
        self.directory = directory
        self.path = directory / "whisper-cli"
        self.path.write_text(f"#!{sys.executable}\n{FAKE_CLI}")
        self.path.chmod(0o755)
        self.plan(output=output(" Hello", " there."))

    def plan(self, **plan):
        (self.directory / "plan.json").write_text(json.dumps(plan))

    def calls(self) -> list[dict]:
        log = self.directory / "calls.jsonl"
        if not log.exists():
            return []
        # The last line may still be on its way.
        return [
            json.loads(line)
            for line in log.read_text().splitlines(keepends=True)
            if line.endswith("\n")
        ]

    def started(self) -> dict:
        """Waits for a call that is under way."""
        deadline = time.monotonic() + 10
        while not self.calls():
            assert time.monotonic() < deadline, "whisper-cli was not started"
            time.sleep(0.01)
        return self.calls()[-1]


def alive(pid: int) -> bool:
    """Whether the process exists and has not ended (a zombie has)."""
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
    except FileNotFoundError:
        return False
    return not stat.rpartition(")")[2].lstrip().startswith("Z")


def gone(pid: int) -> bool:
    deadline = time.monotonic() + 5
    while alive(pid) and time.monotonic() < deadline:
        time.sleep(0.01)
    return not alive(pid)


class Provider:
    """The provider as a child process with one JSON object per line each way."""

    def __init__(self, args: list[str], env: dict[str, str]):
        clean = {
            name: value
            for name, value in os.environ.items()
            if not name.lower().endswith("_proxy")
        }
        self.process = subprocess.Popen(
            [sys.executable, "-m", "handos_provider_whisper", *args],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            env=clean | env,
        )
        self.lines: queue.Queue[bytes] = queue.Queue()
        self.ids = 0
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.process.stdout:
            self.lines.put(line)

    def write(self, line: bytes):
        self.process.stdin.write(line + b"\n")
        self.process.stdin.flush()

    def send(self, method: str, params=None, notify=False) -> int:
        message = {"jsonrpc": "2.0", "method": method}
        if not notify:
            self.ids += 1
            message["id"] = self.ids
        if params is not None:
            message["params"] = params
        self.write(json.dumps(message).encode())
        return self.ids

    def receive(self, timeout: float = 10) -> dict:
        answer = json.loads(self.lines.get(timeout=timeout))
        assert answer["jsonrpc"] == "2.0"
        return answer

    def call(self, method: str, params=None) -> dict:
        identifier = self.send(method, params)
        answer = self.receive()
        assert answer["id"] == identifier
        return answer

    def result(self, method: str, params=None):
        answer = self.call(method, params)
        assert "error" not in answer, answer
        return answer["result"]

    def error(self, method: str, params=None) -> str:
        return self.call(method, params)["error"]["message"]

    def end(self, timeout: float = 5) -> int:
        return self.process.wait(timeout)

    def close(self):
        if self.process.poll() is None:
            self.process.send_signal(signal.SIGKILL)
        self.end()
        self.process.stdin.close()


@pytest.fixture
def cli(tmp_path):
    directory = tmp_path / "bin"
    directory.mkdir()
    return FakeCli(directory)


@pytest.fixture
def model(tmp_path):
    path = tmp_path / "models" / "ggml-base.bin"
    path.parent.mkdir()
    path.write_bytes(b"not really a model")
    return path


@pytest.fixture
def runtime(tmp_path):
    path = tmp_path / "runtime"
    path.mkdir()
    return path


@pytest.fixture
def start(cli, model, runtime):
    """Starts providers, by default with the fake program and an existing model."""
    started = []

    def launch(*args, env=None):
        arguments = ["--binary", str(cli.path), "--models-dir", str(model.parent)]
        environment = {"XDG_RUNTIME_DIR": str(runtime)} | (env or {})
        provider = Provider([*arguments, *args], environment)
        started.append(provider)
        return provider

    yield launch
    for provider in started:
        provider.close()


@pytest.fixture
def record(tmp_path):
    """Writes a recording and returns what the daemon sends for it."""

    def write(rate=16_000, channels=1, frames=1600, width=2, value=1000):
        path = tmp_path / f"handos-{rate}-{channels}-{frames}.wav"
        sample = value.to_bytes(width, "little", signed=True)
        with wave.open(str(path), "wb") as out:
            out.setnchannels(channels)
            out.setsampwidth(width)
            out.setframerate(rate)
            out.writeframes(sample * channels * frames)
        return {"path": str(path), "sample_rate": rate}

    return write
