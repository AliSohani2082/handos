"""The shared Arm protocol and the evaluation harness every spike 5 arm runs under.

The arms are the four classifier inputs of spike 5, listed in
docs/design/04-specs/01-tracking-and-gestures.md, section "Learned poses":
A joint angles, B the pretrained embedder, C the wrist-fixed frame, D today's
extension rules. Each arm implements `Arm` and nothing else, so the harness
measures all four the same way.

Spike 5 has four pass bars (docs/design/05-roadmap.md, "Risk spikes"): 95% or
more held-out accuracy, 85% or more on other people, at most 1 false activation
per hour, and retraining in 2 s or less. This harness produces the first
(`evaluate_split`), the second (`leave_one_person_out`) and the fourth
(`Evaluation.fit_seconds`); false activations per hour come later, from
recordings of desk work.

Pure, no I/O: samples come from `htrace.read_htrace_segment`, so every result
is reproducible from recorded traces alone.
"""

import time
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from typing import Protocol

import numpy as np

from handos_research_poses.htrace import HandSample

NONE = "none"


class Arm(Protocol):
    """One classifier input under test in spike 5.

    Agreed with Ali and implemented by four separate tasks: do not change the
    signatures. Each arm normalizes inside `featurize` (see `normalize`),
    because what to feed the classifier is the question the spike answers.
    """

    name: str

    def featurize(self, s: HandSample) -> np.ndarray: ...

    def fit(self, X: np.ndarray, y: np.ndarray, *, seed: int) -> None: ...

    # One column per pose in label order, then a final "none" column.
    def predict_proba(self, X: np.ndarray) -> np.ndarray: ...


@dataclass(frozen=True)
class Evaluation:
    """What one train-and-test run of an arm produced."""

    arm: str
    labels: tuple[str, ...]
    accuracy: float
    # Wall clock of this arm's fit() in Python, which bounds nothing by itself:
    # the 2 s pass bar is for the head retrained in a release build.
    fit_seconds: float
    n_train: int
    n_test: int


def label_order(samples: Iterable[HandSample]) -> tuple[str, ...]:
    """The column order of `predict_proba`: pose labels sorted, then "none".

    The "none" column is always present, even for a sample set that holds no
    "none" frames; an arm infers its column count from `y`, so train on a
    sample set that has them, as recorded sets do.
    """
    poses = sorted({s.label for s in samples} - {NONE})
    return (*poses, NONE)


def evaluate_split(
    arm: Arm, train: Sequence[HandSample], test: Sequence[HandSample], *, seed: int
) -> Evaluation:
    """Train `arm` on `train`, report its accuracy on the held-out `test`."""
    return _evaluate(arm, label_order([*train, *test]), train, test, seed=seed)


def leave_one_person_out(
    arm: Arm, samples: Sequence[HandSample], people: Sequence[str], *, seed: int
) -> dict[str, Evaluation]:
    """Test on one person at a time, having trained on all the others.

    `people[i]` names whose hand `samples[i]` is; the .htrace segments carry no
    person, so the caller says which recording came from whom. This is how the
    "85% or more on other people" bar is measured.
    """
    pairs = list(zip(samples, people, strict=True))
    labels = label_order(samples)
    return {
        person: _evaluate(
            arm,
            labels,
            [s for s, p in pairs if p != person],
            [s for s, p in pairs if p == person],
            seed=seed,
        )
        for person in sorted(set(people))
    }


def pooled_accuracy(folds: Mapping[str, Evaluation]) -> float:
    """Accuracy over every fold's test frames together, weighted by fold size."""
    total = sum(e.n_test for e in folds.values())
    if total == 0:
        raise ValueError("no test samples across folds")
    return sum(e.accuracy * e.n_test for e in folds.values()) / total


def _evaluate(
    arm: Arm,
    labels: tuple[str, ...],
    train: Sequence[HandSample],
    test: Sequence[HandSample],
    *,
    seed: int,
) -> Evaluation:
    X_train, y_train = _arrays(arm, labels, train, "train")
    X_test, y_test = _arrays(arm, labels, test, "test")
    # A pose the arm never trained on cannot be predicted at all, and would
    # otherwise show up as a quietly lower accuracy.
    unseen = sorted(set(y_test.tolist()) - set(y_train.tolist()))
    if unseen:
        raise ValueError(
            "labels in the test set but not the training set: "
            + ", ".join(labels[i] for i in unseen)
        )

    start = time.perf_counter()
    arm.fit(X_train, y_train, seed=seed)
    fit_seconds = time.perf_counter() - start

    proba = np.asarray(arm.predict_proba(X_test))
    expected = (len(test), len(labels))
    if proba.shape != expected:
        raise ValueError(
            f"{arm.name}.predict_proba returned {proba.shape}, expected {expected}: "
            "one column per pose in label order, then none"
        )
    # argmax on a row of NaN silently returns column 0, so a diverged head
    # would otherwise report a plausible accuracy instead of failing.
    if not np.isfinite(proba).all():
        raise ValueError(f"{arm.name}.predict_proba returned values that are not finite")
    accuracy = float(np.mean(proba.argmax(axis=1) == y_test))
    return Evaluation(arm.name, labels, accuracy, fit_seconds, len(train), len(test))


def _arrays(
    arm: Arm, labels: tuple[str, ...], samples: Sequence[HandSample], which: str
) -> tuple[np.ndarray, np.ndarray]:
    if not samples:
        raise ValueError(f"the {which} set is empty")
    index = {label: i for i, label in enumerate(labels)}
    X = np.stack([np.asarray(arm.featurize(s), dtype=np.float64) for s in samples])
    y = np.array([index[s.label] for s in samples], dtype=np.intp)
    return X, y
