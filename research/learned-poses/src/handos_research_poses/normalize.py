"""Virtual-keypoint normalization, following Sung et al. 2021 (arXiv 2111.00038).

The definitions come from docs/design/04-specs/01-tracking-and-gestures.md,
section "Learned poses", paragraph "Normalization" (line 147), and the `align`
feature row of the features table (line 87): the centre is the mean of
landmarks 5, 9 and 17; the rotation comes from the sum of the vectors p0 - p9
and p17 - p5, which stays defined when the hand faces the camera; the scale is
the distance from the centre to the farthest of those knuckles; left hands are
mirrored, so one recording serves both hands.

Pure, no I/O: every arm in track R and the daemon's `align` feature share it.
"""

import math

from handos_research_poses.htrace import Landmarks

LEFT, RIGHT = 0, 1  # crates/handos-proto/src/frame.rs: 0 is Left, 1 is Right.
KNUCKLES = (5, 9, 17)


def normalize(landmarks: Landmarks, handedness: int) -> Landmarks:
    """Remove where the hand is, how big it looks and how it is turned.

    `landmarks` are the 21 MediaPipe points of one hand, image or world;
    `handedness` is the HandSample field. Raises ValueError on a hand whose
    knuckles coincide, which leaves neither a scale nor a rotation.
    """
    if len(landmarks) != 21:
        raise ValueError(f"expected 21 landmarks, got {len(landmarks)}")
    # The reader does no checking, so an unknown value here would otherwise
    # pass silently as a right hand and mislabel every sample it touches.
    if handedness not in (LEFT, RIGHT):
        raise ValueError(f"handedness must be {LEFT} (left) or {RIGHT} (right), got {handedness}")
    if handedness == LEFT:
        landmarks = tuple((-x, y, z) for x, y, z in landmarks)

    centre = tuple(sum(landmarks[i][axis] for i in KNUCKLES) / 3 for axis in range(3))
    points = [(x - centre[0], y - centre[1], z - centre[2]) for x, y, z in landmarks]

    scale = max(math.hypot(*points[i]) for i in KNUCKLES)
    # p0 - p9 and p17 - p5 both run across the palm, so their sum keeps a
    # length with the hand square to the camera, where a palm normal collapses.
    turn_x = (points[0][0] - points[9][0]) + (points[17][0] - points[5][0])
    turn_y = (points[0][1] - points[9][1]) + (points[17][1] - points[5][1])
    turn = math.hypot(turn_x, turn_y)
    if scale == 0.0 or turn == 0.0:
        raise ValueError("degenerate hand: no scale or no rotation reference")

    # The rotation is about the camera axis, so it turns x and y and leaves z;
    # the canonical pose puts the rotation vector on +x.
    cos, sin = turn_x / turn, turn_y / turn
    return tuple(
        ((x * cos + y * sin) / scale, (y * cos - x * sin) / scale, z / scale) for x, y, z in points
    )
