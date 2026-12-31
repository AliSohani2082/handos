"""The handOs provider protocol: JSON-RPC 2.0 over stdin and stdout, one object per line.

Both reference providers carry a copy of this file so that each installs on its own.
Change both copies together.
"""

import json
import logging
import os
import signal
import sys
import threading
import time
from collections.abc import Callable
from contextlib import suppress

PARSE_ERROR = -32700
INVALID_REQUEST = -32600
METHOD_NOT_FOUND = -32601
INVALID_PARAMS = -32602
INTERNAL_ERROR = -32603
PROVIDER_ERROR = -32000
CANCELLED = -32800

# Seconds. The daemon sends SIGTERM one second after `shutdown`, and a provider whose stdin
# closed has to be gone within a second, so both waits stay well below that.
EOF_GRACE = 0.5
CANCEL_GRACE = 0.3

log = logging.getLogger("provider")


class RpcError(Exception):
    """A failure that the caller gets as a JSON-RPC error."""

    def __init__(self, message: str, code: int = PROVIDER_ERROR):
        super().__init__(message)
        self.message = message
        self.code = code


def invalid(message: str) -> RpcError:
    return RpcError(message, INVALID_PARAMS)


class Job:
    """One running request, and how to stop it."""

    def __init__(self):
        self.cancelled = threading.Event()
        self._lock = threading.Lock()
        self._closers: list[Callable[[], None]] = []

    def on_cancel(self, close: Callable[[], None]) -> None:
        """Calls `close` when the request is cancelled, at once if it already was."""
        with self._lock:
            if not self.cancelled.is_set():
                self._closers.append(close)
                return
        close()

    def cancel(self) -> None:
        with self._lock:
            self.cancelled.set()
            closers, self._closers = self._closers, []
        for close in closers:
            # The thing to close may have ended by itself in the meantime.
            with suppress(OSError):
                close()

    def check(self) -> None:
        if self.cancelled.is_set():
            raise RpcError("the call was cancelled", CANCELLED)


Method = Callable[[Job, dict], object]


class _Scrubbed(logging.Formatter):
    def __init__(self, scrub: Callable[[str], str]):
        super().__init__("%(levelname)s %(message)s")
        self.scrub = scrub

    def format(self, record: logging.LogRecord) -> str:
        return self.scrub(super().format(record))


