"""The pretrained 128-dimensional hand embedder of arm B, and its training.

Architecture and loss come from docs/design/04-specs/01-tracking-and-gestures.md,
section "Learned poses": arm B is "Embedder 42-256-256-128, then a dense head
with focal loss", following Uboweja et al. 2023 (arXiv 2309.10858). That paper
pretrains its single-hand embedding model on fingerspelling *video* with a
word-level sequence loss; the design doc replaces it with a per-frame
classification loss, because HaGRID's annotations are per frame. So
pretraining here is: 42 -> 256 -> 256 -> 128, ReLU after each, then one linear
layer to the 19 HaGRID classes and a softmax cross-entropy on every frame on
its own. The head is thrown away; only the three embedder layers ship.

Two deliberate departures from the paper, both because the design doc or the
daemon decides: the paper's embedder also takes a handedness bit, which is not
in the 42 inputs (`normalize` already mirrors left hands away), and the paper
cites batch normalization, which is left out so the daemon can run these as
plain dense layers with no new dependency.

Written with numpy and explicit gradients rather than a framework: 109,696
parameters, three matrix multiplies, and the weights stay a flat float32 array
that Rust can read. `tests/test_embedder.py` checks the gradients against
finite differences.
"""

from __future__ import annotations

import hashlib
import itertools
from pathlib import Path

import numpy as np

# 42-256-256-128: the embedder proper. Pretraining appends one linear layer.
EMBEDDER = (42, 256, 256, 128)
DEPTH = len(EMBEDDER) - 1  # three layers ship; the fourth is the dropped head
VERSION = 1
WEIGHTS_PATH = Path(__file__).parent / "weights" / f"hand-embedder-v{VERSION}.npy"
# Recorded like the tracker model's hash (trackers/mediapipe-py model.py), and
# checked on every load. Written by `python -m handos_research_poses.pretrain`
# with its defaults (seed 0, 40 epochs, batch 256, rate 1e-3, 6000 hands per
# gesture): 228,000 training samples, 0.9924 on them and 0.9810 on HaGRID's
# own test split of 211,464 samples, which shares no person with the training
# split; the weakest gesture there is `one` at 0.9381, and no_gesture, the
# largest class, 0.9503. 4 December 2026, 109,696 float32 parameters in
# 438,912 bytes. Three runs of `pretrain` produced this same hash.
WEIGHTS_SHA256 = "a579ce7a27ad45324fae3993dbc78fcb3aab85068d92b39f78b6cb30ecce024e"

Layers = list[tuple[np.ndarray, np.ndarray]]


def initialise(sizes: tuple[int, ...], rng: np.random.Generator) -> Layers:
    """He-initialised weights and zero biases for a ReLU stack of `sizes`."""
    return [
        (
            rng.standard_normal((a, b), dtype=np.float32) * np.float32(np.sqrt(2.0 / a)),
            np.zeros(b, dtype=np.float32),
        )
        for a, b in itertools.pairwise(sizes)
    ]


def _forward(layers: Layers, X: np.ndarray) -> tuple[list[np.ndarray], list[np.ndarray]]:
    """Pre-activations and activations; ReLU after every layer but the last."""
    pre, activations = [], [X]
    for index, (W, b) in enumerate(layers):
        z = activations[-1] @ W + b
        pre.append(z)
        activations.append(np.maximum(z, 0.0) if index < len(layers) - 1 else z)
    return pre, activations


def embed(layers: Layers, X: np.ndarray) -> np.ndarray:
    """The 128-dimensional embedding of each row of `X`, which holds 42 features.

    `layers` are the embedder's three layers, as `load` returns them. The
    embedding is taken after the last ReLU, which is what the pretraining head
    saw, so arm B's head sees the same thing.
    """
    X = np.asarray(X, dtype=np.float32)
    if X.ndim != 2 or X.shape[1] != EMBEDDER[0]:
        raise ValueError(f"expected an (n, {EMBEDDER[0]}) array, got {X.shape}")
    # Passing the whole pretraining stack would ReLU the logits and return
    # 19 numbers that look like an embedding.
    if len(layers) != DEPTH:
        raise ValueError(f"expected the {DEPTH} embedder layers, got {len(layers)}")
    for W, b in layers:
        X = np.maximum(X @ W + b, 0.0)
    return X


