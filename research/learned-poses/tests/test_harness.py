"""Harness tests on synthetic hands.

There is no recorded pose corpus yet (that is TASK-009), so every sample here
is generated: plausible 21-landmark hands, not real MediaPipe output. These
tests check the harness plumbing - splits, folds, timing, reproducibility and
the shape contract - and say nothing about how well any arm recognises a pose.
"""

import numpy as np
import pytest

from handos_research_poses.harness import (
    NONE,
    Evaluation,
    evaluate_split,
    label_order,
    leave_one_person_out,
    pooled_accuracy,
)
from handos_research_poses.htrace import HandSample, Landmarks
from handos_research_poses.normalize import LEFT, RIGHT, normalize

# Curl per finger (thumb to pinky), 0 straight and 1 folded to the palm.
POSES = {
    "test/fist": (0.9, 0.9, 0.9, 0.9, 0.9),
    "test/open": (0.0, 0.0, 0.0, 0.0, 0.0),
    "test/point": (0.8, 0.0, 0.9, 0.9, 0.9),
    NONE: (0.4, 0.5, 0.4, 0.5, 0.4),
}


def _hand(curls: tuple[float, ...]) -> Landmarks:
    """A plausible right hand: wrist, then five fingers of four points each."""
    points = [(0.0, 0.0, 0.5)]
    for finger, curl in enumerate(curls):
        x = -0.10 + 0.06 * finger
        for joint in range(4):
            reach = 0.12 * (joint + 1)
            points.append((x, 0.40 + reach * (1.0 - curl), 0.5 + 0.2 * reach * curl))
    return tuple(points)


def corpus(
    people: tuple[str, ...] = ("ali",), per_pose: int = 12, seed: int = 0
) -> tuple[list[HandSample], list[str]]:
    """Synthetic samples plus the person each one came from.

    Each person curls their fingers slightly differently, which is what
    leave-one-person-out has to generalise over.
    """
    rng = np.random.default_rng(seed)
    samples: list[HandSample] = []
    who: list[str] = []
    for i, person in enumerate(people):
        for label, curls in POSES.items():
            for _ in range(per_pose):
                jitter = rng.normal(scale=0.02, size=5)
                curled = tuple(
                    float(np.clip(c + 0.04 * i + j, 0.0, 1.0))
                    for c, j in zip(curls, jitter, strict=True)
                )
                samples.append(
                    HandSample(
                        image=_hand(curled),
                        world=None,
                        handedness=RIGHT if len(samples) % 2 else LEFT,
                        t_us=len(samples) * 33_000,
                        label=label,
                    )
                )
                who.append(person)
    return samples, who


class CentroidArm:
    """Nearest centroid on the normalized landmarks: enough of an arm to drive
    the harness, and none of the arms spike 5 actually compares."""

    name = "centroid"

    def featurize(self, s: HandSample) -> np.ndarray:
        return np.asarray(normalize(s.image, s.handedness), dtype=np.float64).ravel()

    def fit(self, X: np.ndarray, y: np.ndarray, *, seed: int) -> None:
        rng = np.random.default_rng(seed)
        self._centroids = np.stack([X[y == k].mean(axis=0) for k in range(int(y.max()) + 1)])
        # The seed has to reach the model, or the reproducibility test passes
        # for an arm that simply ignores it.
        self._centroids += rng.normal(scale=1e-6, size=self._centroids.shape)

    def predict_proba(self, X: np.ndarray) -> np.ndarray:
        distance = np.linalg.norm(X[:, None, :] - self._centroids[None, :, :], axis=2)
        weight = np.exp(-distance)
        return weight / weight.sum(axis=1, keepdims=True)


def fixed_split(samples: list[HandSample]) -> tuple[list[HandSample], list[HandSample]]:
    """Every fourth sample is held out; no shuffling, so the split never moves."""
    test = samples[::4]
    train = [s for i, s in enumerate(samples) if i % 4]
    return train, test


def test_label_order_sorts_poses_and_puts_none_last():
    samples, _ = corpus()
    assert label_order(samples) == ("test/fist", "test/open", "test/point", NONE)


def test_evaluate_split_reports_held_out_accuracy_and_retrain_time():
    train, test = fixed_split(corpus()[0])
    result = evaluate_split(CentroidArm(), train, test, seed=7)

    assert isinstance(result, Evaluation)
    assert result.arm == "centroid"
    assert result.labels[-1] == NONE
    assert (result.n_train, result.n_test) == (len(train), len(test))
    assert 0.0 <= result.accuracy <= 1.0
    assert result.accuracy > 0.9  # synthetic poses are easy; this only proves scoring works
    assert result.fit_seconds > 0.0


def probabilities(arm: CentroidArm, samples: list[HandSample]) -> np.ndarray:
    return arm.predict_proba(np.stack([arm.featurize(s) for s in samples]))


def test_same_seed_gives_identical_results():
    train, test = fixed_split(corpus()[0])
    first, second, other = CentroidArm(), CentroidArm(), CentroidArm()

    one = evaluate_split(first, train, test, seed=7)
    two = evaluate_split(second, train, test, seed=7)
    evaluate_split(other, train, test, seed=8)

    assert one.accuracy == two.accuracy
    assert np.array_equal(probabilities(first, test), probabilities(second, test))
    # Without this the test would also pass for an arm that ignores the seed.
    assert not np.array_equal(probabilities(first, test), probabilities(other, test))


def test_leave_one_person_out_holds_out_each_person():
    samples, people = corpus(("ali", "bea", "cyd"), per_pose=8)
    folds = leave_one_person_out(CentroidArm(), samples, people, seed=7)

    assert sorted(folds) == ["ali", "bea", "cyd"]
    for person, result in folds.items():
        assert result.n_test == people.count(person)
        assert result.n_train == len(samples) - result.n_test
    assert pooled_accuracy(folds) == pytest.approx(
        sum(r.accuracy * r.n_test for r in folds.values()) / len(samples)
    )

    again = leave_one_person_out(CentroidArm(), samples, people, seed=7)
    assert [(p, r.accuracy) for p, r in again.items()] == [
        (p, r.accuracy) for p, r in folds.items()
    ]


def test_wrong_probability_shape_is_rejected():
    class ShortArm(CentroidArm):
        name = "short"

        def predict_proba(self, X: np.ndarray) -> np.ndarray:
            return super().predict_proba(X)[:, :-1]  # drops the none column

    train, test = fixed_split(corpus()[0])
    with pytest.raises(ValueError, match="then none"):
        evaluate_split(ShortArm(), train, test, seed=7)


def test_probabilities_that_are_not_finite_are_rejected():
    class DivergedArm(CentroidArm):
        name = "diverged"

        def predict_proba(self, X: np.ndarray) -> np.ndarray:
            return np.full((len(X), len(self._centroids)), np.nan)

    train, test = fixed_split(corpus()[0])
    with pytest.raises(ValueError, match="not finite"):
        evaluate_split(DivergedArm(), train, test, seed=7)


def test_label_only_in_the_test_set_is_rejected():
    samples, _ = corpus()
    train = [s for s in samples if s.label != "test/point"]
    test = [s for s in samples if s.label == "test/point"]
    with pytest.raises(ValueError, match="test/point"):
        evaluate_split(CentroidArm(), train, test, seed=7)


def test_empty_set_is_rejected():
    samples, _ = corpus()
    with pytest.raises(ValueError, match="test set is empty"):
        evaluate_split(CentroidArm(), samples, [], seed=7)
