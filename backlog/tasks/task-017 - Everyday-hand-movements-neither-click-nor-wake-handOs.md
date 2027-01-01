---
id: TASK-017
title: Everyday hand movements neither click nor wake handOs
status: Done
assignee:
  - '@codex'
created_date: '2026-12-31T18:33:41Z'
updated_date: '2027-01-01T14:03:18Z'
labels:
  - core
  - gestures
dependencies: []
references:
  - runtime/std/pointer.luau
  - runtime/std/clutch.luau
  - crates/handos-hands/src/identity.rs
  - crates/handos-gesture/src/engine.rs
modified_files:
  - README.md
  - crates/handos-gesture/src/engine.rs
  - crates/handos-gesture/src/engine/eval.rs
  - crates/handos-gesture/src/engine/primitive.rs
  - crates/handos-gesture/tests/engine.rs
  - crates/handos-gesture/tests/engine/claims.rs
  - crates/handos-gesture/tests/engine/modes.rs
  - crates/handos-gesture/tests/engine_replay.rs
  - crates/handos-hands/src/identity.rs
  - crates/handos-host/tests/std_library.rs
  - crates/handos-model/src/trigger.rs
  - crates/handos-scene/tests/common/mod.rs
  - crates/handos-script/src/api/gesture.rs
  - runtime/std/clutch.luau
  - runtime/std/pointer.luau
  - runtime/types/handos.d.luau
  - website/src/content/docs/scripting/standard-library.md
  - website/src/content/docs/scripting/triggers.md
  - website/src/content/docs/start/first-steps.mdx
  - website/src/content/docs/use/gestures.md
priority: high
type: bug
ordinal: 25000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The product promises no more than one unintended click an hour while somebody types, and none while handOs sleeps. Everyday movements break that. A hand that rests at the chin, talks along or lifts a cup has its thumb near the index finger; it shows the camera its back or its edge, and it still moves the pointer and clicks wherever that happens to be. A hand that comes up sideways can wake handOs.

There is a second fault with hands that cross. The tracker may go on with each hand under the number of the other one. handOs then takes the left hand for the right one until it leaves the picture, reads its palm as its back, and nothing the person does with it works.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 A hand that is turned more than about 65 degrees from the camera, or shows its back, neither moves the pointer nor clicks, drags or scrolls
- [x] #2 A drag or a scroll that has begun goes on while the hand turns
- [x] #3 `h.std.pointer.setup({ back = true })` makes the back of the hand count as well
- [x] #4 Of an open palm, only one that is held still with the fingers up wakes handOs; a hand that waves does not
- [x] #5 Hands that crossed have their right sides again after half a second; that begins no pinch and hands no held item over to the other hand
- [x] #6 At least 49 of the 50 recorded clicks of a real person still count
- [x] #7 README and type definitions say so
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. Measure which way real clicks and unintended ones face in the recordings, and choose the limit between them.
2. The pointer listens to the palm: turned away, it lets go of nothing that has begun, but starts nothing.
3. The clutch looks at the roll of the hand before it wakes, and the palm has to be held still. Scripts get the same as `hold(seconds, { still = distance })`.
4. Identity: a hand whose label contradicts its side for half a second changes sides, if the other side is free or contradicted as well. The engine treats its fingers as folded, so a closed pinch has to open first.
5. Tests for each, README, types.
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
The facing score is (1 + cos(angle)) / 2. Enter at 0.72 and exit at 0.69. The former 0.6 exit let an already active palm start a click at 74 degrees. The regression test failed before the change and passed afterwards. The real replay still gives 49 of 50 requested clicks and two extra presses. A steep camera angle can hide an intended pinch. The long unattended desk measurement remains open.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
The standard pointer waits for a facing palm before a new action. An ongoing drag or scroll survives a turn. Scripts can opt in to either side. Waking now needs a steady open palm and raised fingers. Stable evidence of a switched hand corrects its side without transferring a held item or starting a pinch. Updated the guides and Luau types. The workspace passed 733 tests, with 24 ignored, including the recorded clicks, back and edge poses, waves, continued drags and scrolls, and swapped tracks. Rust formatting, strict Clippy, the site build and type-checked examples on all four edited pages passed.
<!-- SECTION:FINAL_SUMMARY:END -->
