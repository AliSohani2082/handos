import json

import numpy as np
import pytest
from conftest import IMAGES, PEOPLE, SPLIT, hand, write_split

from handos_research_poses import hagrid
from handos_research_poses.normalize import LEFT, RIGHT

# Nothing here reaches the network: every split is written locally first, and
# `fetch` only downloads the class files that are missing from its cache.

RESTING = hagrid.GESTURES.index("no_gesture")


def a_hand(gesture: int = 0) -> np.ndarray:
    return np.asarray(hand(gesture, np.random.default_rng(3)))


def test_canonical_ignores_where_the_hand_is_and_how_big_it_looks():
    points = a_hand()
    moved = points * 0.37 + np.array([0.2, -0.4])
    assert hagrid.canonical(points, RIGHT) == pytest.approx(
        hagrid.canonical(moved, RIGHT), abs=1e-5
    )


def test_canonical_mirrors_a_left_hand_onto_the_right_hand_frame():
    points = a_hand()
    mirrored = points * np.array([-1.0, 1.0])
    assert hagrid.canonical(points, LEFT) == pytest.approx(
        hagrid.canonical(mirrored, RIGHT), abs=1e-5
    )
    assert hagrid.canonical(points, LEFT) != pytest.approx(hagrid.canonical(points, RIGHT))


def test_canonical_rejects_a_degenerate_hand():
    with pytest.raises(ValueError, match="degenerate"):
        hagrid.canonical(np.zeros((hagrid.LANDMARKS, 2)), RIGHT)


def test_hands_pairs_each_label_with_its_own_landmarks(tmp_path):
    path = tmp_path / "entries.json"
    path.write_text(
        json.dumps(
            {
                "two-hands": {
                    "labels": ["palm", "no_gesture"],
                    "hand_landmarks": [hand(0, np.random.default_rng(1)), hand(1, np.random.default_rng(2))],
                    "user_id": "person-a",
                },
                "not-one-of-the-19": {
                    "labels": ["hand_heart"],
                    "hand_landmarks": [hand(0, np.random.default_rng(3))],
                    "user_id": "person-b",
                },
                "localised-nothing": {
                    "labels": ["palm"],
                    "hand_landmarks": None,
                    "user_id": "person-c",
                },
                "short-landmarks": {
                    "labels": ["palm"],
                    "hand_landmarks": [[[0.1, 0.2]] * 5],
                    "user_id": "person-d",
                },
                "more-labels-than-hands": {
                    "labels": ["palm", "no_gesture"],
                    "hand_landmarks": [hand(0, np.random.default_rng(4))],
                    "user_id": "person-e",
                },
            }
        )
    )
    hands = hagrid._hands(path)

    assert sorted(hands) == ["no_gesture", "palm"]
    assert [user for _, user in hands["palm"]] == ["person-a", "person-e"]
    assert [user for _, user in hands["no_gesture"]] == ["person-a"]
    assert hands["palm"][0][0].shape == (hagrid.LANDMARKS, 2)


def test_load_split_caps_each_gesture_and_keeps_both_chiralities(tiny_split):
    counts = np.bincount(tiny_split.y, minlength=len(hagrid.GESTURES))

    assert tiny_split.X.shape == (6 * len(hagrid.GESTURES), hagrid.FEATURES)
    assert tiny_split.X.dtype == np.float32
    assert counts.tolist() == [6] * len(hagrid.GESTURES)  # 3 hands, each hand twice
    assert set(tiny_split.users.tolist()) <= set(PEOPLE)
    assert tiny_split.skipped == 0
    assert np.isfinite(tiny_split.X).all()


def test_load_split_repeats_exactly_for_one_seed(tmp_path):
    cache = write_split(tmp_path)
    first = hagrid.load_split(SPLIT, cache=cache, per_class=3, seed=1)
    again = hagrid.load_split(SPLIT, cache=cache, per_class=3, seed=1)
    other = hagrid.load_split(SPLIT, cache=cache, per_class=3, seed=2)

    assert np.array_equal(first.X, again.X)
    assert np.array_equal(first.y, again.y)
    # The cap is what the seed chooses, so a different seed keeps other hands.
    assert not np.array_equal(first.X, other.X)


def test_load_split_takes_everything_when_the_cap_is_high(tmp_path):
    split = hagrid.load_split(SPLIT, cache=write_split(tmp_path), per_class=1 << 20, seed=1)

    # Every image holds a resting hand, and the no_gesture file's images hold
    # two; every hand then counts twice, once per chirality.
    gesture_files = len(hagrid.GESTURES) - 1
    assert int((split.y == RESTING).sum()) == 2 * IMAGES * (gesture_files + 2)
    assert int((split.y == 0).sum()) == 2 * IMAGES


def test_load_split_rejects_a_gesture_with_no_hands(tmp_path):
    cache = write_split(tmp_path)
    (cache / f"{SPLIT}-rock.json").write_text("{}")
    with pytest.raises(ValueError, match="no annotated hands for rock"):
        hagrid.load_split(SPLIT, cache=cache, per_class=3, seed=1)


def test_load_split_rejects_a_cap_of_zero(tmp_path):
    with pytest.raises(ValueError, match="per_class"):
        hagrid.load_split(SPLIT, cache=write_split(tmp_path), per_class=0, seed=1)
