"""python3 -m unittest discover tools/testbench"""

import json
import os
import tempfile
import unittest
from argparse import Namespace
from pathlib import Path
from unittest import mock

import acts
import bench
import report


def event(t, what, **more):
    return {"t": t, "what": what, **more}


def button(t, pressed, at, button="left"):
    return event(t, "button", button=button, pressed=pressed, at=at)


def keys(t, *names):
    """Presses the keys one after the other and lets go of them in reverse."""
    down = [event(t + n / 100, "key", key=name, pressed=True) for n, name in enumerate(names)]
    up = [event(t + 0.1 + n / 100, "key", key=name, pressed=False) for n, name in enumerate(reversed(names))]
    return down + up


def words(*events):
    return [act.words for act in acts.acts([each for part in events for each in (part if isinstance(part, list) else [part])])]


class Acts(unittest.TestCase):
    def test_two_halves_make_a_click_or_a_drag(self):
        self.assertEqual(
            words(
                button(1, True, [0.3, 0.3]), button(1.1, False, [0.305, 0.3]),
                button(2, True, [0.3, 0.3]), button(3, False, [0.6, 0.3]),
                button(4, True, [0.5, 0.5], "right"), button(4, False, [0.5, 0.5], "right"),
            ),
            ["click", "drag", "right click"],
        )

    def test_what_stays_pressed_is_told(self):
        left = words(button(1, True, [0.3, 0.3]), event(2, "key", key="Shift_L", pressed=True))
        self.assertEqual(left, ["keeps the left button pressed", "keeps shift pressed"])
        self.assertEqual(words(button(1, False, [0.3, 0.3])), ["lets go of the left button, which was not pressed"])

    def test_letters_make_words(self):
        typed = [*keys(1, "Shift_L", "H"), *keys(1.3, "i"), *keys(1.6, "space"), *keys(1.9, "س"), *keys(4, "x")]
        self.assertEqual(words(typed), ["types Hi س", "types x"])
        self.assertEqual(words(keys(1, "Control_L", "v"), keys(2, "Return")), ["keys ctrl+v", "keys return"])

    def test_a_turn_of_the_wheel_is_one_act(self):
        turn = [event(1 + n / 30, "scroll", by=[1, -5]) for n in range(20)]
        self.assertEqual(words(turn, event(3, "scroll", by=[0, 4])), ["scroll up", "scroll down"])

    def test_sounds_have_the_names_of_notes(self):
        self.assertEqual(
            words(event(1, "sound", pitch=261.63), event(2, "sound", pitch=622.25), event(3, "sound")),
            ["plays C4", "plays E♭5", "plays a clip"],
        )

    def test_what_scripts_say_and_how_they_end(self):
        told = acts.acts([
            event(1, "script.log", level="info", text="hello"),
            event(2, "script.log", level="warn", text="hm"),
            event(3, "process.ended", name="talk", outcome="completed"),
            event(4, "process.ended", name="talk", outcome="failed"),
            event(5, "script.error", message="broken\nmore"),
            event(6, "clipboard", text="x", empty=False),
        ])
        self.assertEqual(
            [(act.words, act.counts) for act in told],
            [("says hello", False), ("complains: hm", True), ("talk completed", False), ("talk failed", True),
             ("error: broken", True)],
        )


