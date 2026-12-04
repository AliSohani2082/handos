"""HaGRID landmark annotations: fetch the ones we use, turn them into features.

The embedder is pretrained by classifying these annotations
(docs/design/04-specs/01-tracking-and-gestures.md, section "Learned poses",
paragraph "The embedder"): 18 gestures plus `no_gesture`, 21 image landmarks
per hand. DATA.md records the licence this is used under.

**Landmarks only.** This module reads `annotations.zip` and nothing else; the
HaGRID images are never requested. The archive is a plain zip and the host
serves byte ranges, so only the 19 class files of a split are downloaded
rather than all 34 gestures of HaGRID v2.

Each annotation entry is one image: `labels[i]` is the gesture of the hand
whose 21 image landmarks are `hand_landmarks[i]`, each point an (x, y) pair in
image coordinates. `user_id` says whose hand it is, which is how a split is
checked for being person-disjoint.
"""

from __future__ import annotations

import io
import json
import os
import urllib.request
import zipfile
from dataclasses import dataclass
from pathlib import Path

import numpy as np

from handos_research_poses.normalize import LEFT, RIGHT, normalize

# Confirmed reachable (HTTP 200, 719041314 bytes, 2026-12-04). The annotations
# archive, which holds landmarks; HaGRID's image set is a different download.
ARCHIVE_URL = (
    "https://rndml-team-cv.obs.ru-moscow-1.hc.sbercloud.ru/datasets/hagrid_v2/"
    "annotations_with_landmarks/annotations.zip"
)

# HaGRID v1's 18 gestures, sorted, then `no_gesture` last, the column order
# `harness.label_order` uses. HaGRID v2 ships 16 further gestures in the same
# archive; the design doc names these 19, so the rest are not downloaded.
GESTURES = (
    "call",
    "dislike",
    "fist",
    "four",
    "like",
    "mute",
    "ok",
    "one",
    "palm",
    "peace",
    "peace_inverted",
    "rock",
    "stop",
    "stop_inverted",
    "three",
    "three2",
    "two_up",
    "two_up_inverted",
    "no_gesture",
)
LANDMARKS = 21
FEATURES = 2 * LANDMARKS


@dataclass(frozen=True)
class Split:
    """One HaGRID split as the embedder sees it."""

    X: np.ndarray  # (n, 42) float32: normalized image landmarks, x and y interleaved
    y: np.ndarray  # (n,) intp: an index into GESTURES
    users: np.ndarray  # (n,) str: HaGRID's user_id, so folds can be person-disjoint
    skipped: int  # hands dropped because `normalize` found them degenerate


class _Ranges(io.RawIOBase):
    """A read-only seekable view of a URL, served by HTTP range requests.

    `zipfile` needs to seek to the central directory and then to one member;
    over this object that costs a few short requests instead of a 719 MB
    download.
    """

    def __init__(self, url: str) -> None:
        self.url, self.pos = url, 0
        request = urllib.request.Request(url, method="HEAD")
        with urllib.request.urlopen(request, timeout=60) as response:
            if response.status != 200:
                raise OSError(f"HEAD {url} returned {response.status}")
            self.size = int(response.headers["Content-Length"])

    def readable(self) -> bool:
        return True

    def seekable(self) -> bool:
        return True

    def tell(self) -> int:
        return self.pos

    def seek(self, offset: int, whence: int = os.SEEK_SET) -> int:
        base = {os.SEEK_SET: 0, os.SEEK_CUR: self.pos, os.SEEK_END: self.size}[whence]
        self.pos = max(0, base + offset)
        return self.pos

    def readinto(self, buffer) -> int:  # the io.RawIOBase signature, untyped
        want = min(len(buffer), self.size - self.pos)
        if want <= 0:
            return 0
        last = self.pos + want - 1
        request = urllib.request.Request(self.url, headers={"Range": f"bytes={self.pos}-{last}"})
        with urllib.request.urlopen(request, timeout=300) as response:
            # 206 is the only success that honoured the range; a 200 would be
            # the whole archive and would silently return the wrong bytes.
            # ValueError, not OSError: `zipfile` catches OSError here and
            # reports "File is not a zip file", losing the actual reason.
            if response.status != 206:
                raise ValueError(f"range request returned {response.status}, expected 206")
            data = response.read(want)
        if not data:
            raise OSError(f"range {self.pos}-{last} returned no data")
        buffer[: len(data)] = data
        self.pos += len(data)
        return len(data)


