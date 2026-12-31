"""Finds the hands in every picture of a film and writes the trace that `handos daemon --replay` plays."""
import struct
import time
from pathlib import Path

from .protocol import encode_frame

HEADER = struct.Struct("<4sHHQ")


def track(film, finder, out: Path) -> dict:
    """Unlike a live camera, a film waits: no picture is skipped, however long finding hands takes."""
    pictures = seen = last_us = 0
    started = time.monotonic()
    part = out.with_name(out.name + ".part")
    with part.open("wb") as trace:
        trace.write(HEADER.pack(b"HTRC", 1, 0, 0))
        for taken_us, picture in film:
            hands = finder.find(taken_us, picture)
            packet = encode_frame(pictures, taken_us, taken_us, hands)
            trace.write(struct.pack("<I", len(packet)) + packet)
            pictures += 1
            seen += bool(hands)
            last_us = taken_us
    if not pictures:
        part.unlink()
        raise OSError("the film has no pictures")
    part.replace(out)
    return {"pictures": pictures, "with_hands": seen, "seconds": round(last_us / 1e6, 2),
            "took": round(time.monotonic() - started, 1)}