def _gradients(layers: Layers, X: np.ndarray, y: np.ndarray) -> tuple[float, Layers]:
    """Mean per-frame softmax cross-entropy, and its gradient on every layer."""
    pre, activations = _forward(layers, X)
    logits = activations[-1]
    shifted = logits - logits.max(axis=1, keepdims=True)
    exponentials = np.exp(shifted)
    probabilities = exponentials / exponentials.sum(axis=1, keepdims=True)

    rows = np.arange(len(y))
    loss = float(-np.log(np.maximum(probabilities[rows, y], 1e-12)).mean())
    delta = probabilities
    delta[rows, y] -= 1.0
    delta /= len(y)

    gradients: Layers = [(np.empty(0), np.empty(0))] * len(layers)
    for index in reversed(range(len(layers))):
        gradients[index] = (activations[index].T @ delta, delta.sum(axis=0))
        if index:
            delta = (delta @ layers[index][0].T) * (pre[index - 1] > 0)
    return loss, gradients


def train(
    X: np.ndarray,
    y: np.ndarray,
    classes: int,
    *,
    seed: int,
    epochs: int = 40,
    batch: int = 256,
    rate: float = 1e-3,
) -> tuple[Layers, list[float]]:
    """Pretrain by per-frame classification; return every layer and the losses.

    Adam, shuffled mini-batches, every random choice drawn from `seed`, so two
    runs with the same seed and data produce bit-identical weights. The last
    layer returned is the classification head, which exists to score the
    pretraining and is not shipped: `save` takes `layers[:DEPTH]`, as in the
    paper's transfer of its embedding sub-model alone.
    """
    X = np.asarray(X, dtype=np.float32)
    y = np.asarray(y, dtype=np.intp)
    if X.ndim != 2 or X.shape[1] != EMBEDDER[0]:
        raise ValueError(f"expected an (n, {EMBEDDER[0]}) array, got {X.shape}")
    if len(X) != len(y):
        raise ValueError(f"{len(X)} samples but {len(y)} labels")
    # An (0, 42) array passes every other check, then divides by zero below.
    if len(X) == 0:
        raise ValueError("no samples to train on")
    if classes < 2:
        raise ValueError(f"need at least 2 classes, got {classes}")
    if y.size and (y.min() < 0 or y.max() >= classes):
        raise ValueError(f"labels must be in [0, {classes}), got [{y.min()}, {y.max()}]")
    if batch < 1 or epochs < 1:
        raise ValueError(f"epochs and batch must be at least 1, got {epochs} and {batch}")

    rng = np.random.default_rng(seed)
    layers = initialise((*EMBEDDER, classes), rng)
    moment = [(np.zeros_like(W), np.zeros_like(b)) for W, b in layers]
    velocity = [(np.zeros_like(W), np.zeros_like(b)) for W, b in layers]
    step, losses = 0, []

    for _ in range(epochs):
        order = rng.permutation(len(X))
        total = 0.0
        for start in range(0, len(order), batch):
            rows = order[start : start + batch]
            loss, gradients = _gradients(layers, X[rows], y[rows])
            # A diverged run would otherwise be found only by a reader of the
            # loss column, and the weights would still be written out.
            if not np.isfinite(loss):
                raise ValueError(f"loss became {loss} at step {step}; lower the rate")
            total += loss * len(rows)
            step += 1
            for index, ((W, b), (dW, db)) in enumerate(zip(layers, gradients, strict=True)):
                (mW, mb), (vW, vb) = moment[index], velocity[index]
                layers[index] = (
                    _adam(W, dW, mW, vW, step, rate),
                    _adam(b, db, mb, vb, step, rate),
                )
        losses.append(total / len(X))
    return layers, losses


