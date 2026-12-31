"""Command line: read the settings, then serve `complete` and `transcribe`."""

import argparse
import os

from . import __version__
from .client import Client
from .methods import complete, transcribe
from .rpc import serve

DEFAULT_BASE_URL = "https://api.openai.com/v1"


def main() -> None:
    parser = argparse.ArgumentParser(
        prog="handos-provider-openai",
        description="handOs provider for any OpenAI-compatible endpoint. "
        "The key, if the server needs one, comes from $OPENAI_API_KEY.",
    )
    parser.add_argument(
        "--base-url",
        default=os.environ.get("OPENAI_BASE_URL") or DEFAULT_BASE_URL,
        help="where the API is (default: $OPENAI_BASE_URL or %(default)s)",
    )
    parser.add_argument(
        "--model",
        default=os.environ.get("OPENAI_MODEL"),
        help="model for `complete` (default: $OPENAI_MODEL)",
    )
    parser.add_argument(
        "--stt-model",
        default=os.environ.get("OPENAI_STT_MODEL"),
        help="model for `transcribe` (default: $OPENAI_STT_MODEL)",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=120.0,
        help="seconds one call may take (default: %(default)s)",
    )
    args = parser.parse_args()
    if not args.timeout > 0:
        parser.error("--timeout must be more than 0")

    client = Client(
        args.base_url, os.environ.get("OPENAI_API_KEY", "").strip(), args.timeout
    )
    methods = {
        "complete": lambda job, params: complete(client, args.model, job, params),
        "transcribe": lambda job, params: transcribe(
            client, args.stt_model, job, params
        ),
    }
    serve("openai", __version__, methods, client.scrub)


if __name__ == "__main__":
    main()