class Comparison(unittest.TestCase):
    def pairs(self, expected, *got):
        pairs = acts.compare(expected, [acts.Act(n, words, words.endswith(("click", "drag"))) for n, words in enumerate(got)])
        return [(wanted, act and act.words) for wanted, act in pairs], acts.faults(pairs)

    def test_everything_in_its_place(self):
        pairs, faults = self.pairs(["mode default", "says new *", "click"], "mode default", "says new C4", "click")
        self.assertEqual(pairs[1], ("says new *", "says new C4"))
        self.assertEqual(faults, [])

    def test_what_is_missing_and_what_came_unasked(self):
        pairs, faults = self.pairs(["click", "drag", "mode x"], "click", "says hm", "mode x", "right click")
        self.assertEqual(pairs[0], ("click", "click"))
        self.assertEqual(sorted(pairs[1:3], key=str), [("drag", None), (None, "says hm")])
        self.assertEqual(pairs[3:], [("mode x", "mode x"), (None, "right click")])
        # Only what reaches others is wrong if nobody expected it.
        self.assertEqual(faults, ["missing: drag", "unasked: right click"])

    def test_the_order_matters(self):
        self.assertEqual(self.pairs(["drag", "click"], "click", "drag")[1], ["missing: click", "unasked: click"])


    def test_the_mouse_has_to_be_where_it_is_without_a_desktop(self):
        def run(at, end=(0.6, 0.3), *more):
            events = [button(1, True, at), button(1.1, False, at), button(2, True, [0.3, 0.3]), button(3, False, end)]
            return acts.compare(["click", "drag", "right click"], acts.acts([*events, *more]))

        model = run([0.5, 0.5], (0.6, 0.3), button(4, True, [0.1, 0.1], "right"), button(4.1, False, [0.1, 0.1], "right"))
        self.assertEqual(acts.misplaced(run([0.51, 0.51]), model), [])
        self.assertEqual(
            acts.misplaced(run([0.5, 0.6], (0.6, 0.35)), model),
            ["click at 50% across, 60% down and not at 50% across, 50% down",
             "drag at 60% across, 35% down and not at 60% across, 30% down"],
        )


