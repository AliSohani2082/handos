"""Reader for labelled .htrace segments, producing HandSample records.

Wire format mirrors trackers/mediapipe-py/src/handos_tracker_mp/protocol.py
and crates/handos-proto/src/{trace,frame}.rs: a 16-byte trace header (an
8-byte magic prefix, then a little-endian u64 t0_us), followed by
u32-length-prefixed packets. Each packet's first byte is the message type;
only MSG_FRAME packets carry hands, so MSG_CONTROL packets are skipped.
"""

import struct
from dataclasses import dataclass
from pathlib import Path

PREFIX = b"HTRC\x01\x00\x00\x00"
MSG_FRAME, MSG_CONTROL, FLAG_WORLD = 1, 2, 1

HEADER = struct.Struct("<BBBBxIQQ")
HAND = struct.Struct("<IB3xff")
POINTS = struct.Struct("<63f")

Landmarks = tuple[tuple[float, float, float], ...]


@dataclass
class HandSample:
    image: Landmarks
    world: Landmarks | None
    handedness: int
    t_us: int
    label: str


def _points(buf: bytes) -> Landmarks:
    values = POINTS.unpack(buf)
    return tuple(values[i : i + 3] for i in range(0, 63, 3))


def read_htrace_segment(path: str | Path, label: str) -> list[HandSample]:
    data = Path(path).read_bytes()
    if data[:8] != PREFIX:
        raise ValueError(f"not an .htrace file: {path}")

    samples = []
    offset = 16
    while offset < len(data):
        (length,) = struct.unpack_from("<I", data, offset)
        offset += 4
        packet = data[offset : offset + length]
        offset += length

        if packet[0] != MSG_FRAME:
            continue

        header = HEADER.unpack_from(packet)
        flags, hand_count, t_capture_us = header[2], header[3], header[5]
        has_world = bool(flags & FLAG_WORLD)
        hand_size = HAND.size + POINTS.size * (2 if has_world else 1)
        body = packet[HEADER.size :]
        for i in range(hand_count):
            hand = body[i * hand_size : (i + 1) * hand_size]
            handedness = HAND.unpack_from(hand)[1]
            image = _points(hand[HAND.size : HAND.size + POINTS.size])
            world_start = HAND.size + POINTS.size
            world = _points(hand[world_start : world_start + POINTS.size]) if has_world else None
            sample = HandSample(image=image, world=world, handedness=handedness, t_us=t_capture_us, label=label)
            samples.append(sample)
    return samples
