---
id: TASK-003
title: 'R3: Virtual-keypoint normalization (Sung et al.)'
status: To Do
assignee: []
created_date: '2026-12-02T20:04:51Z'
labels:
  - track-R
  - research
  - python
dependencies:
  - TASK-002
ordinal: 3000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Implement the shared normalization every arm uses, following Sung et al. 2021 (arXiv 2111.00038) as the design doc specifies: centre is the mean of landmarks 5, 9 and 17; rotation comes from the sum of vectors p0-p9 and p17-p5; scale is the distance from the centre to the farthest of those knuckles; left hands are mirrored so one recording serves both hands. This is the same transform the daemon will expose as the align feature.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Centre, rotation and scale match the definitions in docs/design/04-specs/01-tracking-and-gestures.md under Learned poses
- [ ] #2 Left hands are mirrored; a left and a mirrored-right sample of the same pose normalize to within 1e-6
- [ ] #3 Normalized output is invariant to translation and uniform scale of the input, covered by tests
- [ ] #4 Rotation stays defined when the hand faces the camera, covered by a test
- [ ] #5 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->