class Runs(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.takes = Path(folder.name)

    def test_what_handos_complains_about_is_a_fault(self):
        log = self.takes / "handos.log"
        self.assertEqual(bench.complaints(log), [])
        at = "2026-12-31T01:08:42.905703Z"
        log.write_text(f"""{at}  INFO handos::daemon: connected to X11
{at}  WARN handos_platform_wayland::vulkan: no Intel or AMD GPU with a matching driver
{at} ERROR script: attempt to call a nil value package="init"
stack traceback: ERROR handos: not a line of its own
{at}  WARN handos::daemon: tracker exited
{at} ERROR handos::daemon::scripts: the script thread died again=false
""")
        self.assertEqual(bench.complaints(log), ["handOs: tracker exited", "handOs: the script thread died again=false"])

    def test_hands_are_looked_for_once_with_every_tracker(self):
        film = self.takes / "take.webm"
        film.touch()
        trackers = [self.takes / "one", self.takes / "other"]
        for tracker in trackers:
            tracker.write_text("#!/bin/sh\ntouch \"$4\"\necho once >> \"$2.runs\"\necho '{\"pictures\": 3, \"with_hands\": 2}'\n")
            tracker.chmod(0o700)
        for tracker in [trackers[0], trackers[0], trackers[1]]:
            trace, hands = bench.find_hands(film, tracker)
            self.assertEqual((trace.name, hands["with_hands"]), ("take.htrace", 2))
        self.assertEqual(len((self.takes / "take.webm.runs").read_text().split()), 2)

    def test_local_programs_do_not_depend_on_path(self):
        ran = bench.Bench(Namespace(handos=Path("./handos"), tracker=Path("./local-tracker"), size="640x480",
                                    desktops=[], live=False, takes=self.takes))
        self.assertEqual(ran.tracker, Path.cwd() / "local-tracker")
        self.assertEqual(ran.handos, Path.cwd() / "handos")

    def test_python_sources_invalidate_the_trace_and_live_runs_get_the_interpreter(self):
        launcher = self.takes / ".venv/bin/handos-tracker-mp"
        launcher.parent.mkdir(parents=True)
        launcher.touch()
        source = self.takes / "src/package/tracker.py"
        source.parent.mkdir(parents=True)
        source.touch()
        runtime = self.takes / "uv/python/3.14"
        launcher.with_name("python").symlink_to(runtime / "bin/python3.14")
        film = self.takes / "take.webm"
        film.touch()
        with mock.patch.object(bench, "PYTHON_TRACKER", launcher), mock.patch.object(bench, "run", return_value="{}") as run:
            trace, _ = bench.find_hands(film, launcher)
            trace.touch()
            bench.find_hands(film, launcher)
            self.assertEqual(run.call_count, 1)
            changed = film.with_suffix(".hands").stat().st_mtime_ns + 1_000_000_000
            os.utime(source, ns=(changed, changed))
            bench.find_hands(film, launcher)
            self.assertEqual(run.call_count, 2)
            ran = bench.Bench(Namespace(handos=Path("handos"), tracker=launcher, size="640x480",
                                        desktops=[], live=True, takes=self.takes))
            self.assertIn(f"{runtime}:{runtime}:ro", ran.mounts(self.takes))

    def test_a_film_that_nobody_can_read_leaves_the_other_scenes_alone(self):
        ran = bench.Bench(Namespace(handos=Path("handos"), tracker=Path("handos-tracker"), size="1920x1080",
                                    desktops=[], live=False, takes=self.takes))
        with mock.patch.object(bench, "find_hands", side_effect=bench.Broken("cannot read the film")):
            result = ran.test(bench.SCENARIOS / "pointer.json", Path("20261231-080000.webm"))
        self.assertEqual([run["faults"] for run in result["runs"]], [["cannot read the film"]])
        self.assertIn("cannot read the film", report.write(ran.results).read_text())


class Scenes(unittest.TestCase):
    def test_every_scene_says_what_it_expects(self):
        for file in bench.SCENARIOS.glob("*.json"):
            scene = json.loads(file.read_text())
            self.assertTrue(scene["expect"], file)
            self.assertTrue(scene["title"] and scene["about"] and scene["steps"], file)

    def test_the_last_take_counts(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            self.assertIsNone(bench.newest(folder))
            for name in ("20261230-214641.webm", "20261231-080000.mp4"):
                (folder / name).touch()
                (folder / name).with_suffix(".json").touch()
            (folder / "20270101-000000.part").touch()
            self.assertEqual(bench.newest(folder).name, "20261231-080000.mp4")


class Report(unittest.TestCase):
    def test_the_page_shows_every_run_and_hides_nothing(self):
        click = acts.Act(1.25, "click", True)
        runs = [
            {"name": "offline", "title": "No desktop", "video": "offline.mp4", "faults": [],
             "pairs": [{"wanted": "click", "t": 1.25, "act": "click", "counts": True}]},
            {"name": "xfce", "title": "XFCE", "faults": acts.faults([("click", None), (None, click)]),
             "pairs": [{"wanted": "click", "t": None, "act": None, "counts": False},
                       {"wanted": None, "t": 1.25, "act": "<click>", "counts": True}]},
            {"name": "labwc", "title": "labwc", "faults": ["docker: no space"], "pairs": []},
        ]
        result = {"scene": "pointer", "title": "A & B", "about": "x", "take": None, "when": "now", "runs": runs}
        with tempfile.TemporaryDirectory() as folder:
            results = Path(folder)
            (results / "pointer").mkdir()
            (results / "pointer/result.json").write_text(json.dumps(result))
            page = report.write(results)
            text = page.read_text()
            self.assertEqual({file.name for file in results.iterdir()}, {"index.html", "report.css", "report.js", "pointer"})
        self.assertIn("0 of 1 scenes went as expected", text)
        self.assertIn("A &amp; B", text)
        self.assertIn('src="pointer/offline.mp4"', text)
        self.assertIn('data-t="1.25"', text)
        self.assertIn("&lt;click&gt;", text)
        self.assertIn("docker: no space", text)
        self.assertIn("missing", text)


if __name__ == "__main__":
    unittest.main()
