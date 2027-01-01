---
id: TASK-017
title: Everyday hand movements neither click nor wake handOs
status: In Progress
assignee: []
created_date: '2026-12-31T18:33:41Z'
updated_date: '2027-01-01T07:20:52Z'
labels:
  - core
  - gestures
dependencies: []
references:
  - runtime/std/pointer.luau
  - runtime/std/clutch.luau
  - crates/handos-hands/src/identity.rs
  - crates/handos-gesture/src/engine.rs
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
- [ ] #1 A hand that is turned more than about 65 degrees from the camera, or shows its back, neither moves the pointer nor clicks, drags or scrolls
- [ ] #2 A drag or a scroll that has begun goes on while the hand turns
- [ ] #3 `h.std.pointer.setup({ back = true })` makes the back of the hand count as well
- [ ] #4 Of an open palm, only one that is held still with the fingers up wakes handOs; a hand that waves does not
- [ ] #5 Hands that crossed have their right sides again after half a second; that begins no pinch and hands no held item over to the other hand
- [ ] #6 At least 49 of the 50 recorded clicks of a real person still count
- [ ] #7 README and type definitions say so
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
1. Measure which way real clicks and unintended ones face in the recordings, and choose the limit between them.
2. The pointer listens to the palm: turned away, it lets go of nothing that has begun, but starts nothing.
3. The clutch looks at the roll of the hand before it wakes, and the palm has to be held still. Scripts get the same as `hold(seconds, { still = distance })`.
4. Identity: a hand whose label contradicts its side for half a second changes sides, if the other side is free or contradicted as well. The engine treats its fingers as folded, so a closed pinch has to open first.
5. Tests for each, README, types.
<!-- SECTION:PLAN:END -->
