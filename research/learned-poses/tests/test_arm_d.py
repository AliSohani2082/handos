"""Arm D: the port of crates/handos-hands/src/features.rs's `extension`/`pose`.

`test_extension_matches_the_rust_formula_at_known_angles` checks the ported
formula against angles worked out by hand (not against Rust, which this
container cannot build - see CONTRIBUTING.md's note on the herdr pod), so the
transcription is verified independently rather than guessed.

`test_rule_*` builds whole hands with an exact, chosen joint angle per
finger (see `_hand`), so each expected bucket is derived from the Rust
formula applied to a known angle, not from eyeballing a pose.
"""

import math

import numpy as np
import pytest

from handos_research_poses.arm_d import ArmD, extension, extensions, rule
from handos_research_poses.harness import NONE, evaluate_split, label_order
from handos_research_poses.htrace import HandSample, Landmarks


def _finger_world(finger_angle_deg: float, offset_x: float) -> list[tuple[float, float, float]]:
    """MCP, knuckle (the joint `extension` measures), DIP and TIP for one finger.

    The knuckle sits at the origin plus `offset_x`; the MCP is one unit along
    `u`, and the DIP is one unit along the vector at `finger_angle_deg` from
    `u` - so the joint angle `extension` measures is exactly `finger_angle_deg`
    by construction, independent of this helper's geometry.
    """
    knuckle = (offset_x, 1.0, 0.0)
    theta = math.radians(finger_angle_deg)
    u = (0.0, -1.0, 0.0)
    v = (math.sin(theta), -math.cos(theta), 0.0)
    mcp = tuple(k + c for k, c in zip(knuckle, u, strict=True))
    dip = tuple(k + c for k, c in zip(knuckle, v, strict=True))
    tip = tuple(k + 2 * c for k, c in zip(knuckle, v, strict=True))
    return [mcp, knuckle, dip, tip]


def _hand(angles_deg: tuple[float, float, float, float, float]) -> Landmarks:
    """A 21-point world hand with each finger's joint bent to its given angle."""
    points: list[tuple[float, float, float]] = [(0.0, 0.0, 0.0)]  # wrist
    for finger, angle in enumerate(angles_deg):
        points.extend(_finger_world(angle, offset_x=finger * 0.5))
    return tuple(points)


STRAIGHT, BENT, HALF = 180.0, 90.0, 125.0  # 125 deg -> extension 0.5, the test/none midpoint


def test_extension_matches_the_rust_formula_at_known_angles():
    # Same points scheme as `_hand`, angles picked so the expected
    # `extension` is exact: (angle - 90) / 70, clamped to [0, 1].
    hand = _hand((STRAIGHT, BENT, 160.0, 0.0, STRAIGHT))
    assert extension(hand, 0) == pytest.approx(1.0)  # 180 deg: past the 160 deg ceiling
    assert extension(hand, 1) == pytest.approx(0.0)  # 90 deg: at the floor
    assert extension(hand, 2) == pytest.approx(1.0)  # 160 deg: exactly the ceiling
    assert extension(hand, 3) == pytest.approx(0.0)  # 0 deg: past the floor, still clamped


def test_extension_is_none_on_a_degenerate_joint():
    hand = _hand((STRAIGHT,) * 5)
    degenerate = list(hand)
    degenerate[2] = degenerate[1]  # knuckle coincides with the MCP: zero-length vector
    assert extension(tuple(degenerate), 0) is None


def test_rule_open_hand_is_open():
    assert rule(np.array([1.0, 1.0, 1.0, 1.0, 1.0])) == ("open", pytest.approx(1.0))


def test_rule_closed_fist_is_fist():
    # Thumb included for realism but irrelevant: Rust's fist score skips it.
    assert rule(np.array([0.0, 0.0, 0.0, 0.0, 0.0])) == ("fist", pytest.approx(1.0))


def test_rule_thumb_up_reads_as_fist_because_fist_ignores_the_thumb():
    # crates/handos-hands/src/features.rs: Pose::Fist folds over `Finger::ALL[1..]`,
    # which drops the thumb. A straight thumb with the other four fingers
    # curled is indistinguishable from a plain fist under that rule.
    assert rule(np.array([1.0, 0.0, 0.0, 0.0, 0.0])) == ("fist", pytest.approx(1.0))


def test_rule_point_and_peace_and_relaxed_hands_are_other():
    point = np.array([0.0, 1.0, 0.0, 0.0, 0.0])
    peace = np.array([0.0, 1.0, 1.0, 0.0, 0.0])
    relaxed = np.array([0.5, 0.5, 0.5, 0.5, 0.5])
    assert rule(point)[0] == "other"
    assert rule(peace)[0] == "other"
    assert rule(relaxed)[0] == "other"


