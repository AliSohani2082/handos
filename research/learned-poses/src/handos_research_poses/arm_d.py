"""Arm D: the rule already behind the `pose` feature, ported by hand from Rust.

`extension` and `rule` below are a line-for-line port of `extension`,
`pose_score` and `pose` in crates/handos-hands/src/features.rs (not modified;
see CONTRIBUTING.md and the Learned poses table in
docs/design/04-specs/01-tracking-and-gestures.md, row D, "Already built").

That Rust rule only distinguishes three outcomes: open, fist, or neither
("other"); it has no notion of point, peace or thumb_up, and `fist` only
looks at the index, middle, ring and pinky extensions (`Finger::ALL[1..]`),
so a hand with a curled fist but a straight thumb (thumb_up) still reads as
fist. The port keeps that faithfully, including that quirk.

Because `fit` never receives the label strings (see the `Arm` protocol in
harness.py), the one thing it learns is which label column corresponds to
open, fist or other, by majority vote over the training labels. The rule
itself is fixed and is not retrained.
"""

from __future__ import annotations

import math

import numpy as np

from handos_research_poses.htrace import HandSample, Landmarks

THRESHOLD = 0.7  # crates/handos-hands/src/features.rs: `pose`'s `score >= 0.7`
FINGERS = range(5)  # thumb, index, middle, ring, pinky
BUCKETS = ("open", "fist", "other")


def _tip(finger: int) -> int:
    return 4 + finger * 4


def extension(points: Landmarks, finger: int) -> float | None:
    """Port of `handos_hands::features::extension`."""
    joint = _tip(finger) - 2
    ax, ay, az = (p - q for p, q in zip(points[joint - 1], points[joint], strict=True))
    bx, by, bz = (p - q for p, q in zip(points[joint + 1], points[joint], strict=True))
    len_a, len_b = math.dist((ax, ay, az), (0, 0, 0)), math.dist((bx, by, bz), (0, 0, 0))
    scale = len_a * len_b
    if scale <= 1e-9:
        return None
    dot = ax * bx + ay * by + az * bz
    angle = math.degrees(math.acos(max(-1.0, min(1.0, dot / scale))))
    return max(0.0, min(1.0, (angle - 90.0) / 70.0))


def extensions(points: Landmarks) -> np.ndarray:
    """The five `extension` values, thumb to pinky; NaN where Rust's `extension` is None."""
    values = [extension(points, f) for f in FINGERS]
    return np.array([v if v is not None else np.nan for v in values], dtype=np.float64)


def rule(ext: np.ndarray) -> tuple[str, float]:
    """Port of `pose`/`pose_score`: which bucket, and the margin that decided it."""
    if np.isnan(ext).any():
        return "other", 0.0  # Rust: a missing extension makes `pose_score` None -> Pose::Other
    open_score = float(np.min(ext))
    fist_score = float(np.min(1.0 - ext[1:]))  # Finger::ALL[1..]: excludes the thumb
    if open_score >= THRESHOLD:
        return "open", open_score
    if fist_score >= THRESHOLD:
        return "fist", fist_score
    return "other", 1.0 - max(open_score, fist_score)


class ArmD:
    """D: the five `extension` values, scored by the rule already behind `pose`."""

    name = "D"

    def featurize(self, s: HandSample) -> np.ndarray:
        # shortcut: falls back to image landmarks when a sample has no world
        # points; Rust's own rule needs `hand.world` and has nothing to say
        # about a hand it can't see in 3D either. Every .htrace in traces/
        # carries world landmarks, so this fallback is untested; upgrade it
        # once a fixture without world landmarks shows up.
        points = s.world if s.world is not None else s.image
        return extensions(points)

    def fit(self, X: np.ndarray, y: np.ndarray, *, seed: int) -> None:
        del seed  # the rule is fixed; nothing about it is trained
        n_cols = int(y.max()) + 1
        self._column_bucket = []
        for col in range(n_cols):
            votes = [rule(row)[0] for row in X[y == col]]
            self._column_bucket.append(max(BUCKETS, key=votes.count) if votes else "other")

    def predict_proba(self, X: np.ndarray) -> np.ndarray:
        column_bucket = np.array(self._column_bucket)
        proba = np.zeros((len(X), len(column_bucket)), dtype=np.float64)
        for i, row in enumerate(X):
            bucket, score = rule(row)
            cols = np.flatnonzero(column_bucket == bucket)
            # No column learned this bucket (e.g. no training row ever scored
            # "open"): leave the row at zero rather than dividing by zero.
            if len(cols):
                proba[i, cols] = score / len(cols)
        return proba
