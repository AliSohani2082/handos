---
id: TASK-004
title: 'R4: Arm interface and leave-one-person-out harness'
status: Done
assignee: []
created_date: '2026-12-02T20:04:55Z'
updated_date: '2026-12-04T12:07:26Z'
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
- [x] #1 Arm protocol matches the agreed signature exactly, including the trailing none column in predict_proba
- [x] #2 Harness runs an arm on a fixed split and reports held-out accuracy
- [x] #3 Harness supports leave-one-person-out so the 'other people' bar can be measured
- [x] #4 Same seed gives identical results across two runs, covered by a test
- [x] #5 Harness measures and reports retrain wall-clock time
- [x] #6 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Verified by orchestrator against merged main b2647cf. Arm protocol matches the agreed signature exactly (name, featurize, fit with keyword-only seed, predict_proba) and carries a docstring telling later tasks not to change it. Only numpy>=2.0 added, no ML framework. devbox: ruff clean, 21 passed. Harness exercised on synthetic arrays; no real corpus exists until TASK-009.
<!-- SECTION:NOTES:END -->
