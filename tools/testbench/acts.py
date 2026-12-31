"""Says in words what an event list tells, and compares that with what a scene expects.

Both `handos trace render --events` and the desktops of the test bench write such lists: one JSON
object per line with `t`, the seconds since the first picture, and `what` happened.
"""

import json
from dataclasses import dataclass
from fnmatch import fnmatchcase
from math import hypot, log2
from pathlib import Path

# A click may tremble by this part of the screen's width.
STILL = 0.02
# Two turns of the wheel or two letters that are farther apart have nothing to do with each other.
PAUSE = 1.0  # seconds
MODIFIERS = {"Shift": "shift", "Control": "ctrl", "Alt": "alt", "Super": "super", "ISO_Level3": "altgr"}
NOTES = ["C", "D♭", "D", "E♭", "E", "F", "G♭", "G", "A♭", "A", "B♭", "B"]


@dataclass
class Act:
    t: float
    words: str
    # What reached another program, or an error. Whatever nobody expected here is a fault.
    counts: bool = False
    # Where the mouse was, as parts of the screen's width and height: for a drag at both ends.
    places: tuple = ()


def read(file: Path) -> list[dict]:
    return [json.loads(line) for line in file.read_text().splitlines()]


def acts(events: list[dict]) -> list[Act]:
    """What happened, in order: clicks and not their halves, words and not their letters."""
    teller = Teller()
    for event in sorted(events, key=lambda event: event["t"]):
        teller.hear(event)
    teller.end()
    return sorted(teller.acts, key=lambda act: act.t)


class Teller:
    def __init__(self):
        self.acts = []
        self.buttons = {}  # pressed ones, with when and where
        self.modifiers = []
        self.typed = None  # [since, until, text]
        self.wheel = None  # [since, until, x, y]

    def hear(self, event: dict):
        t = event["t"]
        match event["what"]:
            case "button":
                self.button(t, event)
            case "scroll":
                self.scroll(t, *event["by"])
            case "key":
                self.key(t, event["key"] or "an unknown key", event["pressed"])
            case "mode.changed":
                self.say(t, f"mode {event['mode']}")
            case "sound":
                self.say(t, f"plays {note(event['pitch'])}" if "pitch" in event else "plays a clip")
            case "process.ended":
                failed = event["outcome"] == "failed"
                self.say(t, f"{event['name']} {event['outcome']}", counts=failed)
            case "script.log" if event["level"] in ("warn", "error"):
                self.say(t, f"complains: {event['text']}", counts=True)
            case "script.log":
                self.say(t, f"says {event['text']}")
            case "script.error":
                self.say(t, f"error: {event['message'].splitlines()[0]}", counts=True)

    def say(self, t: float, words: str, counts: bool = False, places: tuple = ()):
        self.acts.append(Act(round(t, 3), words, counts, places))

    def button(self, t: float, event: dict):
        self.end_runs()
        name, at = event["button"], event["at"] or [0, 0]
        if event["pressed"]:
            self.buttons[name] = t, at
            return
        if name not in self.buttons:
            self.say(t, f"lets go of the {name} button, which was not pressed", counts=True)
            return
        since, start = self.buttons.pop(name)
        moved = apart(start, at) > STILL
        side = "" if name == "left" else f"{name} "
        self.say(since, side + ("drag" if moved else "click"), counts=True, places=(start, at) if moved else (start,))

    def scroll(self, t: float, x: float, y: float):
        if self.typed:
            self.end_runs()
        if self.wheel and t - self.wheel[1] > PAUSE:
            self.end_runs()
        since, _, before_x, before_y = self.wheel or (t, t, 0, 0)
        self.wheel = [since, t, before_x + x, before_y + y]

    def key(self, t: float, key: str, pressed: bool):
        modifier = MODIFIERS.get(key.rsplit("_", 1)[0])
        if modifier:
            if pressed:
                self.modifiers.append(modifier)
            elif modifier in self.modifiers:
                self.modifiers.remove(modifier)
            return
        if not pressed:
            return
        key = {"space": " "}.get(key, key)
        if len(key) > 1 or set(self.modifiers) - {"shift"}:
            self.end_runs()
            self.say(t, "keys " + "+".join([*self.modifiers, key.lower()]), counts=True)
            return
        if self.wheel or (self.typed and t - self.typed[1] > PAUSE):
            self.end_runs()
        since, _, text = self.typed or (t, t, "")
        self.typed = [since, t, text + key]

    def end_runs(self):
        if self.typed:
            self.say(self.typed[0], f"types {self.typed[2]}", counts=True)
        if self.wheel:
            since, _, x, y = self.wheel
            way = ("down" if y > 0 else "up") if abs(y) >= abs(x) else ("right" if x > 0 else "left")
            self.say(since, f"scroll {way}", counts=True)
        self.typed = self.wheel = None

    def end(self):
        self.end_runs()
        for name, (since, _) in self.buttons.items():
            self.say(since, f"keeps the {name} button pressed", counts=True)
        if self.modifiers:
            self.say(float("inf"), f"keeps {'+'.join(self.modifiers)} pressed", counts=True)


def apart(a: list, b: list) -> float:
    """The way between two places, as part of the width of a common screen."""
    return hypot(a[0] - b[0], (a[1] - b[1]) * 9 / 16)


def note(pitch: float) -> str:
    """The nearest note, as handOs calls it: E♭5 for 622 Hz."""
    number = round(69 + 12 * log2(pitch / 440))
    return f"{NOTES[number % 12]}{number // 12 - 1}"


def compare(expected: list[str], got: list[Act]) -> list[tuple[str | None, Act | None]]:
    """Pairs what was expected with what happened, as much of it as possible and in order.

    A pair without an act was missed, one without an expectation came unasked. `*` in an
    expectation stands for anything."""
    rows, columns = len(expected), len(got)
    fits = [[fnmatchcase(act.words, wanted) for act in got] for wanted in expected]
    # The most pairs from here on.
    most = [[0] * (columns + 1) for _ in range(rows + 1)]
    for i in reversed(range(rows)):
        for j in reversed(range(columns)):
            most[i][j] = 1 + most[i + 1][j + 1] if fits[i][j] else max(most[i + 1][j], most[i][j + 1])
    pairs = []
    i = j = 0
    while i < rows or j < columns:
        if i < rows and j < columns and fits[i][j]:
            pairs.append((expected[i], got[j]))
            i, j = i + 1, j + 1
        elif j < columns and (i == rows or most[i][j + 1] >= most[i + 1][j]):
            pairs.append((None, got[j]))
            j += 1
        else:
            pairs.append((expected[i], None))
            i += 1
    return pairs


def misplaced(pairs: list[tuple[str | None, Act | None]], model: list[tuple[str | None, Act | None]]) -> list[str]:
    """What the mouse did in another place than in the run that is the model for this one."""
    both = zip((act for wanted, act in pairs if wanted), (act for wanted, act in model if wanted), strict=True)
    return [
        f"{act.words} at {place(there)} and not at {place(right)}"
        for act, other in both if act and other
        for there, right in zip(act.places, other.places) if apart(there, right) > STILL
    ]


def place(at: list) -> str:
    return f"{at[0]:.0%} across, {at[1]:.0%} down"


def faults(pairs: list[tuple[str | None, Act | None]]) -> list[str]:
    """What is wrong, in words."""
    missed = [f"missing: {wanted}" for wanted, act in pairs if act is None]
    return missed + [f"unasked: {act.words}" for wanted, act in pairs if wanted is None and act.counts]
