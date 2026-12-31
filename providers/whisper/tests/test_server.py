import json
import socket
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest


class FakeServer(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server_address[1]}"
        self.status = 200
        self.answer: object = {"text": " Hello\n there.\n", "language": "en"}
        self.hang = False
        self.requests: list[tuple[str, str, bytes]] = []
        self.arrived = threading.Event()
        self.hung_up = threading.Event()


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        server = self.server
        body = self.rfile.read(int(self.headers["Content-Length"]))
        server.requests.append((self.path, self.headers["Content-Type"], body))
        server.arrived.set()
        if server.hang:
            self.connection.settimeout(20)
            if self.connection.recv(1) == b"":
                server.hung_up.set()
            return
        data = server.answer
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        self.send_response(server.status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


@pytest.fixture
def server():
    fake = FakeServer()
    thread = threading.Thread(target=fake.serve_forever, args=(0.05,), daemon=True)
    thread.start()
    yield fake
    fake.shutdown()
    fake.server_close()


def test_the_recording_is_posted_to_inference(start, server, record, cli, model):
    model.unlink()  # The server has its own.
    audio = record()
    result = start("--server", server.url).result("transcribe", {"audio": audio})
    assert result == {"text": "Hello there.", "language": "en"}
    [(path, content_type, body)] = server.requests
    assert path == "/inference"
    assert content_type.startswith("multipart/form-data; boundary=")
    with open(audio["path"], "rb") as file:
        assert file.read() in body
    assert b'name="language"\r\n\r\nauto\r\n' in body
    assert b'name="response_format"\r\n\r\nverbose_json\r\n' in body
    assert cli.calls() == []


def test_another_rate_is_converted_before_posting(start, server, record, runtime):
    start("--server", server.url).result("transcribe", {"audio": record(48_000)})
    [(_, _, body)] = server.requests
    assert (16_000).to_bytes(4, "little") in body
    assert (48_000).to_bytes(4, "little") not in body
    assert list(runtime.iterdir()) == []


def test_cancel_closes_the_connection(start, server, record):
    server.hang = True
    provider = start("--server", server.url)
    running = provider.send("transcribe", {"audio": record()})
    assert server.arrived.wait(10)
    provider.send("$/cancel", {"id": running}, notify=True)
    assert provider.receive()["error"]["code"] == -32800
    assert server.hung_up.wait(5)


def test_a_server_that_hangs_times_out(start, server, record):
    server.hang = True
    provider = start("--server", server.url, "--timeout", "0.5")
    assert "in time" in provider.error("transcribe", {"audio": record()})
    assert server.hung_up.wait(5)


@pytest.mark.parametrize(
    ("status", "answer", "said"),
    [
        (500, {"error": "out of memory"}, "500: "),
        (200, b"<html></html>", "without text"),
        (200, {"error": "failed to read audio"}, "failed to read audio"),
        (200, [1], "without text"),
    ],
)
def test_a_bad_answer_is_an_error(start, server, record, status, answer, said):
    server.status, server.answer = status, answer
    provider = start("--server", server.url)
    assert said in provider.error("transcribe", {"audio": record()})
    assert provider.result("initialize")["name"] == "whisper"


def test_a_server_that_is_not_running_says_so(start, record):
    with socket.socket() as unused:
        unused.bind(("127.0.0.1", 0))
        url = f"http://127.0.0.1:{unused.getsockname()[1]}"
    message = start("--server", url).error("transcribe", {"audio": record()})
    assert "whisper-server running" in message
