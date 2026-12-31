"""The two provider methods, `complete` and `transcribe`, on the chat and audio APIs."""

import json
import os
import re

from .client import Client, HttpError
from .jsonish import MISSING, find_json, unwrap_array
from .rpc import Job, RpcError, invalid
from .transport import multipart

JSON_ONLY = "Answer with JSON only: no explanation and no code fences."
TRY_AGAIN = "That was not valid JSON. Answer again with the JSON only."
# A language code or name, safe to put into a form field.
LANGUAGE = re.compile(r"[A-Za-z]{2,12}(-[A-Za-z]{2,8})?")


def text_param(params: dict, name: str) -> str | None:
    value = params.get(name)
    if value is not None and not isinstance(value, str):
        raise invalid(f"`{name}` must be a string")
    return value


def complete(client: Client, model: str | None, job: Job, params: dict) -> dict:
    prompt = text_param(params, "prompt")
    if not prompt:
        raise invalid("`prompt` is missing")
    system = text_param(params, "system")
    wanted = text_param(params, "format") or "text"
    if wanted not in ("text", "json"):
        raise invalid('`format` must be "text" or "json"')
    max_tokens = params.get("max_tokens")
    if max_tokens is not None and (type(max_tokens) is not int or max_tokens < 1):
        raise invalid("`max_tokens` must be a whole number above 0")
    if not model:
        raise RpcError(
            "no model: pass `--model NAME` in this provider's command in handos.yaml, "
            "or set OPENAI_MODEL"
        )

    body = {"model": model}
    instructions = system
    if wanted == "json":
        # Asked for both ways, because servers differ in what they honour.
        body["response_format"] = {"type": "json_object"}
        instructions = f"{system}\n\n{JSON_ONLY}" if system else JSON_ONLY
    messages = [{"role": "system", "content": instructions}] if instructions else []
    body["messages"] = [*messages, {"role": "user", "content": prompt}]
    if max_tokens is not None:
        body["max_tokens"] = max_tokens

    deadline = client.deadline()
    text, cut_off = chat(client, body, job, deadline)
    if wanted == "text":
        return {"text": text}

    value = find_json(text)
    if value is MISSING:
        body["messages"] += [
            {"role": "assistant", "content": text},
            {"role": "user", "content": TRY_AGAIN},
        ]
        text, cut_off = chat(client, body, job, deadline)
        value = find_json(text)
    if value is MISSING:
        hint = "; it was cut off, so raise `max_tokens`" if cut_off else ""
        raise RpcError(
            f"the model did not answer with JSON in two tries{hint}: "
            f"{client.shorten(text)!r}"
        )
    return {"json": unwrap_array(value, system)}


def chat(client: Client, body: dict, job: Job, deadline: float) -> tuple[str, bool]:
    """The model's text, and whether it ran into the token limit.

    Changes `body` when the server rejects a field that other servers want.
    """
    while True:
        try:
            answer = client.post(
                "/chat/completions",
                json.dumps(body).encode(),
                "application/json",
                job,
                deadline,
            )
            break
        except HttpError as err:
            if err.status != 400:
                raise
            if "max_completion_tokens" in err.detail and "max_tokens" in body:
                body["max_completion_tokens"] = body.pop("max_tokens")
            elif "response_format" in err.detail and "response_format" in body:
                del body["response_format"]
            else:
                raise

    try:
        choice = answer["choices"][0]
        message = choice["message"]
        content = message.get("content")
        if isinstance(content, list):
            content = "".join(part.get("text", "") for part in content)
        cut_off = choice.get("finish_reason") == "length"
        refusal = message.get("refusal")
    except (LookupError, TypeError, AttributeError):
        raise RpcError("the server's answer has no message in it") from None
    if not isinstance(content, str):
        why = f": {client.shorten(refusal)}" if isinstance(refusal, str) else ""
        raise RpcError(f"the model gave no text{why}")
    if not content and cut_off:
        raise RpcError(
            "the model used up its tokens before answering; raise `max_tokens`"
        )
    return content, cut_off


def transcribe(client: Client, model: str | None, job: Job, params: dict) -> dict:
    audio = params.get("audio")
    path = audio.get("path") if isinstance(audio, dict) else None
    if not isinstance(path, str):
        raise invalid("`audio` must be a recording: {path, sample_rate}")
    language = text_param(params, "language")
    if language == "auto":
        language = None
    if language and not LANGUAGE.fullmatch(language):
        raise invalid('`language` must be a code such as "en"')
    if not model:
        raise RpcError(
            "no transcription model: pass `--stt-model NAME` in this provider's command "
            "in handos.yaml, or set OPENAI_STT_MODEL"
        )
    # Only a regular file: reading a pipe could block for ever.
    if not os.path.isfile(path):
        raise invalid(f"there is no audio file {path}")
    try:
        with open(path, "rb") as file:
            sound = file.read()
    except OSError as err:
        raise RpcError(f"cannot read the recording: {err}") from None

    fields = {"model": model, "response_format": "json"}
    if language:
        fields["language"] = language
    body, content_type = multipart(fields, sound)
    answer = client.post(
        "/audio/transcriptions", body, content_type, job, client.deadline()
    )
    text = answer.get("text")
    if not isinstance(text, str):
        raise RpcError("the server's answer has no text in it")
    heard = answer.get("language")
    return {
        "text": text.strip(),
        "language": heard if isinstance(heard, str) else language or "",
    }