def test_rule_is_other_when_an_extension_is_missing():
    assert rule(np.array([1.0, 1.0, np.nan, 1.0, 1.0])) == ("other", 0.0)


# Five canonical poses plus `none`, each hand built to the exact angle the
# rule's Rust source cares about (see `_hand`/`_finger_world`).
POSES = {
    "test/open": (STRAIGHT, STRAIGHT, STRAIGHT, STRAIGHT, STRAIGHT),
    "test/fist": (BENT, BENT, BENT, BENT, BENT),
    "test/point": (BENT, STRAIGHT, BENT, BENT, BENT),
    "test/peace": (BENT, STRAIGHT, STRAIGHT, BENT, BENT),
    "test/thumb_up": (STRAIGHT, BENT, BENT, BENT, BENT),
    NONE: (HALF, HALF, HALF, HALF, HALF),
}

# What crates/handos-hands/src/features.rs's rule decides for each pose above:
# open and fist are the only two outcomes it can name; thumb_up collapses into
# fist (the thumb is excluded from the fist score); everything else is other.
EXPECTED_BUCKET = {
    "test/open": "open",
    "test/fist": "fist",
    "test/point": "other",
    "test/peace": "other",
    "test/thumb_up": "fist",
    NONE: "other",
}


def _samples(per_pose: int = 6) -> list[HandSample]:
    samples = []
    for label, angles in POSES.items():
        for i in range(per_pose):
            samples.append(
                HandSample(
                    image=_hand(angles),
                    world=_hand(angles),
                    handedness=i % 2,
                    t_us=i * 33_000,
                    label=label,
                )
            )
    return samples


def test_arm_d_featurize_returns_the_five_extension_values():
    sample = _samples(per_pose=1)[0]
    ext = ArmD().featurize(sample)
    assert ext.shape == (5,)
    assert ext.dtype == np.float64


def test_arm_d_predictions_match_the_rust_rule_on_the_shared_fixture():
    samples = _samples()
    train = [s for i, s in enumerate(samples) if i % 3]
    test = [s for i, s in enumerate(samples) if not i % 3]
    labels = label_order(samples)

    arm = ArmD()
    X_train = np.stack([arm.featurize(s) for s in train])
    y_train = np.array([labels.index(s.label) for s in train])
    arm.fit(X_train, y_train, seed=0)

    X_test = np.stack([arm.featurize(s) for s in test])
    proba = arm.predict_proba(X_test)
    predicted = [labels[i] for i in proba.argmax(axis=1)]

    for sample, predicted_label in zip(test, predicted, strict=True):
        bucket, _ = rule(arm.featurize(sample))
        assert bucket == EXPECTED_BUCKET[sample.label]
        # The rule only names open/fist/other, so it can only promise the
        # *bucket* is right, not the label: "other" is shared by point,
        # peace and none, and "fist" is shared by fist and thumb_up (the
        # fist score skips the thumb), so those pairs are genuinely tied
        # and ArmD breaks the tie by label order - that is the baseline's
        # limitation, not a bug in the port.
        assert EXPECTED_BUCKET[predicted_label] == bucket


def test_arm_d_does_not_divide_by_zero_when_a_bucket_was_never_learned():
    # Train only on fist and none: no column ever learns the "open" bucket.
    arm = ArmD()
    X_train = np.stack([_hand((BENT,) * 5), _hand((HALF,) * 5)])
    arm.fit(X_train, np.array([0, 1]), seed=0)

    open_hand = _hand((STRAIGHT,) * 5)
    proba = arm.predict_proba(np.stack([extensions(open_hand)]))

    assert proba.shape == (1, 2)
    assert np.isfinite(proba).all()
    assert proba.sum() == pytest.approx(0.0)  # no column could claim this "open" row


def test_arm_d_satisfies_the_arm_protocol():
    samples = _samples()
    train = [s for i, s in enumerate(samples) if i % 3]
    test = [s for i, s in enumerate(samples) if not i % 3]

    result = evaluate_split(ArmD(), train, test, seed=0)

    assert result.arm == "D"
    assert result.labels[-1] == NONE
    # open and fist are exactly what the Rust rule can recognise; the rest
    # (point, peace, thumb_up collapsing into fist, none) drag accuracy down,
    # which is the point of a baseline the learned arms must beat.
    assert 0.0 < result.accuracy < 1.0
