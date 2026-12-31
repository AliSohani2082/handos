import time
from pathlib import Path
from threading import Event, Lock, Thread

import cv2
import numpy as np

WIDTH, HEIGHT, FPS = 640, 480, 30


def fit(picture, width: int, height: int):
    """The middle of a picture in the shape of `width` × `height`, and no larger than that."""
    rows, columns = picture.shape[:2]
    scale = min(columns / width, rows / height)
    across, down = round(width * scale), round(height * scale)
    left, top = (columns - across) // 2, (rows - down) // 2
    picture = picture[top:top + down, left:left + across]
    if scale > 1:
        picture = cv2.resize(picture, (width, height), interpolation=cv2.INTER_AREA)
    return picture


class Film:
    """The pictures of a film and when each was taken, in microseconds from the first."""

    def __init__(self, path: Path, width: int = WIDTH, height: int = HEIGHT):
        self.cap = cv2.VideoCapture(str(path), cv2.CAP_FFMPEG)
        self.width, self.height = width, height
        if not self.cap.isOpened():
            self.cap.release()
            raise OSError(f"cannot read the film {path}")

    def __iter__(self):
        first = None
        while True:
            ok, picture = self.cap.read()
            if not ok:
                return
            taken_us = round(self.cap.get(cv2.CAP_PROP_POS_MSEC) * 1000)
            first = taken_us if first is None else first
            yield taken_us - first, fit(picture, self.width, self.height)

    def release(self):
        self.cap.release()


class Latest:
    """Reads pictures on a thread of its own and hands out only the newest."""

    def __init__(self, info: dict):
        self.info = info
        self.stop = Event()
        self.ready = Event()
        self.lock = Lock()
        self.latest = None
        self.error = None
        self.dropped = 0
        self.thread = Thread(target=self._capture, daemon=True)
        self.thread.start()

    def pictures(self):
        """Yields each picture as it is taken, with its time on the monotonic clock."""
        raise NotImplementedError

    def release(self):
        """The camera is free for others afterwards."""

    def _capture(self):
        try:
            for capture_us, picture in self.pictures():
                with self.lock:
                    self.dropped += self.latest is not None
                    self.latest = capture_us, picture
                    self.ready.set()
                if self.stop.is_set():
                    return
        except (OSError, cv2.error) as exc:
            with self.lock:
                self.error = exc
                self.ready.set()
        finally:
            self.release()

    def take(self, timeout: float):
        if not self.ready.wait(timeout):
            return None
        with self.lock:
            if self.error is not None:
                raise self.error
            latest, self.latest = self.latest, None
            self.ready.clear()
            return latest

    def close(self):
        # A stalled read() returns within the V4L select timeout (1 s, see __init__.py), after
        # which the worker sees `stop` and releases the camera.
        self.stop.set()
        self.thread.join(timeout=3.0)
        if self.thread.is_alive():
            raise OSError("camera capture thread did not stop")


class Camera(Latest):
    def __init__(self, device: str, width: int = WIDTH, height: int = HEIGHT, fps: float = FPS):
        self.cap = cv2.VideoCapture(device, cv2.CAP_V4L2)
        if not self.cap.isOpened():
            self.cap.release()
            raise OSError(f"cannot open camera {device}")
        self.cap.set(cv2.CAP_PROP_FOURCC, cv2.VideoWriter_fourcc(*"MJPG"))
        self.cap.set(cv2.CAP_PROP_FRAME_WIDTH, width)
        self.cap.set(cv2.CAP_PROP_FRAME_HEIGHT, height)
        self.cap.set(cv2.CAP_PROP_FPS, fps)
        self.cap.set(cv2.CAP_PROP_BUFFERSIZE, 1)
        super().__init__({"width": int(self.cap.get(cv2.CAP_PROP_FRAME_WIDTH)),
                          "height": int(self.cap.get(cv2.CAP_PROP_FRAME_HEIGHT)),
                          "fps": self.cap.get(cv2.CAP_PROP_FPS)})

    def pictures(self):
        while True:
            ok, picture = self.cap.read()
            capture_us = time.monotonic_ns() // 1000
            if not ok:
                raise OSError("camera stopped delivering frames")
            yield capture_us, picture

    def release(self):
        self.cap.release()


class FilmCamera(Latest):
    """A film in place of a camera: it plays in real time, and then the camera sees nothing."""

    def __init__(self, path: Path, width: int = WIDTH, height: int = HEIGHT, fps: float = FPS):
        self.film = Film(path, width, height)
        super().__init__({"width": width, "height": height, "fps": fps})

    def pictures(self):
        start = time.monotonic_ns() // 1000
        for taken_us, picture in self.film:
            wait = start + taken_us - time.monotonic_ns() // 1000
            if wait > 0 and self.stop.wait(wait / 1e6):
                return
            yield start + taken_us, picture
        dark = np.zeros((self.info["height"], self.info["width"], 3), np.uint8)
        while not self.stop.wait(1 / 30):
            yield time.monotonic_ns() // 1000, dark

    def release(self):
        self.film.release()


def open_camera(device: str, width: int = WIDTH, height: int = HEIGHT, fps: float = FPS) -> Latest:
    path = Path(device)
    return (FilmCamera(path, width, height, fps) if path.is_file() else Camera(device, width, height, fps))


def probe(device: str, width: int = WIDTH, height: int = HEIGHT, fps: float = FPS) -> dict:
    camera = open_camera(device, width, height, fps)
    try:
        start = time.monotonic()
        count = 0
        brightness = 0.0
        while (remaining := 2.0 - (time.monotonic() - start)) > 0:
            capture = camera.take(remaining)
            if capture is not None:
                count += 1
                brightness += float(capture[1].mean())
        if not count:
            raise OSError("no camera frames in two seconds")
        return {"fps": round(count / (time.monotonic() - start), 2), "brightness": round(brightness / count, 2)}
    finally:
        camera.close()
