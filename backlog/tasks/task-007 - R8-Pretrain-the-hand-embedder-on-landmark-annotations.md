---
id: TASK-007
title: 'R8: Pretrain the hand embedder on landmark annotations'
status: To Do
assignee: []
created_date: '2026-12-02T20:05:44Z'
labels:
  - track-R
  - research
  - python
dependencies:
  - TASK-003
ordinal: 7000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Pretrain the 128-dimensional embedder once, offline, by classifying the landmark annotations of HaGRID (18 gestures plus no_gesture, 21 image landmarks per hand), following Uboweja et al. 2023 (arXiv 2309.10858) but with a per-frame classification loss instead of the paper's sequence loss, because this data is per frame. Google's Kaggle ASL fingerspelling landmarks are the second source if HaGRID proves too narrow. LANDMARKS ONLY: never download HaGRID's images.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Only HaGRID landmark annotations are downloaded; no image or video file is fetched or committed
- [ ] #2 HaGRID licence is checked and recorded in DATA.md before use
- [ ] #3 Embedder architecture is 42-256-256-128 and trains with a per-frame classification loss
- [ ] #4 Weights are written as a versioned file with a recorded SHA-256 checksum
- [ ] #5 Training is reproducible from a fixed seed, covered by a test on a small subset
- [ ] #6 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->