class _Server:
    def __init__(self, out: int, about: dict, methods: dict[str, Method], scrub):
        self.out = out
        self.about = about
        self.methods = methods
        self.scrub = scrub
        self.writing = threading.Lock()
        self.lock = threading.Lock()
        self.jobs: dict[int | str | None, tuple[Job, threading.Thread]] = {}

    def send(self, identifier, **body) -> None:
        message = {"jsonrpc": "2.0", "id": identifier, **body}
        try:
            text = json.dumps(message, ensure_ascii=False, allow_nan=False)
        except (ValueError, TypeError, RecursionError):
            self.fail(
                identifier, "the result cannot be written as JSON", INTERNAL_ERROR
            )
            return
        # A lone surrogate is not valid UTF-8, and the daemon would drop the whole line.
        line = memoryview(self.scrub(text).encode("utf-8", "replace") + b"\n")
        with self.writing, suppress(BrokenPipeError):
            while line:
                line = line[os.write(self.out, line) :]

    def fail(self, identifier, message: str, code: int) -> None:
        self.send(identifier, error={"code": code, "message": message})

    def work(self, identifier, job: Job, method: Method, params: dict) -> None:
        try:
            result = method(job, params)
            job.check()
        except RpcError as err:
            if job.cancelled.is_set():
                self.fail(identifier, "the call was cancelled", CANCELLED)
            else:
                self.fail(identifier, err.message, err.code)
        except Exception as err:
            if job.cancelled.is_set():
                self.fail(identifier, "the call was cancelled", CANCELLED)
            else:
                log.exception("a request failed")
                self.fail(identifier, f"the provider failed: {err}", INTERNAL_ERROR)
        else:
            self.send(identifier, result=result)
        finally:
            with self.lock:
                self.jobs.pop(identifier, None)

    def handle(self, line: bytes) -> bool:
        """Answers one line. `False`: it was `shutdown`."""
        if not line.strip():
            return True
        try:
            message = json.loads(line)
        except (ValueError, RecursionError):
            self.fail(None, "the line is not JSON", PARSE_ERROR)
            return True
        if not isinstance(message, dict) or not isinstance(message.get("method"), str):
            self.fail(None, "the line is not a JSON-RPC request", INVALID_REQUEST)
            return True
        method = message["method"]
        notification = "id" not in message
        identifier = message.get("id")
        if not isinstance(identifier, int | str | None):
            self.fail(None, "`id` must be a number or a string", INVALID_REQUEST)
            return True
        params = message.get("params")
        params = {} if params is None else params

        if method == "shutdown":
            self.stop(grace=0)
            if not notification:
                self.send(identifier, result=None)
            return False
        if method == "$/cancel":
            self.cancel(params)
        elif notification:
            # Nothing may run that nobody can be told about.
            log.info("ignored the notification %r", method)
        elif method == "initialize":
            self.send(identifier, result=self.about)
        elif method not in self.methods:
            known = ", ".join(self.methods)
            text = f"there is no method `{method}`; this provider has: {known}"
            self.fail(identifier, text, METHOD_NOT_FOUND)
        elif not isinstance(params, dict):
            self.fail(identifier, "`params` must be an object", INVALID_PARAMS)
        else:
            self.start(identifier, self.methods[method], params)
        return True

    def start(self, identifier, method: Method, params: dict) -> None:
        job = Job()
        thread = threading.Thread(
            target=self.work, args=(identifier, job, method, params), daemon=True
        )
        with self.lock:
            if identifier in self.jobs:
                duplicate = f"a request with the id {identifier!r} is already running"
                self.fail(identifier, duplicate, INVALID_REQUEST)
                return
            self.jobs[identifier] = (job, thread)
            try:
                thread.start()
            except RuntimeError as err:
                del self.jobs[identifier]
                self.fail(identifier, f"cannot start a thread: {err}", INTERNAL_ERROR)

    def cancel(self, params) -> None:
        identifier = params.get("id") if isinstance(params, dict) else None
        if not isinstance(identifier, int | str):
            return
        with self.lock:
            running = self.jobs.get(identifier)
        if running:
            running[0].cancel()

    def stop(self, grace: float) -> None:
        """Gives the requests `grace` seconds to finish, then cancels what is left."""
        self.wait(grace)
        with self.lock:
            running = list(self.jobs.values())
        for job, _ in running:
            job.cancel()
        self.wait(CANCEL_GRACE)

    def wait(self, limit: float) -> None:
        deadline = time.monotonic() + limit
        with self.lock:
            threads = [thread for _, thread in self.jobs.values()]
        for thread in threads:
            thread.join(max(0.0, deadline - time.monotonic()))


def serve(
    name: str,
    version: str,
    methods: dict[str, Method],
    scrub: Callable[[str], str] = lambda text: text,
) -> None:
    """Serves requests until `shutdown` or the end of stdin.

    `scrub` removes secrets; everything written to stdout and stderr passes through it.
    """
    # Keep the real stdout for protocol lines only: a stray print, or a child process that
    # inherits descriptor 1, writes to the log instead.
    out = os.dup(1)
    os.dup2(2, 1)
    sys.stdout = sys.stderr
    handler = logging.StreamHandler(sys.stderr)
    handler.setFormatter(_Scrubbed(scrub))
    logging.basicConfig(level=logging.INFO, handlers=[handler], force=True)

    about = {"name": name, "version": version, "methods": list(methods)}
    server = _Server(out, about, methods, scrub)

    def terminate(*_):
        raise SystemExit(0)

    signal.signal(signal.SIGTERM, terminate)
    grace = 0.0
    try:
        for line in iter(sys.stdin.buffer.readline, b""):
            if not server.handle(line):
                return
        # `echo '...' | provider` closes stdin at once; a quick answer should still get out.
        grace = EOF_GRACE
    except KeyboardInterrupt:
        pass
    finally:
        server.stop(grace)
