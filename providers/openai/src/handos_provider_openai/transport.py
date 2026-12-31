"""One HTTP POST that can be cancelled, and the multipart body for uploading audio.

Both reference providers carry a copy of this file so that each installs on its own.
Change both copies together.

`http.client` rather than `urllib`: it follows no redirects and uses no proxy, so a request and
its headers reach the given address and nothing else.
"""

import http.client
import socket
import threading
import time
import uuid
from contextlib import suppress
from dataclasses import dataclass
from urllib.parse import urlsplit, urlunsplit

from .rpc import Job, RpcError

# A longer answer can only be a mistake.
MAX_BODY = 16 * 1024 * 1024


@dataclass
class Reply:
    status: int
    reason: str
    headers: http.client.HTTPMessage
    body: bytes


def shown(url: str) -> str:
    """`url` as it may appear in a message: without user, password or query."""
    parts = urlsplit(url)
    host = parts.netloc.rpartition("@")[2]
    return urlunsplit((parts.scheme, host, parts.path, "", ""))


def endpoint(base: str, path: str) -> str:
    """`path` below `base`, keeping a query such as `?api-version=1` at the end."""
    parts = urlsplit(base)
    joined = parts.path.rstrip("/") + path
    return urlunsplit((parts.scheme, parts.netloc, joined, parts.query, ""))


def post(url: str, body: bytes, headers: dict, job: Job, deadline: float) -> Reply:
    """Posts `body` and reads the whole answer before `deadline` (`time.monotonic`)."""
    limit = deadline - time.monotonic()
    late = RpcError(f"{shown(url)} did not answer in time")
    if limit <= 0:
        raise late
    try:
        parts = urlsplit(url)
        kinds = {
            "http": http.client.HTTPConnection,
            "https": http.client.HTTPSConnection,
        }
        if parts.scheme not in kinds or not parts.hostname:
            raise ValueError("it is not an http or https address")
        connection = kinds[parts.scheme](parts.hostname, parts.port, timeout=limit)
    except ValueError as err:
        raise RpcError(f"cannot use the address {shown(url)}: {err}") from None
    target = (parts.path or "/") + (f"?{parts.query}" if parts.query else "")

    sock = None
    expired = threading.Event()

    def close():
        # Shutting down, unlike closing, wakes the thread that is blocked reading. The plain
        # socket method leaves the TLS state of that thread alone.
        if sock is not None:
            with suppress(OSError):
                socket.socket.shutdown(sock, socket.SHUT_RDWR)

    def expire():
        expired.set()
        close()

    # The socket timeout bounds each read, the timer the call as a whole.
    timer = threading.Timer(limit, expire)
    timer.daemon = True
    timer.start()
    job.on_cancel(close)
    failure = None
    try:
        connection.connect()
        sock = connection.sock
        job.check()
        if not expired.is_set():
            connection.request("POST", target, body, headers)
            with connection.getresponse() as response:
                data = response.read(MAX_BODY + 1)
                reply = Reply(response.status, response.reason, response.headers, data)
    except TimeoutError:
        expired.set()
    except (OSError, http.client.HTTPException, ValueError) as err:
        failure = str(err) or type(err).__name__
    finally:
        timer.cancel()
        connection.close()

    # A connection that was shut down may also look like a short but complete answer.
    job.check()
    if expired.is_set():
        raise late
    if failure is not None:
        raise RpcError(f"the request to {shown(url)} failed: {failure}")
    if len(reply.body) > MAX_BODY:
        raise RpcError(f"the answer of {shown(url)} is too large")
    return reply


def multipart(fields: dict[str, str], audio: bytes) -> tuple[bytes, str]:
    """A form with `fields` and the WAV file `audio` as `file`: the body and its type."""
    boundary = uuid.uuid4().hex
    parts = []
    for name, value in fields.items():
        parts.append(
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="{name}"\r\n\r\n'
            f"{value}\r\n".encode()
        )
    parts.append(
        f"--{boundary}\r\n"
        'Content-Disposition: form-data; name="file"; filename="audio.wav"\r\n'
        "Content-Type: audio/wav\r\n\r\n".encode()
    )
    parts.append(audio)
    parts.append(f"\r\n--{boundary}--\r\n".encode())
    return b"".join(parts), f"multipart/form-data; boundary={boundary}"
