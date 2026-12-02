---
id: TASK-004
title: 'R4: Arm interface and leave-one-person-out harness'
status: To Do
assignee: []
created_date: '2026-12-02T20:04:55Z'
labels:
  - track-R
  - research
  - python
dependencies:
  - TASK-003
ordinal: 4000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Define the shared Arm protocol and the evaluation harness all arms run under. Do not change the Arm interface without telling Ali: name, featurize(HandSample)->ndarray, fit(X, y, seed), predict_proba(X)->poses in label order then none.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Arm protocol matches the agreed signature exactly, including the trailing none column in predict_proba
- [ ] #2 Harness runs an arm on a fixed split and reports held-out accuracy
- [ ] #3 Harness supports leave-one-person-out so the 'other people' bar can be measured
- [ ] #4 Same seed gives identical results across two runs, covered by a test
- [ ] #5 Harness measures and reports retrain wall-clock time
- [ ] #6 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->
