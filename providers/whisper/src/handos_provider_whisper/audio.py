"""Gives whisper.cpp what it wants: 16 kHz, mono, 16-bit WAV."""

import array
import itertools
import os
import sys
import wave
from pathlib import Path

from .rpc import RpcError, invalid

RATE = 16_000


def load(path: Path, work: Path) -> Path | None:
    """`path` itself if it already fits, else a converted copy in `work`. `None`: no sound."""
    # Only a regular file: reading a pipe could block for ever.
    if not os.path.isfile(path):
        raise invalid(f"there is no audio file {path}")
    try:
        with wave.open(str(path), "rb") as source:
            channels, width, rate, frames = source.getparams()[:4]
            if width != 2 or channels < 1 or rate < 1:
                raise invalid("the recording is not a 16-bit WAV file")
            data = source.readframes(frames)
    except (OSError, EOFError, wave.Error) as err:
        raise RpcError(f"cannot read the recording as WAV: {err}") from None

    samples = array.array("h")
    samples.frombytes(data[: len(data) - len(data) % (2 * channels)])
    if not samples:
        return None
    if rate == RATE and channels == 1:
        return path
    # WAV is little-endian.
    if sys.byteorder == "big":
        samples.byteswap()
    if channels > 1:
        samples = array.array(
            "h",
            (
                sum(samples[at : at + channels]) // channels
                for at in range(0, len(samples), channels)
            ),
        )
    samples = resample(samples, rate, RATE)
    if sys.byteorder == "big":
        samples.byteswap()

    converted = work / "audio.wav"
    with wave.open(str(converted), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(RATE)
        out.writeframes(samples.tobytes())
    return converted


def resample(samples: array.array, source: int, target: int) -> array.array:
    """`samples` at `target` Hz.

    Downsampling averages everything one new sample covers, which keeps most of what is too
    high for the new rate from folding back into the speech. Upsampling draws straight lines.
    """
    if source == target:
        return samples
    length = max(1, len(samples) * target // source)
    step = source / target
    last = len(samples) - 1
    if step < 1:
        out = array.array("h")
        for index in range(length):
            at = min(index * step, last)
            low = int(at)
            high = min(low + 1, last)
            out.append(
                round(samples[low] + (samples[high] - samples[low]) * (at - low))
            )
        return out

    # `area(t)` is the sum of the signal up to time `t`, counted in old samples.
    sums = list(itertools.accumulate(samples, initial=0))

    def area(at: float) -> float:
        whole = int(at)
        if whole > last:
            return sums[-1]
        return sums[whole] + samples[whole] * (at - whole)

    out = array.array("h")
    for index in range(length):
        start = index * step
        end = min(start + step, len(samples))
        mean = (area(end) - area(start)) / (end - start)
        out.append(max(-32768, min(32767, round(mean))))
    return out
