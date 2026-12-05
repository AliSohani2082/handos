"""A small synthetic stand-in for a HaGRID split, so no test needs the network.

The real annotations are a 719 MB download and are not redistributed here, so
the shape of the data is reproduced rather than the data: files named and
structured exactly as `hagrid.fetch` caches them, holding plausible hands whose
finger extensions differ per gesture, so a classifier can actually learn them.
"""

from __future__ import annotations

import json
from pathlib import Path

import numpy as np
import pytest

from handos_research_poses import hagrid

SPLIT = "tiny"
PEOPLE = ("person-a", "person-b", "person-c")
IMAGES = 4  # images per gesture file, each holding a gesture hand and a resting one
# One extension per finger per gesture, fixed: each gesture a distinct shape.
BENDS = np.random.default_rng(7).uniform(0.2, 1.0, size=(len(hagrid.GESTURES), 5))


def hand(gesture: int, rng: np.random.Generator) -> list[list[float]]:
    """21 MediaPipe image landmarks: wrist, then four joints of each finger."""
    points = [(0.5, 0.5)]
    for finger in range(5):
        root = (0.5 + 0.03 * (finger - 2), 0.42)
        reach = BENDS[gesture][finger]
        for joint in range(4):
            along = (joint + 1) / 4
            points.append((root[0] + 0.01 * along * (finger - 2), root[1] - 0.2 * reach * along))
    jittered = np.asarray(points) + rng.normal(scale=0.002, size=(hagrid.LANDMARKS, 2))
    return jittered.tolist()


def write_split(cache: Path, split: str = SPLIT, *, seed: int = 0) -> Path:
    """Write the 19 class files `hagrid.fetch` would have downloaded."""
    cache.mkdir(parents=True, exist_ok=True)
    rng = np.random.default_rng(seed)
    resting = hagrid.GESTURES.index("no_gesture")
    for gesture, name in enumerate(hagrid.GESTURES):
        entries = {
            f"{name}-{image}": {
                "labels": [name, "no_gesture"],
                "hand_landmarks": [hand(gesture, rng), hand(resting, rng)],
                "user_id": PEOPLE[image % len(PEOPLE)],
                "meta": {"age": [30.0]},
            }
            for image in range(IMAGES)
        }
        (cache / f"{split}-{name}.json").write_text(json.dumps(entries))
    return cache


@pytest.fixture
def tiny_split(tmp_path: Path) -> hagrid.Split:
    """A loaded split of 114 samples: 19 gestures, 3 hands each, both chiralities."""
    return hagrid.load_split(SPLIT, cache=write_split(tmp_path), per_class=3, seed=1)
