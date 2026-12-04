import numpy as np
import pytest

from handos_research_poses import embedder, hagrid

# Everything here trains on the small synthetic split from conftest, never on
# the real dataset, and nothing downloads.

SMALL = {"epochs": 3, "batch": 32, "rate": 1e-3}


def test_architecture_is_42_256_256_128():
    assert embedder.EMBEDDER == (42, 256, 256, 128)
    layers = embedder.initialise(embedder.EMBEDDER, np.random.default_rng(0))

    assert [W.shape for W, _ in layers] == [(42, 256), (256, 256), (256, 128)]
    assert sum(W.size + b.size for W, b in layers) == 109_696


def test_gradients_match_finite_differences():
    rng = np.random.default_rng(5)
    X = rng.standard_normal((8, embedder.EMBEDDER[0]), dtype=np.float32)
    y = np.arange(8) % 4
    # float64 throughout: a float32 forward pass is far too coarse for a
    # difference quotient to say anything about the analytic gradient.
    layers = [
        (W.astype(np.float64), b.astype(np.float64))
        for W, b in embedder.initialise((*embedder.EMBEDDER, 4), rng)
    ]
    _, gradients = embedder._gradients(layers, X.astype(np.float64), y)

    step = 1e-6
    for layer in range(len(layers)):
        for parameter in (0, 1):
            flat = layers[layer][parameter].ravel()
            for index in rng.integers(0, flat.size, size=3):
                before = flat[index]
                flat[index] = before + step
                up, _ = embedder._gradients(layers, X.astype(np.float64), y)
                flat[index] = before - step
                down, _ = embedder._gradients(layers, X.astype(np.float64), y)
                flat[index] = before
                measured = (up - down) / (2 * step)
                assert measured == pytest.approx(
                    gradients[layer][parameter].ravel()[index], rel=1e-4, abs=1e-6
                )


def test_training_is_reproducible_from_a_fixed_seed(tiny_split):
    classes = len(hagrid.GESTURES)
    first, losses = embedder.train(tiny_split.X, tiny_split.y, classes, seed=11, **SMALL)
    again, repeated = embedder.train(tiny_split.X, tiny_split.y, classes, seed=11, **SMALL)
    other, _ = embedder.train(tiny_split.X, tiny_split.y, classes, seed=12, **SMALL)

    assert losses == repeated
    for (W, b), (W_again, b_again) in zip(first, again, strict=True):
        assert np.array_equal(W, W_again)  # bit-identical, not merely close
        assert np.array_equal(b, b_again)
    assert not np.array_equal(first[0][0], other[0][0])


def test_training_learns_the_small_split(tiny_split):
    layers, losses = embedder.train(
        tiny_split.X, tiny_split.y, len(hagrid.GESTURES), seed=0, epochs=150, batch=32
    )

    assert losses[-1] < losses[0]
    assert embedder.accuracy(layers, tiny_split.X, tiny_split.y) > 0.9


def test_train_rejects_input_it_cannot_learn_from():
    rng = np.random.default_rng(0)
    X = rng.standard_normal((4, embedder.EMBEDDER[0]), dtype=np.float32)
    y = np.array([0, 1, 2, 3])

    with pytest.raises(ValueError, match="expected an"):
        embedder.train(X[:, :10], y, 4, seed=0, **SMALL)
    with pytest.raises(ValueError, match="labels"):
        embedder.train(X, y, 3, seed=0, **SMALL)
    with pytest.raises(ValueError, match="samples"):
        embedder.train(X, y[:2], 4, seed=0, **SMALL)
    with pytest.raises(ValueError, match="classes"):
        embedder.train(X, y, 1, seed=0, **SMALL)


def test_save_and_load_round_trip_with_the_checksum(tmp_path, tiny_split):
    layers, _ = embedder.train(tiny_split.X, tiny_split.y, len(hagrid.GESTURES), seed=0, **SMALL)
    path = tmp_path / "embedder.npy"
    sha256 = embedder.save(layers[: embedder.DEPTH], path)
    loaded = embedder.load(path, sha256=sha256)

    assert len(loaded) == embedder.DEPTH
    for (W, b), (W_loaded, b_loaded) in zip(layers, loaded, strict=False):
        assert np.array_equal(W, W_loaded)
        assert np.array_equal(b, b_loaded)
    with pytest.raises(ValueError, match="SHA-256 mismatch"):
        embedder.load(path, sha256="0" * 64)


def test_saving_the_same_weights_gives_the_same_file(tmp_path, tiny_split):
    layers, _ = embedder.train(tiny_split.X, tiny_split.y, len(hagrid.GESTURES), seed=0, **SMALL)
    shipped = layers[: embedder.DEPTH]

    assert embedder.save(shipped, tmp_path / "a.npy") == embedder.save(shipped, tmp_path / "b.npy")


def test_save_rejects_the_head(tmp_path, tiny_split):
    layers, _ = embedder.train(tiny_split.X, tiny_split.y, len(hagrid.GESTURES), seed=0, **SMALL)
    with pytest.raises(ValueError, match="expected shapes"):
        embedder.save(layers, tmp_path / "all.npy")


def test_shipped_weights_match_the_recorded_checksum():
    layers = embedder.load()  # verifies WEIGHTS_SHA256, as the tracker does its model

    assert [W.shape for W, _ in layers] == [(42, 256), (256, 256), (256, 128)]
    assert all(np.isfinite(W).all() and np.isfinite(b).all() for W, b in layers)


def test_shipped_weights_embed_a_hand(tiny_split):
    vectors = embedder.embed(embedder.load(), tiny_split.X)

    assert vectors.shape == (len(tiny_split.X), embedder.EMBEDDER[-1])
    assert np.isfinite(vectors).all()
    assert (vectors >= 0).all()  # the embedding is read after the last ReLU
    assert vectors.std() > 0
    with pytest.raises(ValueError, match="embedder layers"):
        embedder.embed(embedder.load() * 2, tiny_split.X)
