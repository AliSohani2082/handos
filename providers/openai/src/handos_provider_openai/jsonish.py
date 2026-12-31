"""Finds the JSON in a model's answer, which often has more around it than asked for."""

import json
import math
import re

# `None` is a valid JSON value, so "nothing found" needs its own.
MISSING = object()

THOUGHTS = re.compile(r"<think>.*?</think>", re.DOTALL)
FENCE = re.compile(r"```[^\n`]*\n(.*?)```", re.DOTALL)
SHAPE = re.compile(r"\b(arrays?|json list|objects?)\b", re.IGNORECASE)


def _finite(text: str) -> float:
    number = float(text)
    if not math.isfinite(number):
        raise ValueError("not a finite number")
    return number


# The daemon rejects NaN and infinity, so they do not count as JSON here.
DECODER = json.JSONDecoder(parse_float=_finite, parse_constant=_finite)


def find_json(text: str):
    """The whole answer as JSON, else the first value in a code block or in the text."""
    text = THOUGHTS.sub("", text).strip()
    for candidate in [text, *FENCE.findall(text)]:
        try:
            return DECODER.decode(candidate.strip())
        except (ValueError, RecursionError):
            pass
    for candidate in [*FENCE.findall(text), text]:
        value = _first_value(candidate)
        if value is not MISSING:
            return value
    return MISSING


def _first_value(text: str):
    """The first object or array that is embedded in other words."""
    at = 0
    while at < len(text):
        if text[at] not in "{[":
            at += 1
            continue
        try:
            return DECODER.raw_decode(text, at)[0]
        except (ValueError, RecursionError):
            end = _closing(text, at)
            if end is None:
                # Cut off: a value found inside it would be only a piece of the answer.
                return MISSING
            at = end
    return MISSING


def _closing(text: str, start: int) -> int | None:
    """Where the bracket at `start` has been closed again, one past it."""
    depth = 0
    quoted = escaped = False
    for at in range(start, len(text)):
        char = text[at]
        if escaped:
            escaped = False
        elif quoted:
            escaped = char == "\\"
            quoted = char != '"'
        elif char == '"':
            quoted = True
        elif char in "{[":
            depth += 1
        elif char in "}]":
            depth -= 1
            if depth == 0:
                return at + 1
    return None


def unwrap_array(value, system: str | None):
    """`value`, or the array in `{"items": [...]}` when the instructions asked for an array.

    `response_format` makes many servers answer with an object even then. The first of the
    words "array" and "object" in the instructions says which shape was meant.
    """
    shape = SHAPE.search(system or "")
    if not shape or shape[0].lower().startswith("object"):
        return value
    if isinstance(value, dict) and len(value) == 1:
        [inner] = value.values()
        if isinstance(inner, list):
            return inner
    return value
