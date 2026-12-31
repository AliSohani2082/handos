import struct
import time

import pytest

cv2 = pytest.importorskip("cv2", exc_type=ImportError)
np = pytest.importorskip("numpy")

from handos_tracker_mp.camera import Film, FilmCamera, fit, open_camera  # noqa: E402
from handos_tracker_mp.film import track  # noqa: E402
from handos_tracker_mp.protocol import HEADER, Hand  # noqa: E402

POINTS = [[0.5, 0.5, 0.0]] * 21


@pytest.fixture
def film(tmp_path):
    """Ten wide pictures, 100 ms apart, each brighter than the one before."""
    path = tmp_path / "film.avi"
    writer = cv2.VideoWriter(str(path), cv2.VideoWriter_fourcc(*"MJPG"), 10, (320, 180))
    if not writer.isOpened():
        pytest.skip("OpenCV cannot write films here")
    for i in range(10):
        writer.write(np.full((180, 320, 3), 20 * i + 20, np.uint8))
    writer.release()
    return path


class Finder:
    """Sees a hand from the third picture on."""

    def __init__(self):
        self.pictures = []

    def find(self, taken_us, picture):
        self.pictures.append((taken_us, picture.shape, round(float(picture.mean()))))
        return [Hand(1, 1, 0.8, POINTS, POINTS)] if len(self.pictures) > 2 else []


def test_a_picture_is_cut_to_the_middle_and_only_made_smaller():
    wide = np.zeros((720, 1280, 3), np.uint8)
    wide[:, 160:1120] = 200
    assert fit(wide, 640, 480).shape == (480, 640, 3)
    assert fit(wide, 640, 480).min() == 200, "the sides are gone"
    assert fit(np.zeros((180, 320, 3), np.uint8), 640, 480).shape == (180, 240, 3)
    tall = np.zeros((640, 480, 3), np.uint8)
    assert fit(tall, 640, 480).shape == (360, 480, 3)


def test_every_picture_of_a_film_lands_in_the_trace_with_its_own_time(film, tmp_path):
    finder, out = Finder(), tmp_path / "film.htrace"
    summary = track(Film(film), finder, out)
    assert (summary["pictures"], summary["with_hands"], summary["seconds"]) == (10, 8, 0.9)
    assert [taken for taken, *_ in finder.pictures] == [100_000 * i for i in range(10)]
    assert all(shape == (180, 240, 3) for _, shape, _ in finder.pictures)

    data = out.read_bytes()
    assert data[:8] == b"HTRC\x01\0\0\0"
    at, frames = 16, []
    while at < len(data):
        (size,) = struct.unpack_from("<I", data, at)
        frames.append(HEADER.unpack_from(data, at + 4))
        at += 4 + size
    assert [(count, seq, capture) for _, _, _, count, seq, capture, _ in frames] == [
        (int(i > 1), i, 100_000 * i) for i in range(10)]
    assert not list(tmp_path.glob("*.part"))


def test_something_else_than_a_film_leaves_no_trace(tmp_path):
    path = tmp_path / "notes.webm"
    path.write_text("not a film")
    with pytest.raises(OSError):
        track(Film(path), Finder(), tmp_path / "out.htrace")
    assert not (tmp_path / "out.htrace").exists()


def test_a_film_in_place_of_a_camera_plays_in_real_time_and_then_goes_dark(film):
    camera = open_camera(str(film))
    try:
        assert isinstance(camera, FilmCamera) and camera.info["width"] == 640
        started = time.monotonic()
        light = [camera.take(5)]
        while (picture := camera.take(5))[1].any():
            light.append(picture)
        assert time.monotonic() - started >= 0.8
        times = [taken for taken, _ in light]
        assert times == sorted(times) and times[-1] - times[0] == pytest.approx(900_000, abs=1000)
    finally:
        camera.close()
    assert not camera.thread.is_alive()
