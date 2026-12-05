"""Arm B: the frozen pretrained embedder with the palm's angles at the head.

**Synthetic data only.** No recorded corpus exists yet (that is TASK-009), so
every hand here is built by `_palm_hand` from a chosen palm rotation and a
chosen per-finger reach. The accuracies these tests assert are properties of
those arrays, not measurements of real poses, and say nothing about whether
arm B clears spike 5's pass bars.

`_palm_hand` builds a hand in the palm's own frame - fingers along +q0, the
palm normal along +q2 - and then rotates it into camera coordinates, so
`palm_angles` has an exactly known answer to recover rather than an eyeballed
one. The orientation tests give a sample the same `image` landmarks and
different `world` ones, which isolates the three angles from the shape: arm B
reads shape from the image landmarks and the angles from the world ones.
"""

from __future__ import annotations

import numpy as np
import pytest

from handos_research_poses import embedder
from handos_research_poses.arm_b import (
    ANGLES,
    FEATURES,
    GAMMA,
    HEAD_INPUTS,
    LANDMARK_FEATURES,
    ArmB,
    encode_angles,
    focal_loss,
    palm_angles,
)
from handos_research_poses.harness import (
    NONE,
    evaluate_split,
    label_order,
    leave_one_person_out,
    pooled_accuracy,
)
from handos_research_poses.htrace import HandSample, Landmarks
from handos_research_poses.normalize import LEFT, RIGHT

# Where each finger's knuckle sits across the palm, thumb to pinky, in the
# palm frame's q1. The four MCPs must run pinky-positive for the normal
# `(p5 - p0) x (p17 - p0)` to come out along +q2; see `palm_angles`.
ACROSS = (-0.7, -0.4, 0.0, 0.2, 0.5)
STRAIGHT = (1.0,) * 5


def _rotation(yaw: float, pitch: float, roll: float) -> np.ndarray:
    """Rz(yaw) Ry(pitch) Rx(roll), the Z-Y-X order `palm_angles` decomposes."""
    cz, sz = np.cos(yaw), np.sin(yaw)
    cy, sy = np.cos(pitch), np.sin(pitch)
    cx, sx = np.cos(roll), np.sin(roll)
    z = np.array([[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]])
    y = np.array([[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]])
    x = np.array([[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]])
    return z @ y @ x


def _palm_hand(
    reach: tuple[float, ...] = STRAIGHT,
    *,
    yaw: float = 0.0,
    pitch: float = 0.0,
    roll: float = 0.0,
) -> Landmarks:
    """21 landmarks: a hand of the given finger reaches at the given rotation.

    `reach[f]` is 1.0 for a straight finger and 0.0 for one curled into the
    palm, which is the only thing that distinguishes one pose from another
    here. The palm's three angles are exactly `(yaw, pitch, roll)`.
    """
    points = [(0.0, 0.0, 0.0)]  # the wrist, landmark 0
    for finger, (across, extent) in enumerate(zip(ACROSS, reach, strict=True)):
        # The thumb's chain starts near the wrist; the four fingers' MCPs are
        # the knuckles 5, 9, 13 and 17 that `normalize` and `palm_angles` read,
        # so they sit exactly on the palm plane at q0 = 1.
        base = 0.25 if finger == 0 else 1.0
        points.append((base, across, 0.0))
        for joint in (1, 2, 3):
            points.append(
                (
                    base + 0.3 * joint * extent,
                    across - 0.1 * joint * (finger == 0),
                    -0.3 * joint * (1.0 - extent),  # a curled finger folds in
                )
            )
    rotation = _rotation(yaw, pitch, roll)
    return tuple(tuple(float(v) for v in rotation.T @ np.asarray(p)) for p in points)


def _seen_as(hand: Landmarks, handedness: int) -> Landmarks:
    """The hand as the camera sees it for that handedness.

    A left hand doing a pose is the mirror image of a right hand doing it, so a
    fixture that only changes the `handedness` field would hand `normalize` and
    `palm_angles` a right hand to mirror and get the pose's angles back
    reflected - which silently merged thumb_up into thumb_down here.
    """
    return hand if handedness == RIGHT else tuple((-x, y, z) for x, y, z in hand)


