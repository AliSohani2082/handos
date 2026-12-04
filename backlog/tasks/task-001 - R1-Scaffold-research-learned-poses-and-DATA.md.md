---
id: TASK-001
title: 'R1: Scaffold research/learned-poses and DATA.md'
status: Done
assignee: []
created_date: '2026-12-02T19:57:14Z'
updated_date: '2026-12-04T10:29:15Z'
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
- [x] #1 research/learned-poses/pyproject.toml exists and 'uv sync' succeeds in that directory
- [x] #2 'uv run ruff check' and 'uv run pytest' both pass (a placeholder test is acceptable)
- [x] #3 DATA.md lists HaGRID and the Kaggle ASL fingerspelling landmarks with licence, URL and what is used (landmark annotations only)
- [x] #4 DATA.md states that images, video and camera frames are never committed or downloaded
- [x] #5 No file outside research/learned-poses/, DATA.md and .gitignore is modified
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Verified by orchestrator against merged main 939ee90. devbox: uv sync clean, ruff All checks passed, pytest 1 passed. Scope respected: only DATA.md and research/learned-poses/** changed. DATA.md states the landmarks-only rule and cites each licence to its own source, flagging HaGRID as a variant of CC BY-SA 4.0 rather than plain CC BY-SA.
<!-- SECTION:NOTES:END -->
