---
id: TASK-012.09
title: Standard library and type definitions in Luau
status: Done
assignee: []
created_date: '2026-12-29T20:58:47Z'
updated_date: '2026-12-31T05:03:03Z'
labels:
  - core
  - luau
dependencies:
  - TASK-012.05
modified_files:
  - runtime/starter.luau
  - runtime/std/clutch.luau
  - runtime/std/draw.luau
  - runtime/std/init.luau
  - runtime/std/items.luau
  - runtime/std/music.luau
  - runtime/std/pointer.luau
  - runtime/std/voice.luau
  - runtime/std/widgets.luau
  - runtime/types/handos.d.luau
parent_task_id: TASK-012
ordinal: 21000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
People start from the built-in gestures and change them. Shipping pointer, clutch and dictation as Luau modules proves the API and gives editors types to complete against.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 std.pointer replays the M1 traces with the same clicks as the Rust recogniser it replaces
- [x] #2 handos.d.luau matches the live API
- [x] #3 std has the clutch, dictation and music helpers with tests
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: the_pointer_clicks_when_a_person_does: 49 of 50 recorded clicks, 2 elsewhere.
- #2: names_match_the_live_api, option_tables_match_what_the_functions_take, every_example_can_be_pasted_into_a_script; `luau-lsp` accepts all scripts in strict mode.
- #3: a_palm_wakes_and_a_fist_sends_to_sleep, speech_becomes_text, notes_have_names_and_scales and 18 more in tests/std_library.rs.

Decisions
- A thumb-middle pinch that does not move is a right click, however slow. Once it moves, the page follows the hand from where the fingers closed.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Pointer, clutch, items, dictation and music are Luau modules that users can copy (`handos api --std pointer`), with types for editors. The Rust versions of the gestures are gone.
<!-- SECTION:FINAL_SUMMARY:END -->
