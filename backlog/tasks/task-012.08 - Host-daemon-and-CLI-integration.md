---
id: TASK-012.08
title: Host, daemon and CLI integration
status: Done
assignee: []
created_date: '2026-12-29T20:58:46Z'
updated_date: '2026-12-31T05:03:03Z'
labels:
  - core
  - rust
dependencies:
  - TASK-012.02
  - TASK-012.03
  - TASK-012.04
  - TASK-012.05
  - TASK-012.06
  - TASK-012.07
modified_files:
  - crates/handos-host/Cargo.toml
  - crates/handos-host/src/actions.rs
  - crates/handos-host/src/corner.rs
  - crates/handos-host/src/host.rs
  - crates/handos-host/src/inline.rs
  - crates/handos-host/src/layout.rs
  - crates/handos-host/src/lib.rs
  - crates/handos-host/src/pressed.rs
  - crates/handos-host/src/scenario.rs
  - crates/handos-host/src/stand_in.rs
  - crates/handos-host/src/tracking.rs
  - crates/handos-host/tests/common/mod.rs
  - crates/handos-host/tests/input.rs
  - crates/handos-host/tests/recorder.rs
  - crates/handos-host/tests/recordings.rs
  - crates/handos-host/tests/scenarios.rs
  - crates/handos-host/tests/std_library.rs
  - crates/handos-proto/src/control.rs
  - crates/handos-proto/src/frame.rs
  - crates/handos/Cargo.toml
  - crates/handos/src/bench.rs
  - crates/handos/src/calibration.rs
  - crates/handos/src/calibration_flow.rs
  - crates/handos/src/cli.rs
  - crates/handos/src/client.rs
  - crates/handos/src/clock.rs
  - crates/handos/src/configure.rs
  - crates/handos/src/control.rs
  - crates/handos/src/daemon.rs
  - crates/handos/src/daemon/backend.rs
  - crates/handos/src/daemon/calibrate.rs
  - crates/handos/src/daemon/requests.rs
  - crates/handos/src/daemon/scripts.rs
  - crates/handos/src/daemon/watch.rs
  - crates/handos/src/doctor.rs
  - crates/handos/src/film.rs
  - crates/handos/src/inspect_cmd.rs
  - crates/handos/src/layout.rs
  - crates/handos/src/layout_cmd.rs
  - crates/handos/src/lib.rs
  - crates/handos/src/logbook.rs
  - crates/handos/src/main.rs
  - crates/handos/src/notice.rs
  - crates/handos/src/packages.rs
  - crates/handos/src/packages_tests.rs
  - crates/handos/src/paths.rs
  - crates/handos/src/pipeline.rs
  - crates/handos/src/pkg_cmd.rs
  - crates/handos/src/project.rs
  - crates/handos/src/render_cmd.rs
  - crates/handos/src/scripts_cmd.rs
  - crates/handos/src/settings.rs
  - crates/handos/src/studio.rs
  - crates/handos/src/trace_cmd.rs
  - crates/handos/src/yaml_edit.rs
  - crates/handos/tests/cli.rs
  - crates/handos/tests/common/mod.rs
  - crates/handos/tests/daemon.rs
  - crates/handos/tests/replay.rs
  - crates/handos/tests/scripting.rs
  - crates/handos/tests/scripts_cli.rs
parent_task_id: TASK-012
ordinal: 20000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The daemon must run scripts instead of the fixed M1 gestures, reload them live and let the user check, preview, apply and roll back from the command line.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 handos check, preview, apply, rollback, eval, inspect, mode, hud, logs and init work as documented
- [x] #2 A broken init script falls back to the last good one, then to the built-in gestures
- [x] #3 All M1 tests and traces still pass through the new path
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: init_writes_a_project_once_and_it_checks, check_says_where_a_script_is_wrong, scripts_are_applied_refused_and_rolled_back, a_preview_ends_with_its_command, modes_and_code_from_the_command_line, preview_and_followed_logs_print_what_arrives. They start the real program.
- #2: a_broken_script_at_the_start_leaves_something_that_works, a_crash_right_after_an_apply_brings_the_scripts_before_back.
- #3: both_spike_traces_preserve_frames_and_holds, recorded_hands_reach_a_script, tests/recordings.rs.

Decision: handos-host is one handOs without threads, clock or devices. The daemon, `handos trace render`, the benchmarks and the tests all run it.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
The daemon runs scripts, canvas and services, and the command line has everything the design lists. `handos trace render` turns a recording or a choreography into a video with sound.
<!-- SECTION:FINAL_SUMMARY:END -->
