"""Arm B, the design doc's default: pretrained embedder plus a dense head.

Row B of the Learned poses table in
docs/design/04-specs/01-tracking-and-gestures.md: "The 21 normalized image
landmarks (x, y) through a pretrained 128-dimensional embedder; the palm's
three angles join at the head", classifier "Embedder 42-256-256-128, then a
dense head with focal loss", following Uboweja et al. 2023 (arXiv 2309.10858).

**Image landmarks, deliberately.** M1 phase C measured a closed pinch at 0.49
hu median in world space against 0.10 hu in image space, so the shape the
classifier must read is only fully present in the image landmarks. The palm's
angles are the one thing taken from the world landmarks, because an
orientation in camera space has no meaning in the normalized image frame.

**The embedder is frozen.** `embedder.load` verifies the recorded SHA-256 of
`weights/hand-embedder-v1.npy`, as the tracker does its model, and `fit` only
ever reads those arrays: the doc's "In v1 the embedder is frozen and only the
head is retrained, from scratch". `tests/test_arm_b.py` checks the weights are
byte-identical after a fit.

**Where the angles join.** `featurize` keeps the 42 landmark features and the
3 palm angles in one row, as the `Arm` protocol requires, and `_parts` splits
them again: only the 42 reach `embedder.embed`, and the 3 angles are
concatenated to its 128 outputs on the way into the head. The embedder never
sees an angle, which is what makes it "see shape only".

The head reads each angle as its sine and cosine rather than as a raw radian.
They are the same three angles; the pair only removes the wrap at +/- pi,
where a raw angle jumps from 3.14 to -3.14 and a dense layer cannot tell the
two apart. That wrap sits exactly on the doc's own example: `thumb_down` is
`thumb_up` rolled half a turn, so its recordings straddle the jump, and on
synthetic thumb_up/thumb_down samples the raw-radian head scored 0.75 against
1.0 for this one (tests/test_arm_b.py).

**Orientation** (doc, paragraph "Orientation"). A pose recorded with
`orientation: any` is trained with its angles randomised, so the head learns
to ignore them for that pose's column and it matches at any arm angle; one
recorded with `orientation: kept`, such as `thumb_up` against `thumb_down`,
keeps them. The `Arm` protocol is fixed and `fit` never sees label strings, so
`featurize` carries the decision in a final flag column, which `fit` reads and
drops: the pose names given to `ArmB(any_orientation=...)` are the ones
recorded `orientation: any`.
"""

from __future__ import annotations

from collections.abc import Iterable

import numpy as np

from handos_research_poses import embedder, hagrid
from handos_research_poses.embedder import _adam
from handos_research_poses.htrace import HandSample, Landmarks
from handos_research_poses.normalize import LEFT

ANGLES = 3
LANDMARK_FEATURES = hagrid.FEATURES  # 42: x and y of the 21 normalized landmarks
# 42 landmark features, the palm's 3 angles, then the orientation flag `fit`
# consumes. The head sees 128 + 3; the flag is training metadata, not a feature.
FEATURES = LANDMARK_FEATURES + ANGLES + 1
# The 128 embedding, then each angle as a (sine, cosine) pair; see the module
# docstring for why the head does not read the radians themselves.
HEAD_INPUTS = embedder.EMBEDDER[-1] + 2 * ANGLES
GAMMA = 2.0  # the focal-loss exponent of Lin et al. 2017, that paper's default
# Uniform ranges the randomised angles are drawn from, which are the ranges
# `palm_angles` itself can return: yaw and roll turn the whole way, pitch cannot.
ANGLE_LIMITS = np.array([np.pi, np.pi / 2, np.pi])


