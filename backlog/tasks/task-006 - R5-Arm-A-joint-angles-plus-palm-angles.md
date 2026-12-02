---
id: TASK-006
title: 'R5: Arm A, joint angles plus palm angles'
status: To Do
assignee: []
created_date: '2026-12-02T20:05:38Z'
labels:
  - track-R
  - research
  - python
dependencies:
  - TASK-004
ordinal: 6000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Arm A follows Sung et al. 2021: the joint angles of the five fingers plus the palm's three angles, computed from world landmarks, classified by an MLP of 3 x 50 with focal loss.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Arm A implements the Arm protocol; featurize returns the five finger joint angles plus the palm's three angles
- [ ] #2 Features come from world landmarks and the arm reports unavailable when world is None
- [ ] #3 Classifier is an MLP of 3 x 50 trained with focal loss
- [ ] #4 Runs under the R4 harness and reports held-out and leave-one-person-out accuracy
- [ ] #5 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->
