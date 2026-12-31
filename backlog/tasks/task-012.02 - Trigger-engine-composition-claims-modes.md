---
id: TASK-012.02
title: 'Trigger engine: composition, claims, modes'
status: Done
assignee: []
created_date: '2026-12-29T20:58:42Z'
updated_date: '2026-12-31T13:29:04Z'
labels:
  - core
  - rust
dependencies:
  - TASK-012.01
modified_files:
  - crates/handos-gesture/Cargo.toml
  - crates/handos-gesture/src/aim.rs
  - crates/handos-gesture/src/claims.rs
  - crates/handos-gesture/src/clutch.rs
  - crates/handos-gesture/src/engine.rs
  - crates/handos-gesture/src/engine/arbitration.rs
  - crates/handos-gesture/src/engine/eval.rs
  - crates/handos-gesture/src/engine/motion.rs
  - crates/handos-gesture/src/engine/primitive.rs
  - crates/handos-gesture/src/lib.rs
  - crates/handos-gesture/src/modes.rs
  - crates/handos-gesture/src/pinch.rs
  - crates/handos-gesture/src/pointer.rs
  - crates/handos-gesture/src/trigger.rs
  - crates/handos-gesture/tests/actions.rs
  - crates/handos-gesture/tests/engine.rs
  - crates/handos-gesture/tests/engine/claims.rs
  - crates/handos-gesture/tests/engine/modes.rs
  - crates/handos-gesture/tests/engine/motion.rs
  - crates/handos-gesture/tests/engine/nesting.rs
  - crates/handos-gesture/tests/engine/odd_input.proptest-regressions
  - crates/handos-gesture/tests/engine/odd_input.rs
  - crates/handos-gesture/tests/engine_replay.rs
  - crates/handos-gesture/tests/replay.rs
parent_task_id: TASK-012
ordinal: 14000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
M1 recognises one pinch and one clutch with hand-written state machines. Scripts compose triggers freely (all, any, none, seq, hold, tap), and two bindings that want the same pinch must never both fire.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Every primitive and combinator of the scripting API is recognised with the documented thresholds
- [x] #2 Of all triggers that want one resource, the highest ranked wins and the others are cancelled before it begins
- [x] #3 A lost hand cancels, a mode change blocks until a fresh edge, and a hold suppresses its own tap
- [x] #4 Replaying click-good.htrace through an index tap fires as often as the M1 recogniser
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
One engine that evaluates trigger trees per hand, arbitrates claims by rank and drives modes; tested with synthetic hands
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: 50 tests in crates/handos-gesture/tests/engine, one group per primitive and combinator, plus random input (proptest).
- #2: rank_compares_priority_then_size_then_registration_order_and_claims_are_atomic, a_grab_steals_the_pinch_and_never_clicks_on_release.
- #3: tests/engine/lost.rs, a_mode_needs_a_fresh_edge_but_a_wait_can_take_an_already_closed_pinch, a_family_shares_claims_but_its_hold_suppresses_even_a_longer_tap.
- #4: the_index_pinch_family_catches_the_recorded_clicks: 49 of 50, 2 elsewhere, as many as the M1 recogniser.

Decisions
- Pinches are measured on the landmarks before the smoothing filter, which had made them about 60 ms late and swallowed quick ones. A small gap must show in two pictures before a pinch ends, a wide one ends it at once.
- A pinch whose finger folds within 0.5 s is cancelled: closing the hand into a fist is no click.

Shakes and swipes look at the palm before the filter. At 15 pictures a second, the rate of the laptop, the filter took more than half of a quick shake away, and hardly one was recognised. However long somebody goes on shaking, it is one shake (a_shake_counts_once_at_every_natural_speed).
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
One engine recognises every trigger of the scripting API and settles who gets a finger, a hand or the pointer. It replaces the fixed gestures of M1 with the same accuracy on the recorded clicks (49 of 50) and notices them about 60 ms sooner. Learned poses return `unsupported` until M5.
<!-- SECTION:FINAL_SUMMARY:END -->