def palm_angles(points: Landmarks, handedness: int) -> np.ndarray:
    """The palm's three angles: yaw, pitch and roll of the palm frame, radians.

    The frame is built from the two vectors the spec's own feature table
    already uses: the palm normal `(p5 - p0) x (p17 - p0)` of `facing`, and the
    wrist-to-middle-knuckle vector `p9 - p0` of `roll`. Those give an
    orthonormal basis whose rotation against the camera axes is reported as
    Z-Y-X Euler angles, so three numbers fix the palm's orientation.

    Left hands are mirrored first, as `normalize` mirrors them, so one
    recording serves both hands and `thumb_up` is the same angle either side.
    """
    if len(points) != 21:
        raise ValueError(f"expected 21 landmarks, got {len(points)}")
    p = np.asarray(points, dtype=np.float64)
    if handedness == LEFT:
        p = p * np.array([-1.0, 1.0, 1.0])

    normal = np.cross(p[5] - p[0], p[17] - p[0])
    along = p[9] - p[0]
    if np.linalg.norm(normal) <= 1e-12:
        raise ValueError("degenerate palm: the knuckles and the wrist are collinear")
    normal = normal / np.linalg.norm(normal)

    # Gram-Schmidt: the two source vectors are not exactly perpendicular.
    along = along - np.dot(along, normal) * normal
    if np.linalg.norm(along) <= 1e-12:
        raise ValueError("degenerate palm: the fingers point along the palm normal")
    along = along / np.linalg.norm(along)
    # Rows, so `rotation` takes camera coordinates into the palm frame.
    rotation = np.stack([along, np.cross(normal, along), normal])

    pitch = float(-np.arcsin(np.clip(rotation[2, 0], -1.0, 1.0)))
    # Fingers pointing straight at or away from the camera: yaw and roll turn
    # about the same axis and only their sum is defined. Put it all in yaw.
    if abs(rotation[2, 0]) > 1.0 - 1e-9:
        yaw, roll = float(np.arctan2(-rotation[0, 1], rotation[1, 1])), 0.0
    else:
        yaw = float(np.arctan2(rotation[1, 0], rotation[0, 0]))
        roll = float(np.arctan2(rotation[2, 1], rotation[2, 2]))
    return np.array([yaw, pitch, roll], dtype=np.float64)


def encode_angles(angles: np.ndarray) -> np.ndarray:
    """Each angle as its sine and cosine, so +pi and -pi are the same input."""
    return np.concatenate([np.sin(angles), np.cos(angles)], axis=1)


def focal_loss(logits: np.ndarray, y: np.ndarray) -> tuple[float, np.ndarray]:
    """Mean multi-class focal loss and its gradient with respect to `logits`.

    Lin et al. 2017 over the softmax: `-(1 - p_t)**GAMMA * log(p_t)`, which the
    doc asks for because `none` samples outnumber every pose. A frame already
    classified confidently contributes almost nothing, so the head is not
    dragged towards `none` by sheer count.
    """
    shifted = logits - logits.max(axis=1, keepdims=True)
    exponentials = np.exp(shifted)
    probabilities = exponentials / exponentials.sum(axis=1, keepdims=True)

    rows = np.arange(len(y))
    p_t = np.maximum(probabilities[rows, y], 1e-12)
    focus = (1.0 - p_t) ** GAMMA
    loss = float(-(focus * np.log(p_t)).mean())

    # d/dz_j of -(1 - p_t)^g log p_t is `factor * (delta_tj - p_j)`.
    factor = GAMMA * p_t * (1.0 - p_t) ** (GAMMA - 1.0) * np.log(p_t) - focus
    gradient = -probabilities * factor[:, None]
    gradient[rows, y] += factor
    return loss, gradient / len(y)