# Five poses whose shapes differ only in which fingers are out, plus `none`.
POSES = {
    "test/open": STRAIGHT,
    "test/fist": (0.0, 0.0, 0.0, 0.0, 0.0),
    "test/point": (0.0, 1.0, 0.0, 0.0, 0.0),
    "test/peace": (0.0, 1.0, 1.0, 0.0, 0.0),
    "test/ring": (0.0, 0.0, 0.0, 1.0, 0.0),
    NONE: (0.5, 0.5, 0.5, 0.5, 0.5),
}
PEOPLE = ("person-a", "person-b", "person-c")


def _samples(per_pose: int = 8, *, seed: int = 0) -> tuple[list[HandSample], list[str]]:
    """One sample set and who each sample came from, for the harness's folds.

    A small per-person jitter on the reaches stands in for different hands; the
    palm rotation varies a little too, so the angles are not a constant.
    """
    rng = np.random.default_rng(seed)
    samples, people = [], []
    for label, reach in POSES.items():
        for i in range(per_pose):
            jitter = rng.normal(scale=0.04, size=len(reach))
            shaped = tuple(float(np.clip(r + j, 0.0, 1.0)) for r, j in zip(reach, jitter))
            hand = _palm_hand(
                shaped,
                yaw=float(rng.uniform(-0.3, 0.3)),
                pitch=float(rng.uniform(-0.3, 0.3)),
                roll=float(rng.uniform(-0.3, 0.3)),
            )
            seen = _seen_as(hand, i % 2)
            samples.append(
                HandSample(
                    image=seen,
                    world=seen,
                    handedness=i % 2,
                    t_us=i * 33_000,
                    label=label,
                )
            )
            people.append(PEOPLE[i % len(PEOPLE)])
    return samples, people


def _split(samples: list[HandSample]) -> tuple[list[HandSample], list[HandSample]]:
    train = [s for i, s in enumerate(samples) if i % 4]
    test = [s for i, s in enumerate(samples) if not i % 4]
    return train, test


# --- The palm's three angles ------------------------------------------------


@pytest.mark.parametrize(
    "angles",
    [(0.0, 0.0, 0.0), (0.7, 0.0, 0.0), (0.0, 0.5, 0.0), (0.0, 0.0, -1.1), (-0.9, 0.4, 2.0)],
)
def test_palm_angles_recover_a_known_rotation(angles):
    hand = _palm_hand(yaw=angles[0], pitch=angles[1], roll=angles[2])

    assert palm_angles(hand, RIGHT) == pytest.approx(np.array(angles), abs=1e-9)


def test_palm_angles_are_the_same_for_the_mirrored_left_hand():
    # `normalize` mirrors left hands so one recording serves both; the angles
    # follow the same convention, or thumb_up would differ by hand.
    hand = _palm_hand(yaw=0.4, pitch=-0.2, roll=0.9)
    mirrored = tuple((-x, y, z) for x, y, z in hand)

    assert palm_angles(mirrored, LEFT) == pytest.approx(palm_angles(hand, RIGHT), abs=1e-9)


def test_palm_angles_reject_a_hand_with_no_palm_plane():
    hand = list(_palm_hand())
    hand[17] = hand[5]  # pinky knuckle onto the index knuckle: no normal left
    with pytest.raises(ValueError, match="collinear"):
        palm_angles(tuple(hand), RIGHT)

    with pytest.raises(ValueError, match="21 landmarks"):
        palm_angles(tuple(_palm_hand()[:20]), RIGHT)


# --- Focal loss -------------------------------------------------------------


