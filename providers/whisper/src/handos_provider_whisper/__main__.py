"""Command line: read the settings, then serve `transcribe`."""

import argparse
import os
from pathlib import Path

from . import __version__
from .engine import Cli, Server, transcribe
from .rpc import serve


def default_models_dir() -> Path:
    data = os.environ.get("XDG_DATA_HOME", "")
    # The XDG rules ignore a relative value.
    base = Path(data) if os.path.isabs(data) else Path.home() / ".local" / "share"
    return base / "handos" / "models"


def model_file(model: str, models_dir: Path) -> Path:
    """`base` is `ggml-base.bin` in `models_dir`; anything that looks like a path is one."""
    if os.sep in model or model.endswith(".bin"):
        return Path(model).expanduser()
    return models_dir.expanduser() / f"ggml-{model}.bin"


def main() -> None:
    parser = argparse.ArgumentParser(
        prog="handos-provider-whisper",
        description="handOs speech-to-text provider on whisper.cpp.",
    )
    parser.add_argument(
        "--model",
        default="base",
        help="a model name such as base or small.en, or a model file (default: base)",
    )
    parser.add_argument(
        "--models-dir",
        type=Path,
        default=default_models_dir(),
        help="where named models are (default: %(default)s)",
    )
    parser.add_argument(
        "--binary", default="whisper-cli", help="the whisper.cpp program to run"
    )
    parser.add_argument(
        "--server",
        metavar="URL",
        help="use a running whisper-server instead, e.g. http://127.0.0.1:8080",
    )
    parser.add_argument(
        "--language",
        default="auto",
        help="the spoken language unless a request names one (default: auto)",
    )
    parser.add_argument("--threads", type=int, help="CPU threads for whisper-cli")
    parser.add_argument(
        "--timeout",
        type=float,
        default=120.0,
        help="seconds whisper-server may take (default: %(default)s)",
    )
    args = parser.parse_args()
    if not args.timeout > 0:
        parser.error("--timeout must be more than 0")
    if args.threads is not None and args.threads < 1:
        parser.error("--threads must be at least 1")

    if args.server:
        engine = Server(args.server, args.timeout)
    else:
        model = model_file(args.model, args.models_dir)
        engine = Cli(args.binary, model, args.threads)
    methods = {
        "transcribe": lambda job, params: transcribe(engine, args.language, job, params)
    }
    serve("whisper", __version__, methods)


if __name__ == "__main__":
    main()
