"""The live loop with a stand-in for the camera and for MediaPipe."""
import json
import socket
import threading
import time
from contextlib import nullcontext

import pytest

from handos_tracker_mp.protocol import HEADER, MSG_CONTROL, Hand, decode_control, encode_control
from handos_tracker_mp.tracker import serve


class Camera:
    """Has a new picture every 5 ms."""

    opened = []

    def __init__(self):
        self.info = {"width": 640, "height": 480, "fps": 30.0}
        self.dropped = 3
        self.open = True
        Camera.opened.append(self)

    def take(self, _timeout):
        assert self.open, "a closed camera has no pictures"
        time.sleep(0.005)
        return time.monotonic_ns() // 1000, "picture"

    def close(self):
        self.open = False


class Finder:
    def __init__(self):
        self.forgotten = 0

    def find(self, _capture_us, picture):
        assert picture == "picture"
        points = [[0.1, 0.2, 0.3]] * 21
        return [Hand(1, 0, 0.9, points, points)]

    def forget(self):
        self.forgotten += 1


@pytest.fixture
def tracker():
    Camera.opened = []
    daemon, ours = socket.socketpair(socket.AF_UNIX, socket.SOCK_SEQPACKET)
    ours.setblocking(False)
    daemon.settimeout(5)
    finder = Finder()
    result = []

    def run():
        try:
            result.append(serve(ours, Camera, lambda: nullcontext(finder), 30.0))
        except Exception as exc:  # noqa: BLE001 - the test looks at it
            result.append(exc)
        ours.close()

    thread = threading.Thread(target=run, daemon=True)
    thread.start()
    yield daemon, finder, thread, result
    daemon.close()
    thread.join(5)
    assert not thread.is_alive()


def control(daemon, wanted):
    """The next control message of that type, whatever comes before."""
    while packet := daemon.recv(65_537):
        if packet[0] == MSG_CONTROL and (msg := decode_control(packet))["type"] == wanted:
            return msg
    raise AssertionError(f"no {wanted}")


def tell(daemon, **message):
    daemon.send(encode_control({"type": "set", **message}))


def test_the_camera_is_closed_before_the_tracker_says_so_and_opens_again(tracker):
    daemon, finder, _, _ = tracker
    assert control(daemon, "hello")["camera"]["width"] == 640
    frame = daemon.recv(65_537)
    _, _, _, count, seq, capture_us, emit_us = HEADER.unpack_from(frame)
    assert (count, seq) == (1, 0) and 0 < capture_us <= emit_us

    tell(daemon, mode="off")
    status = control(daemon, "status")
    assert status["mode"] == "off" and status["dropped"] == 3
    assert not Camera.opened[0].open and finder.forgotten == 1
    # It says so every second, and sends no frames.
    status = control(daemon, "status")
    assert status["mode"] == "off" and status["fps"] == 0
    assert len(Camera.opened) == 1

    tell(daemon, mode="idle", fps=5)
    while daemon.recv(65_537)[0] == MSG_CONTROL:
        pass
    assert len(Camera.opened) == 2 and Camera.opened[1].open


def test_shutdown_ends_it(tracker):
    daemon, _, thread, result = tracker
    control(daemon, "hello")
    daemon.send(encode_control({"type": "shutdown"}))
    thread.join(5)
    assert result == [0] and not Camera.opened[0].open


@pytest.mark.parametrize("message", [
    {"mode": "fast"}, {"mode": "active", "fps": 0}, {"mode": "active", "fps": 31}, {"mode": "idle", "fps": True},
])
def test_a_wrong_command_is_reported(tracker, message):
    daemon, _, thread, result = tracker
    control(daemon, "hello")
    tell(daemon, **message)
    while "error" not in (status := control(daemon, "status")):
        pass
    assert "tracker" in status["error"], json.dumps(status)
    thread.join(5)
    assert isinstance(result[0], ValueError) and not Camera.opened[0].open
