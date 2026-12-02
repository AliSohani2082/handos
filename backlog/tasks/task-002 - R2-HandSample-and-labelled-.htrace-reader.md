---
id: TASK-002
title: 'R2: HandSample and labelled .htrace reader'
status: To Do
assignee: []
created_date: '2026-12-02T19:57:16Z'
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
- [ ] #1 HandSample is defined with fields image, world, handedness, t_us, label
- [ ] #2 A reader loads a labelled .htrace segment into a list of HandSample
- [ ] #3 world is None when the trace has no world-landmark flag set, and tests cover that case
- [ ] #4 Round-trip test against an existing traces/*.htrace fixture passes
- [ ] #5 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->
