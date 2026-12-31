---
id: TASK-012.03
title: 'Renderer: text, images, shapes and a software rasteriser'
status: Done
assignee: []
created_date: '2026-12-29T20:58:42Z'
updated_date: '2026-12-31T05:03:00Z'
labels:
  - core
  - rust
dependencies:
  - TASK-012.01
modified_files:
  - crates/handos-render/Cargo.toml
  - crates/handos-render/src/bitmap.rs
  - crates/handos-render/src/display_list.rs
  - crates/handos-render/src/draw.wgsl
  - crates/handos-render/src/gpu.rs
  - crates/handos-render/src/instance.rs
  - crates/handos-render/src/lib.rs
  - crates/handos-render/src/offscreen.rs
  - crates/handos-render/src/renderer.rs
  - crates/handos-render/src/showcase.rs
  - crates/handos-render/src/skeleton.rs
  - crates/handos-render/src/skeleton.wgsl
  - crates/handos-render/src/soft.rs
  - crates/handos-render/src/tests.rs
  - crates/handos-render/src/type_engine.rs
parent_task_id: TASK-012
ordinal: 15000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The overlay can only draw lines and dots. The canvas needs text in any script (Persian included), images, rounded shapes, glow and the slime tether, and the drawing must be checkable on machines without a GPU.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Every display list primitive is drawn by the GPU pipeline and by the software rasteriser with matching output
- [x] #2 Persian text is shaped right to left and notes such as E♭5 render
- [x] #3 An unchanged scene costs no new GPU uploads
<!-- AC:END -->

## Implementation Plan

<!-- SECTION:PLAN:BEGIN -->
One SDF instance pipeline for every primitive, cosmic-text for text, a CPU rasteriser over the same instances for tests
<!-- SECTION:PLAN:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: vulkan_matches_software_and_reuses_unchanged_uploads draws one list with both and compares the pictures (with Mesa's software Vulkan driver).
- #2: persian_letters_join_and_run_right_to_left, a_note_name_has_a_width_and_draws.
- #3: the same test as #1 counts uploads; text_that_only_moves_fades_or_turns_is_neither_shaped_nor_painted_again.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Shapes, glow, text and pictures are drawn by a wgpu pipeline and by a software rasteriser, which also paints the X11 overlay and the rendered videos. Not run on a real GPU yet.
<!-- SECTION:FINAL_SUMMARY:END -->