def test_focal_loss_gradient_matches_finite_differences():
    rng = np.random.default_rng(3)
    logits = rng.standard_normal((7, 4))
    y = np.arange(7) % 4
    _, gradient = focal_loss(logits, y)

    step = 1e-6
    for row in range(logits.shape[0]):
        for column in range(logits.shape[1]):
            before = logits[row, column]
            logits[row, column] = before + step
            up, _ = focal_loss(logits, y)
            logits[row, column] = before - step
            down, _ = focal_loss(logits, y)
            logits[row, column] = before
            measured = (up - down) / (2 * step)
            assert measured == pytest.approx(gradient[row, column], rel=1e-5, abs=1e-9)


def test_focal_loss_discounts_a_frame_already_classified_confidently():
    # The reason the doc asks for it: `none` outnumbers every pose, so the
    # many easy `none` frames must stop dominating the gradient.
    confident = np.array([[8.0, 0.0]])
    wrong = np.array([[0.0, 8.0]])
    y = np.array([0])

    easy_loss, easy_gradient = focal_loss(confident, y)
    hard_loss, hard_gradient = focal_loss(wrong, y)
    p_t = 1.0 / (1.0 + np.exp(-8.0))

    # Exactly cross-entropy times the (1 - p_t)^GAMMA focusing factor.
    assert easy_loss == pytest.approx(-((1 - p_t) ** GAMMA) * np.log(p_t))
    assert easy_loss < 1e-6 < hard_loss
    assert np.abs(easy_gradient).max() < np.abs(hard_gradient).max()


# --- Architecture and the frozen embedder -----------------------------------


def test_the_embedder_is_42_256_256_128_and_the_head_takes_it_plus_three_angles():
    arm = ArmB()

    assert embedder.EMBEDDER == (42, 256, 256, 128)
    assert [W.shape for W, _ in arm.layers] == [(42, 256), (256, 256), (256, 128)]
    assert LANDMARK_FEATURES == 42
    assert ANGLES == 3
    assert HEAD_INPUTS == 128 + 2 * 3  # each angle as a (sine, cosine) pair


def test_the_angle_encoding_closes_the_wrap_at_pi():
    # Without this a dense head cannot tell thumb_down rolled just under half a
    # turn from thumb_down rolled just over it, and scored 0.75 instead of 1.0.
    assert encode_angles(np.array([[np.pi, 0.0, 0.0]])) == pytest.approx(
        encode_angles(np.array([[-np.pi, 0.0, 0.0]])), abs=1e-12
    )
    assert encode_angles(np.zeros((1, ANGLES)))[0] == pytest.approx([0.0, 0.0, 0.0, 1.0, 1.0, 1.0])


def test_the_embedder_weights_are_byte_identical_after_training_the_head():
    samples, _ = _samples(per_pose=4)
    arm = ArmB(epochs=5)
    before = [(W.copy(), b.copy()) for W, b in arm.layers]

    labels = label_order(samples)
    X = np.stack([arm.featurize(s) for s in samples])
    y = np.array([labels.index(s.label) for s in samples])
    arm.fit(X, y, seed=0)

    for (W, b), (W_before, b_before) in zip(arm.layers, before, strict=True):
        assert np.array_equal(W, W_before)  # frozen: not merely close
        assert np.array_equal(b, b_before)


def test_construction_verifies_the_recorded_checksum(monkeypatch):
    # The real file is checked against embedder.WEIGHTS_SHA256 every time an
    # ArmB is built; standing in a wrong digest is how a swapped weights file
    # is simulated without writing one.
    assert ArmB().layers  # the shipped file passes
    monkeypatch.setattr(embedder, "digest", lambda *a, **k: "0" * 64)
    with pytest.raises(ValueError, match="SHA-256 mismatch"):
        ArmB()


def test_the_palm_angles_never_reach_the_embedder():
    shape = _palm_hand((0.0, 1.0, 0.0, 0.0, 0.0))
    arm = ArmB()
    rows = np.stack(
        [
            arm.featurize(HandSample(shape, _palm_hand(yaw=yaw), RIGHT, 0, "test/point"))
            for yaw in (-1.0, 0.0, 1.0)
        ]
    )
    vectors, angles, _ = arm._parts(rows)

    # Same shape, three different arm angles: the embedding cannot tell them
    # apart, which is the doc's "the embedder sees shape only".
    assert np.array_equal(rows[:, :LANDMARK_FEATURES], np.tile(rows[0, :LANDMARK_FEATURES], (3, 1)))
    assert vectors.shape == (3, 128)
    assert np.array_equal(vectors, np.tile(vectors[0], (3, 1)))
    assert angles[:, 0] == pytest.approx([-1.0, 0.0, 1.0], abs=1e-9)


