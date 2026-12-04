"""Pretrain the embedder once, offline, and write the weights file.

    python -m handos_research_poses.pretrain --help

This is the only part of track R that touches the network. It downloads the 19
HaGRID class files of each split it uses from `hagrid.ARCHIVE_URL` and nothing
else: landmark annotations, never images. The test suite does not run it.

Peak memory is one annotation file's parsed JSON (measured at 194 MB for the
largest class file used) plus the feature arrays, so it fits a 3 GiB box; the
run prints the counts it saw so a smaller `--per-class` can be chosen.
"""

from __future__ import annotations

import argparse
from pathlib import Path

from handos_research_poses import embedder, hagrid


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--seed", type=int, default=0, help="fixes every random choice")
    parser.add_argument("--epochs", type=int, default=40)
    parser.add_argument("--batch", type=int, default=256)
    parser.add_argument("--rate", type=float, default=1e-3, help="Adam learning rate")
    parser.add_argument(
        "--per-class", type=int, default=6000, help="cap on training hands per gesture"
    )
    parser.add_argument(
        "--cache", type=Path, default=None, help=f"annotation cache (default {hagrid.cache_dir()})"
    )
    parser.add_argument("--out", type=Path, default=embedder.WEIGHTS_PATH)
    options = parser.parse_args(argv)

    train = hagrid.load_split(
        "train", cache=options.cache, per_class=options.per_class, seed=options.seed
    )
    # HaGRID's own test split, kept whole, is the held-out score. The embedder
    # never sees it; a cap here would only make the number noisier.
    test = hagrid.load_split(
        "test", cache=options.cache, per_class=1 << 30, seed=options.seed
    )
    shared = set(train.users.tolist()) & set(test.users.tolist())
    print(f"train {train.X.shape} test {test.X.shape}")
    print(f"skipped degenerate hands: {train.skipped} train, {test.skipped} test")
    print(f"people in both splits: {len(shared)} (0 means the held-out score is person-disjoint)")

    layers, losses = embedder.train(
        train.X,
        train.y,
        len(hagrid.GESTURES),
        seed=options.seed,
        epochs=options.epochs,
        batch=options.batch,
        rate=options.rate,
    )
    for epoch, loss in enumerate(losses, start=1):
        print(f"epoch {epoch:>3} loss {loss:.4f}")
    print(f"train accuracy {embedder.accuracy(layers, train.X, train.y):.4f}")
    print(f"held-out accuracy {embedder.accuracy(layers, test.X, test.y):.4f} over all frames")
    # Per gesture as well: the test split is uncapped and nearly every image
    # contributes a resting hand, so no_gesture is much the largest class
    # there and one weak gesture can hide inside the overall number.
    scores = {
        name: (
            embedder.accuracy(layers, test.X[test.y == index], test.y[test.y == index]),
            int((test.y == index).sum()),
        )
        for index, name in enumerate(hagrid.GESTURES)
    }
    print("held-out accuracy per gesture, worst first:")
    for name, (score, frames) in sorted(scores.items(), key=lambda pair: pair[1]):
        print(f"  {name:<18} {score:.4f}  {frames} frames")

    sha256 = embedder.save(layers[: embedder.DEPTH], options.out)
    print(f"wrote {options.out} ({options.out.stat().st_size} bytes)")
    print(f"sha256 {sha256}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