def cache_dir() -> Path:
    """Where downloaded annotation files live: never inside the repository."""
    # The same rule as `model.model_path` in the tracker: XDG if absolute.
    cache = os.environ.get("XDG_CACHE_HOME", "")
    base = Path(cache) if os.path.isabs(cache) else Path.home() / ".cache"
    return base / "handos/hagrid"


def fetch(split: str, *, cache: Path | None = None) -> dict[str, Path]:
    """Download the 19 class files of `split`, skipping any already cached."""
    target = cache_dir() if cache is None else cache
    target.mkdir(parents=True, exist_ok=True)
    paths = {gesture: target / f"{split}-{gesture}.json" for gesture in GESTURES}
    missing = {gesture: path for gesture, path in paths.items() if not path.exists()}
    if missing:
        archive = zipfile.ZipFile(io.BufferedReader(_Ranges(ARCHIVE_URL), 1 << 20))
        for gesture, path in missing.items():
            part = path.with_suffix(".part")
            with archive.open(f"annotations/{split}/{gesture}.json") as source, part.open("wb") as sink:
                while chunk := source.read(1 << 20):
                    sink.write(chunk)
            part.replace(path)
    return paths


def canonical(points: np.ndarray, handedness: int) -> np.ndarray:
    """One hand's 42 features: `normalize`, then x and y of its 21 points.

    HaGRID's landmarks are 2-D, so z is zero going in and stays zero coming
    out; the embedder reads image landmarks only.
    """
    normalized = normalize(tuple((x, y, 0.0) for x, y in points), handedness)
    return np.array([value for x, y, _ in normalized for value in (x, y)], dtype=np.float32)


def _hands(path: Path) -> dict[str, list[tuple[np.ndarray, str]]]:
    """Every labelled hand in one class file, grouped by label.

    A gesture image often holds a second, resting hand labelled `no_gesture`,
    so a class file contributes to more than its own class.
    """
    hands: dict[str, list[tuple[np.ndarray, str]]] = {}
    with path.open() as file:
        entries = json.load(file)
    for entry in entries.values():
        landmarks = entry.get("hand_landmarks") or []
        # strict=False: an entry may label more hands than it localised, and a
        # label without landmarks is nothing the embedder can learn from.
        for label, points in zip(entry["labels"], landmarks, strict=False):
            if label not in GESTURES or len(points) != LANDMARKS:
                continue
            hands.setdefault(label, []).append(
                (np.asarray(points, dtype=np.float64), entry["user_id"])
            )
    return hands


def load_split(
    split: str, *, cache: Path | None = None, per_class: int = 6000, seed: int = 0
) -> Split:
    """Read `split` into features, at most `per_class` hands of each gesture.

    The cap keeps the classes near-balanced and the arrays small; which hands
    it keeps is fixed by `seed`. Every kept hand yields two samples, itself
    normalized as a right hand and its mirror as a left one: HaGRID's
    annotations carry no handedness, and at tracking time a left hand is
    mirrored into the right-hand frame, so including both chiralities is the
    only choice that always contains the frame the daemon will produce.
    """
    if per_class < 1:
        raise ValueError(f"per_class must be at least 1, got {per_class}")
    paths = fetch(split, cache=cache)

    pooled: dict[str, list[tuple[np.ndarray, str]]] = {}
    for path in paths.values():
        for label, hands in _hands(path).items():
            pooled.setdefault(label, []).extend(hands)
    missing = [gesture for gesture in GESTURES if not pooled.get(gesture)]
    if missing:
        raise ValueError(f"no annotated hands for {', '.join(missing)} in split {split}")

    rng = np.random.default_rng(seed)
    X, y, users, skipped = [], [], [], 0
    for index, gesture in enumerate(GESTURES):
        hands = pooled[gesture]
        keep = rng.permutation(len(hands))[:per_class]
        for position in sorted(keep.tolist()):  # the cap chooses; file order stays
            points, user = hands[position]
            try:
                features = [canonical(points, RIGHT), canonical(points, LEFT)]
            except ValueError:
                skipped += 1  # knuckles coincide: no scale and no rotation to remove
                continue
            X.extend(features)
            y.extend([index] * len(features))
            users.extend([user] * len(features))
    return Split(
        X=np.asarray(X, dtype=np.float32),
        y=np.asarray(y, dtype=np.intp),
        users=np.asarray(users, dtype=np.str_),
        skipped=skipped,
    )