def test_featurize_returns_the_42_landmarks_the_angles_and_the_flag():
    sample = HandSample(_palm_hand(), _palm_hand(), RIGHT, 0, "test/open")
    kept = ArmB().featurize(sample)
    randomised = ArmB(any_orientation=["test/open"]).featurize(sample)

    assert kept.shape == (FEATURES,)
    assert kept[-1] == 0.0  # orientation: kept
    assert randomised[-1] == 1.0  # orientation: any
    assert kept[:-1] == pytest.approx(randomised[:-1])


# --- Under the R4 harness ---------------------------------------------------


def test_arm_b_runs_under_the_harness_and_reports_held_out_accuracy():
    samples, _ = _samples()
    train, test = _split(samples)

    result = evaluate_split(ArmB(), train, test, seed=0)

    assert result.arm == "B"
    assert result.labels == (*sorted(POSES.keys() - {NONE}), NONE)
    assert result.n_train == len(train) and result.n_test == len(test)
    assert result.fit_seconds > 0.0
    # Synthetic shapes, so this is a smoke test of the pipeline, not a result.
    assert result.accuracy > 0.8


def test_arm_b_reports_leave_one_person_out_accuracy():
    samples, people = _samples()

    folds = leave_one_person_out(ArmB(), samples, people, seed=0)

    assert sorted(folds) == sorted(PEOPLE)
    assert all(fold.arm == "B" for fold in folds.values())
    assert 0.0 <= pooled_accuracy(folds) <= 1.0
    assert pooled_accuracy(folds) > 0.8  # again synthetic, not a measurement


def test_predict_proba_has_one_column_per_pose_then_none_and_sums_to_one():
    samples, _ = _samples(per_pose=4)
    labels = label_order(samples)
    arm = ArmB(epochs=20)
    X = np.stack([arm.featurize(s) for s in samples])
    y = np.array([labels.index(s.label) for s in samples])
    arm.fit(X, y, seed=0)

    proba = arm.predict_proba(X)

    assert proba.shape == (len(samples), len(labels))
    assert labels[-1] == NONE
    assert np.isfinite(proba).all()
    assert proba.sum(axis=1) == pytest.approx(1.0)
    assert (proba >= 0.0).all()


def test_training_is_reproducible_from_a_fixed_seed():
    samples, _ = _samples(per_pose=4)
    labels = label_order(samples)
    arm = ArmB(epochs=10)
    X = np.stack([arm.featurize(s) for s in samples])
    y = np.array([labels.index(s.label) for s in samples])

    arm.fit(X, y, seed=4)
    first, losses = arm.predict_proba(X), arm.losses
    arm.fit(X, y, seed=4)
    again, repeated = arm.predict_proba(X), arm.losses
    arm.fit(X, y, seed=5)
    other = arm.predict_proba(X)

    assert losses == repeated
    assert np.array_equal(first, again)  # a trace must replay to the same events
    assert not np.array_equal(first, other)


def test_fit_rejects_input_it_cannot_learn_from():
    arm = ArmB(epochs=2)
    X = np.zeros((4, FEATURES))
    with pytest.raises(ValueError, match=f"\\(n, {FEATURES}\\)"):
        arm.fit(X[:, :10], np.arange(4), seed=0)
    with pytest.raises(ValueError, match="samples but"):
        arm.fit(X, np.arange(2), seed=0)
    with pytest.raises(ValueError, match="no samples"):
        arm.fit(X[:0], np.arange(0), seed=0)
    with pytest.raises(ValueError, match="negative"):
        arm.fit(X, np.full(4, -1), seed=0)
    with pytest.raises(ValueError, match="at least 1"):
        ArmB(epochs=0)


