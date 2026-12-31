"""Drives the provider as the daemon does, and answers its HTTP requests."""

import json
import math
import os
import queue
import signal
import struct
import subprocess
import sys
import threading
import wave
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

KEY = "sk-test-0123456789abcdef"

# Seconds. An idle machine needs less than one to stop a provider; a busy one gets more, but not
# as many as any wait that a test interrupts.
SOON = 4.0


class Provider:
    """The provider as a child process with one JSON object per line each way."""

    def __init__(self, args: list[str], env: dict[str, str]):
        clean = {
            name: value
            for name, value in os.environ.items()
            if not name.startswith("OPENAI_") and not name.lower().endswith("_proxy")
        }
        self.process = subprocess.Popen(
            [sys.executable, "-m", "handos_provider_openai", *args],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=clean | env,
        )
        self.lines: queue.Queue[bytes] = queue.Queue()
        self.output = bytearray()
        self.ids = 0
        self.readers = [
            threading.Thread(target=self._read, args=(pipe, sink), daemon=True)
            for pipe, sink in (
                (self.process.stdout, self.lines.put),
                (self.process.stderr, None),
            )
        ]
        for reader in self.readers:
            reader.start()

    def _read(self, pipe, sink):
        for line in pipe:
            self.output += line
            if sink:
                sink(line)

    def write(self, line: bytes):
        self.process.stdin.write(line + b"\n")
        self.process.stdin.flush()

    def send(self, method: str, params=None, identifier=None, notify=False) -> int:
        message = {"jsonrpc": "2.0", "method": method}
        if not notify:
            if identifier is None:
                self.ids += 1
                identifier = self.ids
            message["id"] = identifier
        if params is not None:
            message["params"] = params
        self.write(json.dumps(message).encode())
        return identifier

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
        code = self.process.wait(timeout)
        for reader in self.readers:
            reader.join(timeout)
        return code

    def close(self):
        if self.process.poll() is None:
            self.process.send_signal(signal.SIGKILL)
        self.end()
        self.process.stdin.close()
        self.process.stdout.close()
        self.process.stderr.close()


@dataclass
class Answer:
    """What the fake server does with one request."""

    body: object = None
    status: int = 200
    headers: dict = field(default_factory=dict)
    # Say nothing and wait for the client to hang up.
    hang: bool = False
    # Bytes written as they are, instead of an HTTP answer.
    raw: bytes | None = None


@dataclass
class Request:
    path: str
    headers: dict
    body: bytes

    def json(self):
        return json.loads(self.body)


class FakeServer(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.answers: list[Answer] = []
        self.requests: list[Request] = []
        self.arrived = threading.Semaphore(0)
        self.hung_up = threading.Event()
        self.url = f"http://127.0.0.1:{self.server_address[1]}/v1"

    def reply(self, *answers: Answer):
        self.answers += answers

    def says(self, *texts: str):
        """Chat completions with these texts."""
        self.reply(*(Answer(chat(text)) for text in texts))


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers["Content-Length"])
        body = self.rfile.read(length)
        server = self.server
        server.requests.append(Request(self.path, dict(self.headers), body))
        server.arrived.release()
        answer = server.answers.pop(0) if server.answers else Answer({}, 500)
        if answer.hang:
            self.connection.settimeout(20)
            if self.connection.recv(1) == b"":
                server.hung_up.set()
            return
        if answer.raw is not None:
            self.wfile.write(answer.raw)
            return
        data = answer.body
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        self.send_response(answer.status)
        for name, value in answer.headers.items():
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


def chat(text, finish_reason="stop") -> dict:
    message = {"role": "assistant", "content": text}
    return {"choices": [{"message": message, "finish_reason": finish_reason}]}


@pytest.fixture
def server():
    fake = FakeServer()
    thread = threading.Thread(target=fake.serve_forever, args=(0.05,), daemon=True)
    thread.start()
    yield fake
    fake.shutdown()
    fake.server_close()


@pytest.fixture
def start(server):
    """Starts providers; by default against the fake server, with a model and a key."""
    started = []

    def launch(*args, env=None, base_url=None, model=True):
        arguments = ["--base-url", base_url or server.url]
        if model:
            arguments += ["--model", "test-chat", "--stt-model", "test-stt"]
        environment = {"OPENAI_API_KEY": KEY} if env is None else env
        provider = Provider([*arguments, *args], environment)
        started.append(provider)
        return provider

    yield launch
    for provider in started:
        provider.close()
        assert KEY.encode() not in provider.output, "the key was written out"


@pytest.fixture
def recording(tmp_path):
    path = tmp_path / "handos-recording.wav"
    with wave.open(str(path), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(16_000)
        tone = (int(3000 * math.sin(i / 6)) for i in range(1600))
        out.writeframes(b"".join(struct.pack("<h", value) for value in tone))
    return {"path": str(path), "sample_rate": 16_000}
