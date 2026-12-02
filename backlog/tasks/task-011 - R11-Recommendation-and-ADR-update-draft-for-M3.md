---
id: TASK-011
title: 'R11: Recommendation and ADR update draft for M3'
status: To Do
assignee: []
created_date: '2026-12-02T20:07:57Z'
labels:
  - track-R
  - research
  - docs
dependencies:
  - TASK-010
ordinal: 11000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Recommend which arm M3 should build in handos-learn, with the evidence from R10, and draft the ADR update. The Claude Doc is the source of truth: the draft goes in the task and docs/, and Ali updates the doc first, then re-exports. Never edit docs/design by hand.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Recommendation names one arm and cites the R10 numbers that justify it
- [ ] #2 States explicitly what would reopen the decision
- [ ] #3 ADR draft follows the format of the existing records in docs/design/06-decisions.md
- [ ] #4 No file under docs/design/ is edited by hand
- [ ] #5 Notes any bar that no arm met, rather than rounding up to a pass
<!-- AC:END -->