class ArmB:
    """B: the frozen pretrained embedder, with the palm's angles at the head."""

    name = "B"

    def __init__(
        self,
        any_orientation: Iterable[str] = (),
        *,
        epochs: int = 150,
        batch: int = 64,
        rate: float = 1e-2,
    ) -> None:
        if epochs < 1 or batch < 1:
            raise ValueError(f"epochs and batch must be at least 1, got {epochs} and {batch}")
        self.any_orientation = frozenset(any_orientation)
        self.epochs, self.batch, self.rate = epochs, batch, rate
        # Loaded here rather than in `fit`: a wrong or corrupt weights file
        # should fail before the harness has featurized anything. `load`
        # verifies embedder.WEIGHTS_SHA256.
        self.layers = embedder.load()

    def featurize(self, s: HandSample) -> np.ndarray:
        # `hagrid.canonical` is exactly what the embedder was pretrained on, z
        # zeroed and all: HaGRID's landmarks are 2-D, and `normalize`'s scale
        # is a 3-D distance, so keeping MediaPipe's image z here would shrink
        # every feature off the distribution the weights were fitted to.
        points = np.array([(x, y) for x, y, _ in s.image], dtype=np.float64)
        landmarks = hagrid.canonical(points, s.handedness)
        # shortcut: the palm's angles fall back to the image landmarks when a
        # sample has no world ones; image z is a relative depth, so the angles
        # are then only roughly right. Every .htrace in traces/ carries world
        # landmarks, so this is untested; upgrade it if a corpus without them
        # appears (arm D makes the same fallback for the same reason).
        angles = palm_angles(s.world if s.world is not None else s.image, s.handedness)
        flag = float(s.label in self.any_orientation)
        return np.concatenate([landmarks, angles, [flag]])

    def fit(self, X: np.ndarray, y: np.ndarray, *, seed: int) -> None:
        """Train the dense head from scratch. The embedder is only ever read."""
        X = np.asarray(X, dtype=np.float64)
        y = np.asarray(y, dtype=np.intp)
        if len(X) != len(y):
            raise ValueError(f"{len(X)} samples but {len(y)} labels")
        # An (0, 46) array passes every other check, then divides by zero below.
        if len(X) == 0:
            raise ValueError("no samples to train on")
        if y.min() < 0:
            raise ValueError(f"labels must not be negative, got {y.min()}")

        vectors, angles, randomise = self._parts(X)
        classes = int(y.max()) + 1
        rng = np.random.default_rng(seed)
        W = rng.standard_normal((HEAD_INPUTS, classes)) * np.sqrt(2.0 / HEAD_INPUTS)
        b = np.zeros(classes)
        moment = (np.zeros_like(W), np.zeros_like(b))
        velocity = (np.zeros_like(W), np.zeros_like(b))
        step = 0
        self.losses: list[float] = []

        inputs = np.concatenate([vectors, encode_angles(angles)], axis=1)
        for _ in range(self.epochs):
            # Redrawn every epoch, so an `orientation: any` pose is seen at
            # many arm angles rather than at one random one. Only those rows'
            # angle columns change, so the inputs are built once.
            if randomise.any():
                drawn = rng.uniform(
                    -ANGLE_LIMITS, ANGLE_LIMITS, size=(int(randomise.sum()), ANGLES)
                )
                inputs[randomise, embedder.EMBEDDER[-1] :] = encode_angles(drawn)

            order = rng.permutation(len(X))
            total = 0.0
            for start in range(0, len(order), self.batch):
                rows = order[start : start + self.batch]
                batch_inputs = inputs[rows]
                loss, gradient = focal_loss(batch_inputs @ W + b, y[rows])
                # A diverged head would otherwise be caught only by the
                # harness's finite check, with the weights already kept.
                if not np.isfinite(loss):
                    raise ValueError(f"loss became {loss} at step {step}; lower the rate")
                total += loss * len(rows)
                step += 1
                W = _adam(W, batch_inputs.T @ gradient, moment[0], velocity[0], step, self.rate)
                b = _adam(b, gradient.sum(axis=0), moment[1], velocity[1], step, self.rate)
            self.losses.append(total / len(X))
        self.head = (W, b)

    def predict_proba(self, X: np.ndarray) -> np.ndarray:
        """Softmax over the head: one column per pose in label order, then none."""
        W, b = self.head
        vectors, angles, _ = self._parts(np.asarray(X, dtype=np.float64))
        logits = np.concatenate([vectors, encode_angles(angles)], axis=1) @ W + b
        shifted = logits - logits.max(axis=1, keepdims=True)
        exponentials = np.exp(shifted)
        return exponentials / exponentials.sum(axis=1, keepdims=True)

    def _parts(self, X: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
        """Embed the landmarks; return them with the angles and the flag column."""
        if X.ndim != 2 or X.shape[1] != FEATURES:
            raise ValueError(f"expected an (n, {FEATURES}) array, got {X.shape}")
        vectors = embedder.embed(self.layers, X[:, :LANDMARK_FEATURES]).astype(np.float64)
        return vectors, X[:, LANDMARK_FEATURES:-1], X[:, -1] != 0.0
