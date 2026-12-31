"""Pictures from a camera in, hand frames out."""
import math
import select
import socket
import time

from .model import ensure_model
from .protocol import MAX_PACKET, PROTOCOL, Hand, decode_control, encode_control, encode_frame
from .tracks import Associate


def anatomical_handedness(category: str) -> int:
    # The live camera check confirmed anatomical labels for raw images.
    return {"Left": 0, "Right": 1}[category]


def send(sock: socket.socket, packet: bytes) -> bool:
    try:
        return sock.send(packet) == len(packet)
    except BlockingIOError:
        return False


class Finder:
    """Finds the hands in pictures, which have to come in the order they were taken."""

    def __init__(self):
        import cv2
        import mediapipe as mp

        self.cv2, self.mp = cv2, mp
        self.detector = mp.tasks.vision.HandLandmarker.create_from_options(
            mp.tasks.vision.HandLandmarkerOptions(
                base_options=mp.tasks.BaseOptions(model_asset_path=str(ensure_model())),
                running_mode=mp.tasks.vision.RunningMode.VIDEO,
                num_hands=2,
            ))
        self.last_ms = -1
        self.forget()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.detector.close()

    def forget(self):
        """The camera was closed: whoever comes back may be someone else."""
        self.tracks = Associate()

    def find(self, capture_us: int, bgr) -> list[Hand]:
        self.last_ms = max(self.last_ms + 1, capture_us // 1000)
        picture = self.mp.Image(image_format=self.mp.ImageFormat.SRGB,
                                data=self.cv2.cvtColor(bgr, self.cv2.COLOR_BGR2RGB))
        result = self.detector.detect_for_video(picture, self.last_ms)
        points = [[[p.x, p.y, p.z] for p in hand] for hand in result.hand_landmarks]
        return [
            Hand(track_id, anatomical_handedness(label[0].category_name), label[0].score, image,
                 [[p.x, p.y, p.z] for p in world])
            for track_id, label, image, world in zip(
                self.tracks.update(points), result.handedness, points, result.hand_world_landmarks, strict=True)
        ]


def command(packet: bytes, max_fps: float) -> tuple[str, float] | None:
    """The mode and the rate the daemon asks for, or None to stop."""
    msg = decode_control(packet)
    if msg.get("type") == "shutdown":
        return None
    mode = msg.get("mode")
    if msg.get("type") != "set" or mode not in ("active", "idle", "off"):
        raise ValueError("invalid tracker command")
    fps = msg.get("fps", 5 if mode == "idle" else max_fps)
    if isinstance(fps, bool) or not isinstance(fps, (int, float)) or not math.isfinite(fps):
        raise ValueError("invalid tracker rate")
    if not 0 < fps <= max_fps:
        raise ValueError(f"tracker rate must be in (0, {max_fps}]")
    return mode, fps


def serve(sock: socket.socket, open_camera, open_finder, max_fps: float) -> int:
    """Sends what `open_finder()` finds in the pictures of `open_camera()` until the daemon has enough."""
    camera = None
    mode, fps = "active", max_fps
    seq = frames = dropped = 0
    infer_ms = 0.0
    try:
        with open_finder() as finder:
            camera = open_camera()
            send(sock, encode_control({"type": "hello", "protocol": PROTOCOL, "name": "mediapipe-py",
                                       "max_hands": 2, "world": True, "camera": camera.info}))
            next_frame = last_report = time.monotonic()
            while True:
                try:
                    packet = sock.recv(MAX_PACKET + 1)
                except BlockingIOError:
                    packet = None
                if packet == b"":
                    return 0
                if packet:
                    asked = command(packet, max_fps)
                    if asked is None:
                        return 0
                    mode, fps = asked
                    next_frame = time.monotonic()

                closed = mode == "off" and camera is not None
                if closed:
                    camera.close()
                    dropped += camera.dropped
                    camera = None
                    finder.forget()
                now = time.monotonic()
                # The daemon waits to hear that the camera is closed.
                if closed or now - last_report >= 1.0:
                    send(sock, encode_control({
                        "type": "status", "mode": mode, "infer_ms": infer_ms,
                        "fps": frames / (now - last_report) if camera is not None else 0,
                        "dropped": dropped + (camera.dropped if camera is not None else 0)}))
                    last_report, frames = now, 0

                if mode == "off":
                    select.select([sock], [], [], 0.1)
                    continue
                if now < next_frame:
                    select.select([sock], [], [], min(0.1, next_frame - now))
                    continue
                if camera is None:
                    camera = open_camera()
                capture = camera.take(0.1)
                if capture is None:
                    continue
                capture_us, picture = capture
                next_frame = time.monotonic() + 1 / fps
                start = time.perf_counter()
                hands = finder.find(capture_us, picture)
                infer_ms = (time.perf_counter() - start) * 1000
                emit_us = time.monotonic_ns() // 1000
                if not send(sock, encode_frame(seq, capture_us, emit_us, hands)):
                    dropped += 1
                frames += 1
                seq = (seq + 1) & 0xFFFFFFFF
    except Exception as exc:
        try:
            send(sock, encode_control({"type": "status", "fps": 0, "infer_ms": 0,
                                       "dropped": dropped, "error": str(exc)}))
        except OSError:
            pass
        raise
    finally:
        if camera is not None:
            camera.close()


def run(path: str, device: str, width: int = 640, height: int = 480, max_fps: float = 30.0) -> int:
    from .camera import open_camera

    with socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET) as sock:
        sock.connect(path)
        sock.setblocking(False)
        return serve(sock, lambda: open_camera(device, width, height, max_fps), Finder, max_fps)
