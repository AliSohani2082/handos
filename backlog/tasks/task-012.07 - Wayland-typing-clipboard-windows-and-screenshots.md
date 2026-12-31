---
id: TASK-012.07
title: 'Wayland: typing, clipboard, windows and screenshots'
status: Done
assignee: []
created_date: '2026-12-29T20:58:45Z'
updated_date: '2026-12-31T05:03:02Z'
labels:
  - core
  - rust
  - wayland
dependencies:
  - TASK-012.01
modified_files:
  - crates/handos-platform-wayland/Cargo.toml
  - crates/handos-platform-wayland/src/capture.rs
  - crates/handos-platform-wayland/src/clipboard.rs
  - crates/handos-platform-wayland/src/clipboard/transfer.rs
  - crates/handos-platform-wayland/src/compositor_tests.rs
  - crates/handos-platform-wayland/src/hyprland.rs
  - crates/handos-platform-wayland/src/input.rs
  - crates/handos-platform-wayland/src/lib.rs
  - crates/handos-platform-wayland/src/overlay.rs
  - crates/handos-platform-wayland/src/replies.rs
  - crates/handos-platform-wayland/src/sway.rs
  - crates/handos-platform-wayland/src/windows.rs
  - crates/handos-platform/Cargo.toml
  - crates/handos-platform/src/fake.rs
  - crates/handos-platform/src/lib.rs
  - crates/handos-platform/src/typing.rs
parent_task_id: TASK-012
ordinal: 19000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Scripts insert text in any language, read the clipboard and find windows. The M0 spike proved generated keymaps for typing and showed that pasting needs another look.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Text in any script is typed through a virtual keyboard and chords use real key codes
- [x] #2 Clipboard, window list, focus and screenshots work where the compositor offers the protocols and report unsupported elsewhere
- [x] #3 No key stays pressed after a cancel, a reload or a crash
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: the_uploaded_maps_type_unicode_and_switch_to_control_v; in the test bench a real window on labwc receives typed text.
- #2: own_selection_round_trips_text_and_an_image_and_can_be_cleared, a_region_has_buffer_pixels_without_padding_or_inversion, focus_checks_the_reply_and_falls_back_to_lua, missing_optional_globals_leave_the_pointer_and_overlay_available.
- #3: whatever_a_flow_holds_is_released_with_it, stopping_lifts_everything_and_answers_everybody.

The bench found three faults that the unit tests had not
- The first press was lost: overlay, GPU and virtual pointer were set up with the first hand. They are now ready before it.
- The first typed letters were lost on a seat without a keyboard. Programs now get half a second to notice the new one.
- A list of things to draw that had become empty was not presented, so the last picture stayed.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Typing in any script, chords, clipboard, windows and screenshots on Wayland. Tested against a compositor written for the tests and on labwc; Hyprland itself was not available here.
<!-- SECTION:FINAL_SUMMARY:END -->
