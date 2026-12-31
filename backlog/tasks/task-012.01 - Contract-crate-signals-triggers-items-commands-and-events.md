---
id: TASK-012.01
title: 'Contract crate: signals, triggers, items, commands and events'
status: Done
assignee: []
created_date: '2026-12-29T20:58:41Z'
updated_date: '2026-12-31T13:28:50Z'
labels:
  - core
  - rust
dependencies: []
modified_files:
  - Cargo.lock
  - Cargo.toml
  - crates/handos-hands/src/features.rs
  - crates/handos-hands/src/identity.rs
  - crates/handos-hands/src/lib.rs
  - crates/handos-hands/src/one_euro.rs
  - crates/handos-hands/src/predict.rs
  - crates/handos-hands/src/quality.rs
  - crates/handos-hands/src/synth.rs
  - crates/handos-hands/tests/photos.json
  - crates/handos-hands/tests/photos.rs
  - crates/handos-hands/tests/replay.rs
  - crates/handos-model/Cargo.toml
  - crates/handos-model/src/command.rs
  - crates/handos-model/src/describe.rs
  - crates/handos-model/src/event.rs
  - crates/handos-model/src/item.rs
  - crates/handos-model/src/keys.rs
  - crates/handos-model/src/lib.rs
  - crates/handos-model/src/service.rs
  - crates/handos-model/src/signal.rs
  - crates/handos-model/src/snapshot.rs
  - crates/handos-model/src/trigger.rs
parent_task_id: TASK-012
ordinal: 13000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The gesture engine, the scene, the script runtime and the services are built in parallel and must not depend on each other. One crate of plain data and a pure signal evaluator lets each be tested alone.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 handos-model describes signals, triggers, canvas items, commands, events and services without I/O, Luau or rendering
- [x] #2 Signals evaluate against a snapshot and springs behave the same at any frame rate
- [x] #3 Tests cover evaluation, regions, claims, key names and the synthetic hand
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. Write the modules
2. Synthetic hand for tests
3. Extend the display list and the platform traits
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: crates/handos-model depends on neither mlua, wgpu nor I/O; every other crate builds on it.
- #2: springs_do_not_depend_on_the_frame_rate.
- #3: regions_contain_points, resources_parse_and_conflict, default_claims_are_the_pinches_outside_none, every_code_has_one_canonical_name_that_parses_back, and the synthetic hand's own tests in handos-hands/src/synth.rs.

Decisions
- World space is always a plane and there is one display list.
- A tap may take 0.4 s (the design says 0.3): half of 50 recorded clicks took up to 0.39 s.
- A finger's extension is how far its tip is from the knuckle as a part of its length (the design uses joint angles): angles called half-open fingers closed.

After the review of the pull requests: springs use the exact solution instead of 120 Hz steps, and a trigger knows that `inside` a circle around a hand needs that hand.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
handos-model holds the vocabulary that all components share: signals, triggers, items, commands, events, key names. handos-hands gained a synthetic hand that the tests, the choreographies and the recorder's figure have in common, and reads fingers by reach instead of joint angle. No known gaps.
<!-- SECTION:FINAL_SUMMARY:END -->