# --- Orientation: `any` against `kept` --------------------------------------

# One shape, two poses that differ only in how the arm is held: the doc's
# `thumb_up` against `thumb_down`. Nothing in the 42 landmark features can
# separate them, so only the angles at the head can.
THUMB = (1.0, 0.0, 0.0, 0.0, 0.0)
UP, DOWN = 0.0, np.pi


def _oriented(
    label: str,
    roll: float,
    count: int,
    rng: np.random.Generator,
    shape: tuple[float, ...] = THUMB,
) -> list[HandSample]:
    """`count` samples of one shape, held at one arm angle plus a little jitter."""
    return [
        HandSample(
            image=_seen_as(_palm_hand(shape), i % 2),
            world=_seen_as(_palm_hand(shape, roll=roll + float(rng.uniform(-0.2, 0.2))), i % 2),
            handedness=i % 2,
            t_us=i * 33_000,
            label=label,
        )
        for i in range(count)
    ]


def test_orientation_kept_separates_thumb_up_from_thumb_down():
    rng = np.random.default_rng(0)
    train = (
        _oriented("test/thumb_up", UP, 12, rng)
        + _oriented("test/thumb_down", DOWN, 12, rng)
        + _oriented(NONE, UP, 12, rng, shape=POSES[NONE])
    )
    test = _oriented("test/thumb_up", UP, 6, rng) + _oriented("test/thumb_down", DOWN, 6, rng)

    # Nothing but the angles distinguishes the two: same image landmarks.
    arm = ArmB()
    assert arm.featurize(train[0])[:LANDMARK_FEATURES] == pytest.approx(
        arm.featurize(train[12])[:LANDMARK_FEATURES]
    )

    result = evaluate_split(ArmB(), train, test, seed=0)
    assert result.accuracy == pytest.approx(1.0)


def test_orientation_any_matches_at_an_arm_angle_it_was_never_recorded_at():
    rng = np.random.default_rng(1)
    train = _oriented("test/wave", UP, 16, rng) + _oriented(NONE, UP, 16, rng, shape=POSES[NONE])
    # Recorded at one arm angle, tested half a turn away.
    test = _oriented("test/wave", DOWN, 12, rng)

    result = evaluate_split(ArmB(any_orientation=["test/wave"]), train, test, seed=0)

    assert result.accuracy == pytest.approx(1.0)


def test_orientation_any_makes_the_score_independent_of_the_arm_angle():
    # Two poses of one shape, told apart only by the arm angle. Keeping the
    # angles is what lets the head separate them at all, so this is the
    # sharpest setting in which to ask whether randomising them worked.
    rng = np.random.default_rng(1)
    train = (
        _oriented("test/wave", UP, 16, rng)
        + _oriented("test/wave_down", DOWN, 16, rng)
        + _oriented(NONE, UP, 16, rng, shape=POSES[NONE])
    )
    labels = label_order(train)
    wave = labels.index("test/wave")

    arms = {
        "any": ArmB(["test/wave", "test/wave_down"]),  # both recorded orientation: any
        "kept": ArmB(),
    }
    for arm in arms.values():
        X = np.stack([arm.featurize(s) for s in train])
        arm.fit(X, np.array([labels.index(s.label) for s in train]), seed=0)

    # The one shape swept through a whole turn of the arm.
    probe = np.stack(
        [
            arms["kept"].featurize(
                HandSample(_palm_hand(THUMB), _palm_hand(THUMB, roll=roll), RIGHT, 0, "test/wave")
            )
            for roll in np.linspace(-np.pi, np.pi, 13)
        ]
    )
    scores = {name: arm.predict_proba(probe)[:, wave] for name, arm in arms.items()}

    # Kept, the score sweeps 0.20 to 0.80 as the arm turns, the two poses being
    # a half turn apart; randomised, it barely moves.
    assert np.ptp(scores["any"]) < 0.1
    assert np.ptp(scores["kept"]) > 0.5
    assert scores["kept"].argmax() == len(probe) // 2  # highest at the recorded angle
