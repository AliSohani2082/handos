---
id: TASK-012.05
title: Luau runtime and the handos API
status: Done
assignee: []
created_date: '2026-12-29T20:58:44Z'
updated_date: '2026-12-31T13:28:49Z'
labels:
  - core
  - rust
  - luau
dependencies:
  - TASK-012.01
modified_files:
  - crates/handos-script/Cargo.toml
  - crates/handos-script/src/api/args.rs
  - crates/handos-script/src/api/canvas.rs
  - crates/handos-script/src/api/convert.rs
  - crates/handos-script/src/api/desktop.rs
  - crates/handos-script/src/api/flow.rs
  - crates/handos-script/src/api/gesture.rs
  - crates/handos-script/src/api/mod.rs
  - crates/handos-script/src/api/services.rs
  - crates/handos-script/src/api/signal.rs
  - crates/handos-script/src/api/system.rs
  - crates/handos-script/src/bundle.rs
  - crates/handos-script/src/caps.rs
  - crates/handos-script/src/ctx.rs
  - crates/handos-script/src/generation.rs
  - crates/handos-script/src/lib.rs
  - crates/handos-script/src/opts.rs
  - crates/handos-script/src/report.rs
  - crates/handos-script/src/runtime.rs
  - crates/handos-script/src/sched.rs
  - crates/handos-script/src/std_lib.rs
  - crates/handos-script/src/thread.rs
  - crates/handos-script/src/values.rs
  - crates/handos-script/src/vm.rs
  - crates/handos-script/tests/acceptance.rs
  - crates/handos-script/tests/bench/mod.rs
  - crates/handos-script/tests/flows.rs
  - crates/handos-script/tests/generations.rs
  - crates/handos-script/tests/hostile.rs
  - crates/handos-script/tests/thread.rs
  - crates/handos-script/tests/types.rs
  - runtime/prelude.luau
parent_task_id: TASK-012
ordinal: 17000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
This is what turns handOs from a gesture tool into a platform. Scripts must feel immediate, survive reloads and never be able to freeze or damage the session.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 The three worked examples of the scripting API run against the runtime
- [x] #2 Reload swaps generations atomically and a failing script keeps the previous one
- [x] #3 Turn budget, memory limit and sandbox hold against the attack scripts of the M0 spike
- [x] #4 Capabilities are enforced per package
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
A synchronous runtime core with an explicit clock, wrapped in a thread; a Luau prelude raises structured errors
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: pinch_to_click_and_drag, five_words_on_five_fingertips, a_pose_throws_a_web_for_a_moment.
- #2: a_broken_script_leaves_the_running_one_alone, a_new_generation_replaces_everything_the_old_one_had.
- #3: a_turn_over_its_budget_is_stopped_even_inside_pcall, memory_is_limited_and_the_vm_survives, no_script_can_take_the_others_down (tests/hostile.rs).
- #4: a_package_may_only_do_what_it_was_allowed.

After the review of the pull requests: a signal may consist of at most 256 parts and a trigger of 128 (no_script_can_take_the_others_down has the attacks). Before, a signal mixed with itself some forty times stopped the host.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Scripts run in Luau on their own thread with limits on time and memory, as cancellable processes. Applying a script replaces the old generation in one step, or leaves it alone if the new one does not load. `provider:stream` returns `unsupported`.
<!-- SECTION:FINAL_SUMMARY:END -->
