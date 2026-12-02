---
id: TASK-005
title: 'R7: Arm D baseline, the five extension values'
status: To Do
assignee: []
created_date: '2026-12-02T20:04:58Z'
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
- [ ] #1 Arm D implements the Arm protocol and takes the five extension values as input
- [ ] #2 Rule matches the Rust implementation's labels (open, fist, point, peace, thumb_up) on a shared fixture
- [ ] #3 No file under crates/ is modified
- [ ] #4 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->
