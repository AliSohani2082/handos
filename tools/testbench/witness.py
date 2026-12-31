"""An application like any other, which shows and writes down what it gets: clicks, the wheel, keys.

    witness.py EVENTS-FILE WIDTH HEIGHT [--fullscreen]

The size is that of the screen. The times it writes are CLOCK_MONOTONIC, places are parts of the
screen. On SIGUSR1 it turns black for a moment, like a clapperboard, and writes down when that ended."""

import json
import math
import signal
import sys
import time

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

BUTTONS = {1: "left", 2: "middle", 3: "right"}
COLOURS = {"left": (0.13, 0.45, 0.85), "middle": (0.3, 0.6, 0.3), "right": (0.85, 0.35, 0.1)}
LINE = 34  # pixels between two lines of the list
BLACK = 500  # milliseconds


class Witness(Gtk.Window):
    def __init__(self, out, size: tuple[int, int], fullscreen: bool):
        super().__init__(title="What handOs does arrives here")
        self.out = out
        self.size = size
        self.marks = []  # [button, from, to, released]
        self.text = ""
        self.scrolled = 0.0
        self.black = False
        self.area = Gtk.DrawingArea(can_focus=True)
        self.area.add_events(
            Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK
            | Gdk.EventMask.BUTTON_MOTION_MASK | Gdk.EventMask.SCROLL_MASK
            | Gdk.EventMask.SMOOTH_SCROLL_MASK | Gdk.EventMask.KEY_PRESS_MASK
            | Gdk.EventMask.KEY_RELEASE_MASK)
        self.area.connect("draw", self.draw)
        self.area.connect("button-press-event", self.pressed)
        self.area.connect("button-release-event", self.released)
        self.area.connect("motion-notify-event", self.moved)
        self.area.connect("scroll-event", self.wheel)
        self.connect("key-press-event", self.key, True)
        self.connect("key-release-event", self.key, False)
        self.connect("map-event", lambda *_: self.write("ready"))
        self.connect("destroy", Gtk.main_quit)
        GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGUSR1, self.clap)
        self.add(self.area)
        self.set_default_size(size[0] * 3 // 4, size[1] * 3 // 4)
        self.fullscreen() if fullscreen else self.maximize()
        self.show_all()
        self.area.grab_focus()

    def write(self, what: str, **more):
        print(json.dumps({"t": time.monotonic(), "what": what, **more}), file=self.out, flush=True)

    def place(self, event) -> list[float]:
        # On Wayland nobody knows where on the screen a window is, but there it fills the screen.
        return [round(event.x_root / self.size[0], 4), round(event.y_root / self.size[1], 4)]

    def pressed(self, _, event):
        # GTK repeats the second click as a double one.
        if event.type != Gdk.EventType.BUTTON_PRESS or event.button not in BUTTONS:
            return True
        name = BUTTONS[event.button]
        self.write("button", button=name, pressed=True, at=self.place(event))
        self.marks = [*self.marks[-11:], [name, (event.x, event.y), (event.x, event.y), False]]
        self.area.queue_draw()
        return True

    def released(self, _, event):
        if event.button in BUTTONS:
            name = BUTTONS[event.button]
            self.write("button", button=name, pressed=False, at=self.place(event))
            self.follow(name, event, True)
        return True

    def moved(self, _, event):
        for mark in self.marks:
            if not mark[3]:
                self.follow(mark[0], event, False)
        return True

    def follow(self, name: str, event, released: bool):
        for mark in self.marks:
            if mark[0] == name and not mark[3]:
                mark[2:] = [(event.x, event.y), released]
        self.area.queue_draw()

    def wheel(self, _, event):
        ways = {Gdk.ScrollDirection.UP: (0, -1), Gdk.ScrollDirection.DOWN: (0, 1),
                Gdk.ScrollDirection.LEFT: (-1, 0), Gdk.ScrollDirection.RIGHT: (1, 0)}
        by = ways.get(event.direction) or event.get_scroll_deltas()[1:]
        if any(by):
            self.write("scroll", by=list(by))
            self.scrolled += by[1] * LINE
            self.area.queue_draw()
        return True

    def key(self, _, event, pressed: bool):
        letter = chr(Gdk.keyval_to_unicode(event.keyval))
        name = letter if letter.isprintable() else Gdk.keyval_name(event.keyval)
        self.write("key", key=name, pressed=pressed)
        held = event.state & (Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.MOD1_MASK)
        if pressed and letter.isprintable() and not held:
            self.text += letter
            self.area.queue_draw()
        return True

    def clap(self) -> bool:
        self.black = True
        self.area.queue_draw()
        GLib.timeout_add(BLACK, self.clapped)
        return True  # listen for the next one

    def clapped(self) -> bool:
        self.black = False
        self.area.queue_draw()
        self.write("clap")
        return False  # once

    def draw(self, area, to):
        width, height = area.get_allocated_width(), area.get_allocated_height()
        if self.black:
            to.set_source_rgb(0, 0, 0)
            to.paint()
            return
        to.set_source_rgb(0.97, 0.97, 0.98)
        to.paint()
        self.lines(to, height)
        self.field(to, width, height)
        for name, start, end, released in self.marks:
            to.set_source_rgba(*COLOURS[name], 0.9 if released else 0.5)
            to.set_line_width(4)
            if math.dist(start, end) > 0.02 * self.size[0]:
                to.move_to(*start)
                to.line_to(*end)
                to.stroke()
            for at, radius in ((start, 14), (end, 5)):
                to.new_sub_path()
                to.arc(*at, radius, 0, 7)
                to.stroke()

    def lines(self, to, height: int):
        """A long list, so that one sees it scroll."""
        to.select_font_face("DejaVu Sans")
        to.set_font_size(17)
        first = math.floor(self.scrolled / LINE)
        for number in range(first, first + height // LINE + 2):
            y = number * LINE - self.scrolled
            if number % 2:
                to.set_source_rgb(0.93, 0.94, 0.96)
                to.rectangle(0, y, 230, LINE)
                to.fill()
            to.set_source_rgb(0.45, 0.48, 0.55)
            to.move_to(24, y + 23)
            to.show_text(f"Line {number + 100}")

    def field(self, to, width: int, height: int):
        to.set_source_rgb(1, 1, 1)
        to.rectangle(270, height - 92, width - 310, 56)
        to.fill_preserve()
        to.set_source_rgb(0.7, 0.73, 0.78)
        to.set_line_width(1.5)
        to.stroke()
        to.set_font_size(26)
        to.set_source_rgb(0.15, 0.17, 0.2) if self.text else to.set_source_rgb(0.7, 0.72, 0.76)
        to.move_to(290, height - 54)
        to.show_text(self.text[-60:] or "What is typed appears here")


def main():
    file, width, height, *flags = sys.argv[1:]
    with open(file, "w") as out:
        Witness(out, (int(width), int(height)), "--fullscreen" in flags)
        Gtk.main()


main()
