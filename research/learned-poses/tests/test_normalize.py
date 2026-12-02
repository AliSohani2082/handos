import math

import pytest

from handos_research_poses.htrace import HandSample, Landmarks
from handos_research_poses.normalize import KNUCKLES, LEFT, normalize

RIGHT = 1

# A plausible right hand, palm square to the camera (every z equal), fingers
# up: wrist 0, thumb 1-4, index 5-8, middle 9-12, ring 13-16, pinky 17-20.
FACING: Landmarks = (
    (0.00, 0.00, 0.5),
    (-0.10, 0.10, 0.5),
    (-0.18, 0.20, 0.5),
    (-0.24, 0.28, 0.5),
    (-0.30, 0.34, 0.5),
    (-0.08, 0.42, 0.5),
    (-0.09, 0.58, 0.5),
    (-0.10, 0.68, 0.5),
    (-0.10, 0.76, 0.5),
    (0.00, 0.44, 0.5),
    (0.00, 0.60, 0.5),
    (0.00, 0.71, 0.5),
    (0.00, 0.80, 0.5),
    (0.08, 0.42, 0.5),
    (0.09, 0.56, 0.5),
    (0.10, 0.66, 0.5),
    (0.10, 0.74, 0.5),
    (0.15, 0.38, 0.5),
    (0.17, 0.50, 0.5),
    (0.18, 0.58, 0.5),
    (0.18, 0.64, 0.5),
)

# The same shape tilted away from the camera, so z carries information.
TILTED: Landmarks = tuple((x, y, z + 0.3 * y) for x, y, z in FACING)


def sample(landmarks: Landmarks, handedness: int) -> HandSample:
    return HandSample(image=landmarks, world=None, handedness=handedness, t_us=0, label="test/pose")


def normalized(landmarks: Landmarks, handedness: int = RIGHT) -> Landmarks:
    hand = sample(landmarks, handedness)
    return normalize(hand.image, hand.handedness)


def close(a: Landmarks, b: Landmarks, tolerance: float = 1e-6) -> bool:
    return all(math.dist(p, q) <= tolerance for p, q in zip(a, b, strict=True))


def translated(landmarks: Landmarks, by: tuple[float, float, float]) -> Landmarks:
    return tuple((x + by[0], y + by[1], z + by[2]) for x, y, z in landmarks)


def scaled(landmarks: Landmarks, by: float) -> Landmarks:
    return tuple((x * by, y * by, z * by) for x, y, z in landmarks)


def mirrored(landmarks: Landmarks) -> Landmarks:
    return tuple((-x, y, z) for x, y, z in landmarks)


def turned(landmarks: Landmarks, radians: float) -> Landmarks:
    cos, sin = math.cos(radians), math.sin(radians)
    return tuple((x * cos - y * sin, x * sin + y * cos, z) for x, y, z in landmarks)


def test_centre_is_the_knuckle_mean_and_scale_the_farthest_knuckle():
    points = normalized(TILTED)

    centre = [sum(points[i][axis] for i in KNUCKLES) / 3 for axis in range(3)]
    assert all(abs(value) <= 1e-6 for value in centre)
    distances = [math.dist(points[i], (0.0, 0.0, 0.0)) for i in KNUCKLES]
    assert max(distances) == pytest.approx(1.0)
    assert min(distances) < 1.0  # the three knuckles are not equidistant


def test_rotation_vector_lands_on_the_canonical_axis():
    points = normalized(TILTED)

    turn_x = (points[0][0] - points[9][0]) + (points[17][0] - points[5][0])
    turn_y = (points[0][1] - points[9][1]) + (points[17][1] - points[5][1])
    assert turn_y == pytest.approx(0.0, abs=1e-12)
    assert turn_x > 0.0


def test_left_matches_a_mirrored_right():
    right = normalized(TILTED, RIGHT)
    left = normalized(mirrored(TILTED), LEFT)

    assert close(left, right)
    # And the mirror is not a no-op: the same points read as a right hand differ.
    assert not close(normalized(mirrored(TILTED), RIGHT), right)


def test_invariant_to_translation():
    expected = normalized(TILTED)

    for by in [(1.0, 0.0, 0.0), (-0.3, 0.7, 2.5), (100.0, -100.0, 0.25)]:
        assert close(normalized(translated(TILTED, by)), expected)


def test_invariant_to_uniform_scale():
    expected = normalized(TILTED)

    for by in [0.001, 0.5, 2.0, 1000.0]:
        assert close(normalized(scaled(TILTED, by)), expected)


def test_rotation_stays_defined_when_the_hand_faces_the_camera():
    # A palm normal is the degenerate alternative here: square to the camera it
    # carries no in-plane angle at all. The p0 - p9 plus p17 - p5 sum does, so
    # normalization is well defined and undoes any in-plane rotation.
    assert len({z for _, _, z in FACING}) == 1

    expected = normalized(FACING)
    for radians in [0.0, 0.5, math.pi / 2, math.pi, -2.3]:
        assert close(normalized(turned(FACING, radians)), expected)


def test_degenerate_hand_is_rejected():
    with pytest.raises(ValueError, match="degenerate"):
        normalized(tuple((0.0, 0.0, 0.0) for _ in range(21)))

    with pytest.raises(ValueError, match="21 landmarks"):
        normalized(FACING[:20])
