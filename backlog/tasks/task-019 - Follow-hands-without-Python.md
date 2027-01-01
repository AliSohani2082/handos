---
id: TASK-019
title: Follow hands without Python
status: Done
assignee: []
created_date: '2027-01-01T07:21:13Z'
updated_date: '2027-01-01T22:07:37Z'
labels:
  - core
  - tracker
dependencies: []
modified_files:
  - CONTRIBUTING.md
  - Cargo.lock
  - Cargo.toml
  - README.md
  - crates/handos-gesture/src/engine.rs
  - crates/handos-gesture/tests/engine.rs
  - crates/handos-hands/src/identity.rs
  - crates/handos-hands/src/lib.rs
  - crates/handos-hands/src/outlier.rs
  - crates/handos-host/src/host.rs
  - crates/handos-host/src/tracking.rs
  - crates/handos-host/tests/common/mod.rs
  - crates/handos-model/src/trigger.rs
  - crates/handos/src/bench.rs
  - crates/handos/src/daemon.rs
  - crates/handos/src/daemon/requests.rs
  - crates/handos/src/doctor.rs
  - crates/handos/src/paths.rs
  - crates/handos/src/scripts_cmd.rs
  - crates/handos/src/settings.rs
  - crates/handos/tests/cli.rs
  - crates/handos/tests/daemon.rs
  - crates/handos/tests/scripting.rs
  - packaging/systemd/handos.service
  - tools/testbench/bench.py
  - tools/testbench/desktop.py
  - tools/testbench/test_bench.py
  - crates/handos-host/tests/rate.rs
  - crates/handos-tracker/Cargo.toml
  - crates/handos-tracker/src/camera.rs
  - crates/handos-tracker/src/camera/v4l2.rs
  - crates/handos-tracker/src/film.rs
  - crates/handos-tracker/src/hands.rs
  - crates/handos-tracker/src/lib.rs
  - crates/handos-tracker/src/main.rs
  - crates/handos-tracker/src/model.rs
  - crates/handos-tracker/src/network.rs
  - crates/handos-tracker/src/network/kernels.rs
  - crates/handos-tracker/src/network/simd.rs
  - crates/handos-tracker/src/network/tflite.rs
  - crates/handos-tracker/src/picture.rs
  - crates/handos-tracker/src/serve.rs
  - crates/handos-tracker/src/tracks.rs
  - crates/handos-tracker/tests/camera.rs
  - crates/handos-tracker/tests/golden/make.py
  - crates/handos-tracker/tests/golden/network.tflite
  - crates/handos-tracker/tests/golden/results.bin
  - crates/handos-tracker/tests/webcam.jpg
  - docs/native-tracker.md
  - crates/handos-gesture/tests/engine/modes.rs
  - crates/handos/src/trace_cmd.rs
  - website/src/content/docs/start/install.mdx
  - website/src/content/docs/reference/settings.md
  - website/src/content/docs/reference/commands.md
  - website/src/content/docs/intro/architecture.mdx
  - website/src/content/docs/reference/files.md
priority: high
type: feature
ordinal: 25000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The tracker in Python needs about 180 to 200 MB of memory, more than one and a half seconds to start, and Python with MediaPipe, OpenCV and their libraries on the computer. Most of that is not the model but what runs it. The design plans a tracker in Rust with the same model for milestone 5; the owner asked for it now, after seeing 177 MB on their own computer.

A program of its own stays the right shape: the daemon and any tracker already talk over one protocol, so the one in Python keeps working and both can be compared on the same films.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 `handos-tracker` uses the same model file as the tracker in Python, and on the same films the landmarks of the two are less than 0.1 hand units apart on average
- [x] #2 It needs less than 90 MB of memory while it follows two hands, and `handos bench` measures that
- [x] #3 With the model on disk, the first hands arrive less than 1.5 seconds after it is started
- [x] #4 It does everything that the daemon asks of a tracker: active, idle and off, with the camera closed before it says so, and errors in words
- [x] #5 Without `tracker.command`, handOs starts `handos-tracker` if it is installed and the tracker in Python otherwise
- [x] #6 `handos doctor` probes the camera with the tracker that handOs would start, and says how to install one
- [x] #7 The time it takes for nobody, one hand and two hands is measured next to that of the tracker in Python, and written down
- [x] #8 README and CONTRIBUTING say how to install, choose and test it
- [x] #9 While handOs sleeps, it looks at hands in the picture no more often than into an empty room, except when one comes into view or seems to begin what wakes it, and an open palm still wakes it in time
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. Measure the tracker in Python: memory, start, processor time for nobody, one and two hands, and where its hands are on films.
2. Read the two networks from the model file and run them with an engine that knows just the steps they have. Test every kind of step against results of the original engine.
3. Find palms, follow hands from picture to picture, and number them so that a hand lost for a moment keeps its number.
4. Read the camera through the interface of the kernel, and films through ffmpeg for tests.
5. Speak the protocol of the daemon, with the same options as the tracker in Python.
6. The daemon, `doctor` and `bench` know it; README and CONTRIBUTING explain it.
7. Measure again, side by side.

8. While handOs sleeps, only glance at the hands, and look closer when somebody begins to wake it.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
PR #35 review. The tracker checks for complete decoding before publishing a trace, accepts positive camera dimensions and searches again when a hand disappears. A missed idle frame no longer releases a held wake gesture. Timed recordings wait for the first picture when the camera reopens. The testbench tracks Python source changes, mounts the uv runtime and runs local executables by absolute path.

The Rust workspace passed with 764 tests and 26 ignored by default. The separate host regression and model-dependent palm test passed, as did Clippy, formatting, 18 testbench tests, 44 documentation examples and the site build. Checked two short recordings from hotkey-only sleep, pause and Ctrl-C, small films, a failing decoder and Python tracking in Docker. No physical camera was available for this review.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
`handos-tracker` finds hands with the same model as the tracker in Python, without Python. Memory went from 195 to 24 MB, the time from its start to the first hands from 0.8 to 0.3 s, and the share of one core from 10.6 to 1.0 % in an empty room, from 38 to 18 % with one hand and from 35 to 28 % with two (15 pictures a second). On six films the two are 0.016 hand units apart on average. `docs/native-tracker.md` has all numbers and how they came about.

- The two networks run in an engine of its own in place of ONNX Runtime: they have only 13 kinds of steps, so no converted model and no C++ library are needed. Each kind is tested against results of the original engine, with AVX2 and without.
- Without `tracker.command`, handOs starts `handos-tracker` if it is installed and `handos-tracker-mp` otherwise. `doctor`, `status` and `bench` know which one.
- With the starter script, handOs can sleep at the configured idle rate (5 fps by default) even with hands in view. A sleep-mode swipe listener keeps the tracker above idle while hands are visible. Recording requests full rate unless paused.

Goals of the design that are not reached: two hands at 30 pictures a second take 55 % of a core (goal 35 %), and somebody who sits in the picture costs the tracker alone the 3 % that the goal allows it and the daemon together.

Not tested: a real webcam and a laptop. The code for cameras ran with the kernel's pretended webcam.
<!-- SECTION:FINAL_SUMMARY:END -->
