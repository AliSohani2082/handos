---
id: TASK-010
title: 'R10: Spike 5 evaluation report, all arms on the same recordings'
status: To Do
assignee: []
created_date: '2026-12-02T20:07:54Z'
updated_date: '2026-12-02T20:24:31Z'
labels:
  - track-R
  - research
  - python
dependencies:
  - TASK-005
  - TASK-006
  - TASK-008
  - TASK-009
ordinal: 10000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Run arms A, B and D on the same recordings under the R4 harness and report every arm against spike 5's pass bars. Arm C (the wrist-fixed frame) is owned by another agent on exp/wrist-fixed-frame: do not touch that branch or its worktree; read its published numbers only. Pass bars: at least 95 percent held-out, at least 85 percent on other people, at most 1 false activation per hour, at most 2 s retrain.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Report gives held-out accuracy, other-people accuracy, false activations per hour and retrain time for arms A, B and D
- [ ] #2 Every number reported for arms A, B and D is produced by the R4 harness from a fixed seed and is reproducible
- [ ] #3 Arms A, B and D are each marked pass or fail against all four bars
- [ ] #4 Arm C is reported only as a cited figure from the wrist-fixed-frame work, is not re-run here, and is not marked pass or fail against these bars
- [ ] #5 No synthetic recording is presented as real; synthetic data is labelled as such
- [ ] #6 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->
