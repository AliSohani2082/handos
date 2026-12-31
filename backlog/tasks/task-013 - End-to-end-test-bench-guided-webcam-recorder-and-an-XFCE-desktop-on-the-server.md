---
id: TASK-013
title: >-
  End-to-end test bench: guided webcam recorder and an XFCE desktop on the
  server
status: Done
assignee: []
created_date: '2026-12-30T07:46:50Z'
updated_date: '2026-12-31T13:29:05Z'
labels:
  - core
  - testing
dependencies:
  - TASK-012
modified_files:
  - .github/workflows/ci.yml
  - .gitignore
  - crates/handos-platform-x11/Cargo.toml
  - crates/handos-platform-x11/src/clipboard.rs
  - crates/handos-platform-x11/src/desktop_state.rs
  - crates/handos-platform-x11/src/input.rs
  - crates/handos-platform-x11/src/lib.rs
  - crates/handos-platform-x11/src/overlay.rs
  - crates/handos-platform-x11/src/picture.rs
  - crates/handos-platform-x11/src/windows.rs
  - crates/handos-platform-x11/tests/xfwm.rs
  - scenarios/air_strings.json
  - scenarios/five_words.json
  - scenarios/gestures.json
  - scenarios/gestures.luau
  - scenarios/lasso_screenshot.json
  - scenarios/leaving.json
  - scenarios/pointer.json
  - scenarios/things.json
  - scenarios/things.luau
  - tools/recorder/record.py
  - tools/recorder/record.sh
  - tools/recorder/test_record.py
  - tools/recorder/web/app.js
  - tools/recorder/web/draw.js
  - tools/recorder/web/figure.js
  - tools/recorder/web/index.html
  - tools/recorder/web/style.css
  - tools/testbench/Dockerfile
  - tools/testbench/acts.py
  - tools/testbench/answers.py
  - tools/testbench/bench.py
  - tools/testbench/desktop.py
  - tools/testbench/report.css
  - tools/testbench/report.js
  - tools/testbench/report.py
  - tools/testbench/test_bench.py
  - tools/testbench/witness.py
  - tools/testbench/x11.sh
  - trackers/mediapipe-py/src/handos_tracker_mp/__main__.py
  - trackers/mediapipe-py/src/handos_tracker_mp/camera.py
  - trackers/mediapipe-py/src/handos_tracker_mp/film.py
  - trackers/mediapipe-py/src/handos_tracker_mp/tracker.py
  - trackers/mediapipe-py/tests/test_film.py
  - trackers/mediapipe-py/tests/test_serve.py
priority: high
type: feature
ordinal: 24000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The user wants to test handOs without sitting at the laptop, by recording themselves once and replaying that video as the camera on the server.

**Recorder, runs on the user's PC.** Opens the webcam, shows an animated figure whose hands demonstrate where and how to move in front of the camera, records the webcam while the user copies it, and uploads the video to the server. Must be intuitive and easy, with hotkeys for record, redo, submit and so on.

**Test bench, runs on the server.** Installs XFCE (the user asked for it explicitly), runs handOs in that desktop with the recorded video as the camera feed, and checks what happened end to end.

**Scenarios.** Enough animations to test the different workflows, including the virtual string instrument from the Reel.

**Integration.** The user expects an XFCE integration beside the Wayland one. XFCE is X11 (handos-platform-x11: overlay, XTEST input, clipboard, windows, capture); XFCE 4.20 can also run on labwc, which would exercise the existing Wayland backend.

Starts after TASK-012 (the user: "after you have done your work, implement this"). Prepared for in TASK-012: choreographies are data files shared by the recorder's animation, the synthetic traces and the expectations; the daemon's backend is a trait object; the tracker's camera source is replaceable.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 A single script on the user's PC opens the webcam, plays each scenario's animated figure with hands and records, with hotkeys for record, redo, next, previous and submit
- [x] #2 Submitted recordings arrive on the server under a scenario name, with the choreography they follow
- [x] #3 handOs runs in an XFCE session on the server with a recorded video as its camera
- [x] #4 The bench runs every scenario unattended and reports pass or fail against its expectations, with a screen recording
- [x] #5 Scenarios cover pointer, click, drag, right click, scroll, wake and sleep, plucking and dropping text, drawing, the five-words flow and the string instrument
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. Recorder: tools/recorder, a page served on 127.0.0.1 by record.py; a figure performs a scene from scenarios/ in the mirror; every action has a key; record.sh opens it on the PC with the camera through SSH.
2. X11 backend beside Wayland: crates/handos-platform-x11 (overlay, XTEST, typing, clipboard, windows, screenshots).
3. Bench: tools/testbench. XFCE has no packages for this server, so it and labwc run in a container. bench.py finds the hands with the real tracker, runs the scene without a desktop and on both desktops, films them, writes down what a window there receives and compares that with the scene's expect list.
4. A submitted take is tested at once; the recorder shows the outcome and links to the report.
5. Tests, README, CI.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: tools/recorder/record.sh and record.py; 21 unit tests. In Chromium with a film as the camera: next, previous, record, start over, cancel, redo, submit. Through a real SSH connection: record, submit, a connection that breaks, going on after it, Ctrl+C, a taken port, a refused login.
- #2: the takes arrived in recordings/<scene>/ with their choreography.
- #3: `bench.py air_strings --live --desktop xfce`: a film as the camera, the real tracker, handOs on XFCE.
- #4: `bench.py --rehearse`: all seven scenes went as expected without a desktop, on XFCE and on labwc, twice in a row (21 runs each, 2026-12-31). Each run has a film of the desktop and a list of what the window there received.
- #5: scenarios/: pointer, gestures, things, leaving, air_strings, five_words, lasso_screenshot.

Decisions
- XFCE has no packages for this server's system, so it runs in a Debian container, beside labwc for the Wayland backend.
- A take is first run without a desktop. On a desktop every click must land in the same place.
- Without --live the tracker finds the hands beforehand. This server follows a film in time only with a small screen (--size 1024x576).

The scenes also pass at 15 pictures a second, the rate of the laptop, and (tried by hand, not a test) with hands up to 0.07 picture widths beside the figure's or 25 % smaller and 30 % bigger. For that, the notes in `things` hang further apart and the bin is bigger. Two steps depend on the person's own hands meeting each other, as in `five_words`, and could not be tried that way.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
The user films seven scenes with a figure to imitate; every take is tested at once on XFCE and on labwc, and the results are shown side by side. Adds the X11 backend (handos-platform-x11). No take by a person has gone through it yet.
<!-- SECTION:FINAL_SUMMARY:END -->
