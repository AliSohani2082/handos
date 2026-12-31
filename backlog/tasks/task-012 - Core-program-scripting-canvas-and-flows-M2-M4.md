---
id: TASK-012
title: 'Core program: scripting, canvas and flows (M2-M4)'
status: Done
assignee: []
created_date: '2026-12-29T20:58:40Z'
updated_date: '2026-12-31T05:03:06Z'
labels:
  - core
dependencies: []
priority: high
type: feature
ordinal: 12000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
M0 and M1 proved that bare hands can move the pointer and click, but the gestures are fixed Rust code. The product is a platform: people write their own gestures, drawings and flows in Luau. This parent collects what M2 (scripting), M3 (canvas) and M4 (flows) need so that a script such as an air instrument (strings hung between the hands, plucked with a fingertip) runs on the daemon.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 A Luau init script drives pointer, click, drag, right click, scroll and the clutch; the Rust versions are gone
- [x] #2 A script can draw items on the overlay, let the user pinch, pull and drop them, and play sound
- [x] #3 examples/air_strings.luau creates strings between two pinching hands, plays them when a finger crosses them and shows note labels, sparkles and a tracking panel
- [x] #4 A broken or runaway script never disturbs the desktop session
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. Contract crate (handos-model) that every component depends on
2. Trigger engine, scene, renderer, script runtime, services and Wayland input in parallel, one crate each
3. Host, daemon and CLI integration
4. Standard library, examples, type definitions, docs
5. Offline end-to-end run of the instrument on a synthetic two-hand trace
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: runtime/std/pointer.luau and clutch.luau; the_pointer_clicks_when_a_person_does; the scene `pointer` on both desktops of the test bench.
- #2: the scenes `things` and `five_words` on both desktops; tests/acceptance.rs.
- #3: the scene `air_strings` on both desktops.
- #4: tests/hostile.rs, tests/scripting.rs.
- 697 Rust tests pass; 20 more are timings or need a device or an X server, and 14 of those pass under xfwm4 through tools/testbench/x11.sh. Clippy and rustfmt are clean. Python: 15 tracker, 65 and 51 provider, 21 recorder and 15 bench tests pass.

Not verified here, because this server has none of it: Hyprland, a GPU, a webcam, a microphone, speakers.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Scripts, canvas and flows (M2 to M4) run on the daemon, and the instrument from the video is one of three example scripts. All subtasks are finished with their evidence. Open until the user has tried it: real hands in front of a real camera on Hyprland.
<!-- SECTION:FINAL_SUMMARY:END -->
