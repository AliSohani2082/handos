import struct
from pathlib import Path

from handos_research_poses.htrace import (
    FLAG_WORLD,
    HAND,
    HEADER,
    MSG_FRAME,
    POINTS,
    PREFIX,
    read_htrace_segment,
)

TRACES = Path(__file__).resolve().parents[3] / "traces"


def _landmarks(seed: float) -> list[float]:
    return [seed + i * 0.01 for i in range(63)]


def _frame_packet(
    *, world: bool, hand_count: int = 1, seq: int = 1, t_capture_us: int = 100, t_emit_us: int = 150
) -> bytes:
    flags = FLAG_WORLD if world else 0
    packet = bytearray(HEADER.pack(MSG_FRAME, 1, flags, hand_count, seq, t_capture_us, t_emit_us))
    for i in range(hand_count):
        packet += HAND.pack(i, i % 2, 0.9, 0.95)
        packet += POINTS.pack(*_landmarks(0.1 + i))
        if world:
            packet += POINTS.pack(*_landmarks(-0.1 - i))
    return bytes(packet)


def _write_htrace(path: Path, packets: list[bytes]) -> None:
    with path.open("wb") as f:
        f.write(PREFIX)
        f.write((0).to_bytes(8, "little"))
        for packet in packets:
            f.write(len(packet).to_bytes(4, "little"))
            f.write(packet)


def test_world_is_none_without_flag(tmp_path):
    path = tmp_path / "no-world.htrace"
    _write_htrace(path, [_frame_packet(world=False)])

    samples = read_htrace_segment(path, label="test/pose")

    assert len(samples) == 1
    assert samples[0].world is None
    assert len(samples[0].image) == 21
    assert all(len(point) == 3 for point in samples[0].image)


def test_world_present_with_flag(tmp_path):
    path = tmp_path / "with-world.htrace"
    _write_htrace(path, [_frame_packet(world=True)])

    samples = read_htrace_segment(path, label="test/pose")

    assert samples[0].world is not None
    assert len(samples[0].world) == 21


def test_control_packets_are_skipped(tmp_path):
    path = tmp_path / "mixed.htrace"
    control = b"\x02" + b'{"type":"status"}'
    _write_htrace(path, [control, _frame_packet(world=True)])

    samples = read_htrace_segment(path, label="test/pose")

    assert len(samples) == 1


def test_fields_and_handedness(tmp_path):
    path = tmp_path / "two-hands.htrace"
    _write_htrace(path, [_frame_packet(world=True, hand_count=2, t_capture_us=12345)])

    samples = read_htrace_segment(path, label="pkg/pose")

    assert [sample.handedness for sample in samples] == [0, 1]
    assert all(sample.t_us == 12345 for sample in samples)
    assert all(sample.label == "pkg/pose" for sample in samples)


def test_round_trip_against_real_fixture():
    fixture = TRACES / "click-good.htrace"
    samples = read_htrace_segment(fixture, label="click-good")

    # Independently decode the first frame packet from the raw bytes, so the
    # reader is checked against the fixture, not just against itself.
    data = fixture.read_bytes()
    assert data[:8] == PREFIX
    (length,) = struct.unpack_from("<I", data, 16)
    packet = data[20 : 20 + length]
    header = HEADER.unpack(packet[: HEADER.size])
    flags, t_capture_us = header[2], header[5]
    handedness = HAND.unpack(packet[HEADER.size : HEADER.size + HAND.size])[1]

    assert samples
    first = samples[0]
    assert first.t_us == t_capture_us
    assert first.handedness == handedness
    assert (first.world is not None) == bool(flags & FLAG_WORLD)
    assert len(first.image) == 21
    assert all(sample.label == "click-good" for sample in samples)
