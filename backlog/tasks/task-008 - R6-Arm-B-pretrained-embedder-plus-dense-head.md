---
id: TASK-008
title: 'R6: Arm B, pretrained embedder plus dense head'
status: To Do
assignee: []
created_date: '2026-12-02T20:07:10Z'
labels:
  - track-R
  - research
  - python
dependencies:
  - TASK-004
  - TASK-007
ordinal: 8000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Arm B is the design doc's default: the 21 normalized image landmarks (x, y) through a pretrained 128-dimensional embedder of 42-256-256-128, with the palm's three angles joining at the head, then a dense head with focal loss. Depends on the pretrained weights from R8. Phase C measured a closed pinch at 0.49 hu median in world space against 0.10 hu in image space, which is why this arm reads normalized image landmarks.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Embedder is 42-256-256-128 and is frozen during head training
- [ ] #2 The palm's three angles join at the head, not at the embedder input
- [ ] #3 Head is dense and trained with focal loss; output is one column per pose plus none
- [ ] #4 Embedder weights load from a checksummed versioned file and the checksum is verified on load
- [ ] #5 Runs under the R4 harness and reports held-out and leave-one-person-out accuracy
- [ ] #6 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->
