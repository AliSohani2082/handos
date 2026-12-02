---
id: TASK-001
title: 'R1: Scaffold research/learned-poses and DATA.md'
status: To Do
assignee: []
created_date: '2026-12-02T19:57:14Z'
labels:
  - track-R
  - research
  - python
dependencies: []
ordinal: 1000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Create the Python research project for track R under research/learned-poses/ (uv, ruff, pytest), plus DATA.md recording the licence of every dataset the track may use. No daemon or Rust code is touched. Track R must not edit M1 Phase D files.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 research/learned-poses/pyproject.toml exists and 'uv sync' succeeds in that directory
- [ ] #2 'uv run ruff check' and 'uv run pytest' both pass (a placeholder test is acceptable)
- [ ] #3 DATA.md lists HaGRID and the Kaggle ASL fingerspelling landmarks with licence, URL and what is used (landmark annotations only)
- [ ] #4 DATA.md states that images, video and camera frames are never committed or downloaded
- [ ] #5 No file outside research/learned-poses/, DATA.md and .gitignore is modified
<!-- AC:END -->