def accuracy(layers: Layers, X: np.ndarray, y: np.ndarray, chunk: int = 8192) -> float:
    """Share of frames the whole pretraining stack classifies correctly.

    In chunks: a 256-wide activation for every frame of a split at once is
    hundreds of megabytes, and the box this runs on has 3 GiB.
    """
    X = np.asarray(X, dtype=np.float32)
    y = np.asarray(y)
    if len(X) != len(y):
        raise ValueError(f"{len(X)} samples but {len(y)} labels")
    correct = 0
    for start in range(0, len(X), chunk):
        _, activations = _forward(layers, X[start : start + chunk])
        logits = activations[-1]
        # argmax on a row of NaN quietly returns column 0, which would read as
        # a plausible accuracy for a diverged run. The harness guards the same.
        if not np.isfinite(logits).all():
            raise ValueError("the classifier produced values that are not finite")
        correct += int((logits.argmax(axis=1) == y[start : start + chunk]).sum())
    return correct / len(X)


def _adam(
    parameter: np.ndarray,
    gradient: np.ndarray,
    moment: np.ndarray,
    velocity: np.ndarray,
    step: int,
    rate: float,
    beta1: float = 0.9,
    beta2: float = 0.999,
    epsilon: float = 1e-8,
) -> np.ndarray:
    """One Adam step. `moment` and `velocity` are updated in place."""
    moment *= beta1
    moment += (1.0 - beta1) * gradient
    velocity *= beta2
    velocity += (1.0 - beta2) * gradient * gradient
    corrected_moment = moment / (1.0 - beta1**step)
    corrected_velocity = velocity / (1.0 - beta2**step)
    return parameter - rate * corrected_moment / (np.sqrt(corrected_velocity) + epsilon)


def _shapes() -> list[tuple[int, ...]]:
    return [shape for a, b in itertools.pairwise(EMBEDDER) for shape in ((a, b), (b,))]


def save(layers: Layers, path: Path = WEIGHTS_PATH) -> str:
    """Write the embedder as one flat float32 `.npy`; return its SHA-256.

    Flat and in a fixed order (weights then biases, layer by layer) so the
    daemon's hand-written Rust dense layers can read it without a format
    library, and so the bytes depend only on the numbers: the same seed
    produces the same file, hash included.
    """
    flat = [np.asarray(array, dtype=np.float32) for pair in layers for array in pair]
    if [array.shape for array in flat] != _shapes():
        raise ValueError(f"expected shapes {_shapes()}, got {[a.shape for a in flat]}")
    path.parent.mkdir(parents=True, exist_ok=True)
    np.save(path, np.concatenate([array.ravel() for array in flat]))
    return digest(path)


def digest(path: Path = WEIGHTS_PATH) -> str:
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def load(path: Path = WEIGHTS_PATH, *, sha256: str | None = WEIGHTS_SHA256) -> Layers:
    """Read the shipped weights, checking the recorded hash as the tracker does."""
    if sha256 is not None and digest(path) != sha256:
        raise ValueError(f"embedder SHA-256 mismatch at {path}; check the source and pinned hash")
    flat = np.load(path)
    if flat.dtype != np.float32 or flat.ndim != 1:
        raise ValueError(f"expected a 1-D float32 array, got {flat.ndim}-D {flat.dtype}")
    expected = sum(int(np.prod(shape)) for shape in _shapes())
    if flat.size != expected:
        raise ValueError(f"expected {expected} parameters for {EMBEDDER}, got {flat.size}")

    arrays, offset = [], 0
    for shape in _shapes():
        size = int(np.prod(shape))
        arrays.append(flat[offset : offset + size].reshape(shape))
        offset += size
    return [(arrays[i], arrays[i + 1]) for i in range(0, len(arrays), 2)]
