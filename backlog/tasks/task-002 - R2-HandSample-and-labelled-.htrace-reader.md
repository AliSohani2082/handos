---
id: TASK-002
title: 'R2: HandSample and labelled .htrace reader'
status: Done
assignee: []
created_date: '2026-12-02T19:57:16Z'
updated_date: '2026-12-02T21:58:39Z'
labels:
  - track-R
  - research
  - python
dependencies:
  - TASK-001
ordinal: 2000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Define the HandSample record and read labelled .htrace segments into it. HandSample carries image (21x3 normalized), world (21x3 metres or None), handedness, t_us and label. This is the shared input type every arm consumes.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 HandSample is defined with fields image, world, handedness, t_us, label
- [x] #2 A reader loads a labelled .htrace segment into a list of HandSample
- [x] #3 world is None when the trace has no world-landmark flag set, and tests cover that case
- [x] #4 Round-trip test against an existing traces/*.htrace fixture passes
- [x] #5 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Verified by orchestrator against merged main 15b10ac. HandSample fields are exactly image/world/handedness/t_us/label with world typed Landmarks|None. test_world_is_none_without_flag covers the cleared flags bit 0; test_round_trip_against_real_fixture covers a real traces/*.htrace. On devbox: ruff All checks passed, pytest 6 passed. Scope respected: only htrace.py and test_htrace.py added.
<!-- SECTION:NOTES:END -->
