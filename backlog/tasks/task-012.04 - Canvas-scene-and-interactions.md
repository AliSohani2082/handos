---
id: TASK-012.04
title: Canvas scene and interactions
status: Done
assignee: []
created_date: '2026-12-29T20:58:43Z'
updated_date: '2026-12-31T05:03:00Z'
labels:
  - core
  - rust
dependencies:
  - TASK-012.01
modified_files:
  - crates/handos-scene/Cargo.toml
  - crates/handos-scene/src/draw.rs
  - crates/handos-scene/src/feedback.rs
  - crates/handos-scene/src/geometry.rs
  - crates/handos-scene/src/interact.rs
  - crates/handos-scene/src/item.rs
  - crates/handos-scene/src/lib.rs
  - crates/handos-scene/src/particles.rs
  - crates/handos-scene/src/pen.rs
  - crates/handos-scene/src/scene.rs
  - crates/handos-scene/src/value.rs
  - crates/handos-scene/src/vibration.rs
  - crates/handos-scene/tests/common/mod.rs
  - crates/handos-scene/tests/feedback.rs
  - crates/handos-scene/tests/grabs.rs
  - crates/handos-scene/tests/items.rs
  - crates/handos-scene/tests/random.proptest-regressions
  - crates/handos-scene/tests/random.rs
parent_task_id: TASK-012
ordinal: 16000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Scripts create items once and bind their properties to signals; the host must move them every frame without calling Luau, and run the pluck, pull and drop interaction by itself so that it feels the same in every script.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Items follow their anchors, animate, fade and are removed with their owner
- [x] #2 Grab, tether, detach, drop targets and cancellation follow the documented defaults
- [x] #3 Strings vibrate when plucked and bursts of particles fade by themselves
- [x] #4 Tests drive every interaction with synthetic hands
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
A retained scene that evaluates properties, runs grabs and drop targets and emits the display list
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: an_item_follows_its_landmark_and_hides_with_it, a_scope_takes_its_items_with_it_unless_they_were_handed_on.
- #2: a_word_is_plucked_carried_and_dropped_on_a_target, a_tether_let_go_too_early_springs_back, a_held_item_waits_for_a_lost_hand; 46 of 50 words are plucked off a finger in a real recording (the design asks for 45).
- #3: a_plucked_string_flashes_vibrates_and_comes_to_rest, a_burst_draws_above_everything_and_ends.
- #4: all of tests/grabs.rs and tests/items.rs use synthetic hands.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
The canvas: items that follow hands, springs and tweens, grabbing with tethers and drop targets, strings that swing and sparks. Items cannot be kept across restarts yet (`item:persist` returns `unsupported`).
<!-- SECTION:FINAL_SUMMARY:END -->
