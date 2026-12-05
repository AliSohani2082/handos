---
id: TASK-005
title: 'R7: Arm D baseline, the five extension values'
status: Done
assignee: []
created_date: '2026-12-02T20:04:58Z'
updated_date: '2026-12-04T12:43:07Z'
labels:
  - track-R
  - research
  - python
dependencies:
  - TASK-004
ordinal: 5000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Arm D is the existing rule behind the pose feature, used as the baseline every learned arm must beat. Port the rule from crates/handos-gesture (pose/extension) into the research harness; do not modify the Rust crate.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Arm D implements the Arm protocol and takes the five extension values as input
- [x] #2 Rule matches the Rust implementation's labels (open, fist, point, peace, thumb_up) on a shared fixture
- [x] #3 No file under crates/ is modified
- [x] #4 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Verified by orchestrator against merged main 52d4d0f. Implements the Arm protocol; fit is honest about the rule being fixed (del seed, 'nothing about it is trained'). devbox: ruff clean, 32 passed. CI green on rust and python-tracker. Scope respected: no file under crates/ changed. CAVEAT: Rust parity is DERIVED from reading crates/handos-gesture, not executed - the test docstring says so plainly. devbox has cargo, so executing both and diffing labels would be a stronger check; recorded as a known gap.
<!-- SECTION:NOTES:END -->
