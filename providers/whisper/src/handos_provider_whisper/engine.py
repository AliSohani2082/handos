"""Runs a recording through `whisper-cli` or a `whisper-server` and tidies the text."""

import json
import os
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from .audio import load
from .rpc import Job, RpcError, invalid
from .transport import endpoint, multipart, post, shown

# What whisper writes when it hears no speech.
MARKERS = re.compile(
    r"[\[(]\s*(blank[_ ]?audio|silence|no[_ ]speech|inaudible|music|noise|pause)\s*[\])]",
    re.IGNORECASE,
)
# A transcription that is only such remarks, e.g. "(wind blowing)" or "♪".
ONLY_REMARKS = re.compile(r"(\[[^\]]*\]|\([^)]*\)|[♪\s.\-])*")
# A language code or name. It goes into an argument list, so it cannot begin with "-".
LANGUAGE = re.compile(r"[A-Za-z]{2,12}(-[A-Za-z]{2,8})?")
MODELS_URL = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main"


def tidy(text: str) -> str:
    text = " ".join(MARKERS.sub(" ", text).split())
    return "" if ONLY_REMARKS.fullmatch(text) else text


def transcribe(engine, language: str, job: Job, params: dict) -> dict:
    audio = params.get("audio")
    path = audio.get("path") if isinstance(audio, dict) else None
    if not isinstance(path, str):
        raise invalid("`audio` must be a recording: {path, sample_rate}")
    asked = params.get("language")
    if asked is not None:
        if not isinstance(asked, str):
            raise invalid("`language` must be a string")
        language = asked or language
    if not LANGUAGE.fullmatch(language):
        raise invalid('`language` must be "auto" or a code such as "en"')

    engine.check()
    with tempfile.TemporaryDirectory(
        prefix="handos-whisper-", dir=runtime_dir()
    ) as work:
        recording = load(Path(path), Path(work))
        job.check()
        text, heard = "", None
        if recording is not None:
            text, heard = engine.run(recording, language, job, Path(work))
    if not heard or heard == "unknown":
        heard = "" if language == "auto" else language
    return {"text": tidy(text), "language": heard}


def runtime_dir() -> str | None:
    """Where the recording may lie for a moment: in memory, if the session has such a place."""
    path = os.environ.get("XDG_RUNTIME_DIR", "")
    return path if os.path.isdir(path) else None


class Cli:
    """One `whisper-cli` process per request."""

    def __init__(self, binary: str, model: Path, threads: int | None):
        self.binary = binary
        self.model = model
        self.threads = threads

    def check(self) -> None:
        """Looked up per request, so that installing something needs no restart."""
        if not shutil.which(self.binary):
            raise RpcError(
                f"cannot find the program `{self.binary}`. Build whisper.cpp "
                "(https://github.com/ggml-org/whisper.cpp: `cmake -B build && "
                "cmake --build build --config Release`) and put build/bin/whisper-cli on "
                "PATH, or pass --binary /path/to/whisper-cli, or --server URL"
            )
        if not self.model.is_file():
            raise RpcError(
                f"the model file {self.model} is missing. Download {self.model.name} "
                f"from {MODELS_URL}/{self.model.name} (or with whisper.cpp's "
                f"models/download-ggml-model.sh) and save it as {self.model}"
            )

    def run(self, recording: Path, language: str, job: Job, work: Path):
        command = [self.binary, "-m", str(self.model), "-f", str(recording)]
        command += ["-l", language, "-np", "-oj", "-of", str(work / "result")]
        if self.threads:
            command += ["-t", str(self.threads)]
        # Files, not pipes: a wrapper script's own children could hold a pipe open.
        errors = work / "stderr"
        with errors.open("wb") as stderr:
            try:
                child = subprocess.Popen(
                    command,
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.DEVNULL,
                    stderr=stderr,
                )
            except OSError as err:
                raise RpcError(f"cannot run `{self.binary}`: {err}") from None
            try:
                job.on_cancel(child.kill)
                code = child.wait()
            finally:
                child.kill()
                child.wait()
        job.check()

        said = errors.read_bytes()[-2000:].decode("utf-8", "replace").strip()
        last = f": {said.splitlines()[-1]}" if said else ""
        if code != 0:
            raise RpcError(f"`{self.binary}` failed with exit code {code}{last}")
        try:
            # whisper.cpp can cut a character in half between two segments.
            written = (work / "result.json").read_text("utf-8", "replace")
            result = json.loads(written)
            text = "".join(part["text"] for part in result["transcription"])
        except (OSError, ValueError, LookupError, TypeError):
            raise RpcError(f"`{self.binary}` wrote no usable result{last}") from None
        heard = result.get("result")
        return text, heard.get("language") if isinstance(heard, dict) else None


class Server:
    """A running `whisper-server`, which keeps its model loaded."""

    def __init__(self, url: str, timeout: float):
        self.url = url
        self.timeout = timeout

    def check(self) -> None:
        """Whether the server is there shows when the request is made."""

    def run(self, recording: Path, language: str, job: Job, work: Path):
        fields = {
            "language": language,
            "response_format": "verbose_json",
            # They cost a second pass over the audio and nobody reads them.
            "no_language_probabilities": "true",
        }
        body, content_type = multipart(fields, recording.read_bytes())
        url = endpoint(self.url, "/inference")
        deadline = time.monotonic() + self.timeout
        try:
            reply = post(url, body, {"Content-Type": content_type}, job, deadline)
        except RpcError as err:
            job.check()
            raise RpcError(f"{err.message}. Is whisper-server running?") from None
        said = " ".join(reply.body.decode("utf-8", "replace").split())[:300]
        if reply.status != 200:
            raise RpcError(f"{shown(url)} answered {reply.status}: {said}")
        try:
            answer = json.loads(reply.body)
            # The server ends each segment with a newline; segments bring their own spaces.
            text = answer["text"].replace("\n", "")
            heard = answer.get("language")
        except (ValueError, LookupError, TypeError, AttributeError, RecursionError):
            raise RpcError(
                f"{shown(url)} sent an answer without text: {said!r}"
            ) from None
        return text, heard if isinstance(heard, str) else None
