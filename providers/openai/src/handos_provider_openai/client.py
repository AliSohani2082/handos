"""Talks to the server: where the key may go, errors in words, one wait on 429."""

import ipaddress
import json
import time
from email.utils import parsedate_to_datetime
from urllib.parse import urlsplit

from .rpc import Job, RpcError
from .transport import Reply, endpoint, post, shown

# A longer wait is not worth keeping a gesture's flow hanging.
MAX_RETRY_AFTER = 5.0
MAX_MESSAGE = 300


class HttpError(RpcError):
    """The server answered, but not with success."""

    def __init__(self, status: int, detail: str, message: str):
        super().__init__(message)
        self.status = status
        # What the server itself said, for callers that can adapt the request to it.
        self.detail = detail


def is_loopback(host: str) -> bool:
    if host == "localhost":
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


class Client:
    def __init__(self, base_url: str, key: str, timeout: float):
        self.base_url = base_url
        self.key = key
        self.timeout = timeout

    def scrub(self, text: str) -> str:
        """`text` without the key, plain or as it looks inside a JSON string."""
        # Local servers are often given a short dummy key, which would match ordinary words.
        if len(self.key) < 8:
            return text
        for form in (self.key, json.dumps(self.key)[1:-1]):
            text = text.replace(form, "***")
        return text

    def deadline(self) -> float:
        return time.monotonic() + self.timeout

    def _authorization(self) -> dict:
        try:
            parts = urlsplit(self.base_url)
            host = parts.hostname
        except ValueError:
            host = None
        if not host or parts.scheme not in ("http", "https"):
            raise RpcError("--base-url must be an http or https address")
        if "@" in parts.netloc:
            raise RpcError("put the key in OPENAI_API_KEY, not into --base-url")
        if not self.key:
            if host == "api.openai.com":
                raise RpcError(
                    "OPENAI_API_KEY is not set: add `secrets: [OPENAI_API_KEY]` to this "
                    "provider in handos.yaml and the key to secrets.yaml, or point "
                    "--base-url at a local server"
                )
            return {}
        if not (self.key.isascii() and self.key.isprintable()) or " " in self.key:
            raise RpcError("OPENAI_API_KEY has spaces or characters that are not ASCII")
        if parts.scheme == "http" and not is_loopback(host):
            raise RpcError(
                f"will not send OPENAI_API_KEY unencrypted to {shown(self.base_url)}: "
                "use https, or unset the key if the server needs none"
            )
        return {"Authorization": f"Bearer {self.key}"}

    def post(
        self, path: str, body: bytes, content_type: str, job: Job, deadline: float
    ) -> dict:
        """The JSON object the server answers with."""
        headers = {"Content-Type": content_type, **self._authorization()}
        url = endpoint(self.base_url, path)
        reply = post(url, body, headers, job, deadline)
        if reply.status == 429:
            wait = retry_after(reply)
            if wait is not None and time.monotonic() + wait < deadline:
                job.cancelled.wait(wait)
                job.check()
                reply = post(url, body, headers, job, deadline)
        if not 200 <= reply.status < 300:
            raise self._http_error(url, reply)
        try:
            answer = json.loads(reply.body)
        except (ValueError, RecursionError):
            answer = None
        if not isinstance(answer, dict):
            said = self.shorten(reply.body.decode("utf-8", "replace"))
            raise RpcError(
                f"{shown(url)} sent something that is not a JSON object: {said!r}"
            )
        return answer

    def shorten(self, text: str) -> str:
        # Scrubbed first: cutting could leave half a key that no longer matches.
        text = " ".join(self.scrub(text).split())
        if len(text) <= MAX_MESSAGE:
            return text
        return text[:MAX_MESSAGE] + "…"

    def _http_error(self, url: str, reply: Reply) -> HttpError:
        detail = self.shorten(server_message(reply.body))
        message = f"{shown(url)} answered {reply.status} {reply.reason}"
        if location := reply.headers.get("Location"):
            message += f"; it redirects to {self.shorten(location)}, check --base-url"
        if detail:
            message += f": {detail}"
        if reply.status in (401, 403) and not self.key:
            message += " (OPENAI_API_KEY is not set)"
        if reply.status == 404:
            message += (
                " (check --base-url, which usually ends in /v1, and the model name)"
            )
        return HttpError(reply.status, detail, message)


def server_message(body: bytes) -> str:
    """The message inside the usual error shapes, or the whole body."""
    text = body.decode("utf-8", "replace")
    try:
        answer = json.loads(text)
    except (ValueError, RecursionError):
        return text
    if isinstance(answer, dict):
        for key in ("error", "message", "detail"):
            value = answer.get(key)
            if isinstance(value, dict):
                value = value.get("message")
            if isinstance(value, str) and value:
                return value
    return text


def retry_after(reply: Reply) -> float | None:
    """The seconds to wait before one more try, if the server asks for few enough."""
    value = reply.headers.get("Retry-After", "").strip()
    try:
        wait = float(value)
    except ValueError:
        try:
            wait = parsedate_to_datetime(value).timestamp() - time.time()
        except (ValueError, TypeError, OverflowError):
            return None
    # The comparison is false for NaN.
    return max(wait, 0.0) if wait <= MAX_RETRY_AFTER else None
