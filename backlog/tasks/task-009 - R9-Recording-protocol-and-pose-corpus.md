---
id: TASK-009
title: 'R9: Recording protocol and pose corpus'
status: To Do
assignee: []
created_date: '2026-12-02T20:07:13Z'
labels:
  - track-R
  - research
  - python
dependencies:
  - TASK-002
ordinal: 9000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Define and tool the recording protocol for the pose corpus: about 60 frames of landmarks per pose, image and world both, stored as labelled .htrace segments, which is the format traces already use and holds landmarks only. The none class holds ordinary in-between movement plus hard negatives (shapes one finger away from a pose). Recorded by Ali and at least 3 other people at a desk.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 A documented protocol states poses, frames per pose, distances and lighting
- [ ] #2 Tooling records a labelled .htrace segment and refuses to store anything but landmarks
- [ ] #3 The none class includes hard negatives and the protocol says how to record them
- [ ] #4 Per-person labelling supports the leave-one-person-out split in R4
- [ ] #5 No image, video or camera frame is written to disk or committed
- [ ] #6 'uv run ruff check' and 'uv run pytest' pass
<!-- AC:END -->
