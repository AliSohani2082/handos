---
id: TASK-012.07
title: 'Wayland: typing, clipboard, windows and screenshots'
status: Done
assignee: []
created_date: '2026-12-29T20:58:45Z'
updated_date: '2026-12-31T16:30:09Z'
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
  - crates/handos-platform-x11/src/clipboard.rs
  - crates/handos-platform/Cargo.toml
  - crates/handos-platform/src/clipboard.rs
  - crates/handos-platform/src/fake.rs
  - crates/handos-platform/src/lib.rs
  - crates/handos-platform/src/typing.rs
  - crates/handos-host/src/actions.rs
  - crates/handos/src/layout_cmd.rs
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
- #2: another_program_gets_text_and_an_image_until_they_are_cleared, what_was_just_copied_is_there_at_once_until_another_program_copies, a_region_has_buffer_pixels_without_padding_or_inversion, focus_checks_the_reply_and_falls_back_to_lua, missing_optional_globals_leave_the_pointer_and_overlay_available.
- #3: whatever_a_flow_holds_is_released_with_it, stopping_lifts_everything_and_answers_everybody.

The bench found three faults that the unit tests had not
- The first press was lost: overlay, GPU and virtual pointer were set up with the first hand. They are now ready before it.
- The first typed letters were lost on a seat without a keyboard. Programs now get half a second to notice the new one.
- A list of things to draw that had become empty was not presented, so the last picture stayed.

Tried on Hyprland 0.57.2 on 2026-12-31, in an emulated computer with two screens, one of them at scale 1.25 and its settings in Lua
- Right there: doctor, the overlay on both screens, clicks, double clicks, drags, scrolling, typed Persian and English text, chords, outputs, windows, focus, screenshots, `handos layout`, and all eight acts of the scene `pointer`.
- Repaired: `handos layout` said "Applied" and moved nothing, because Hyprland no longer knows the request `keyword`, and hyprctl ends with 0 all the same. What a script had just copied could not be read back. The small hand covered the mode badge on low screens. The keyboard layout had no name.

A paste puts the clipboard back
- Before a paste, handOs reads what is on the clipboard in all its formats, but only one picture (64 formats, 64 MiB and 700 ms at most). It puts that back when nobody has fetched the pasted content for 250 ms, at the latest 1.25 s after the shortcut. What no application fetches within 1 s stays.
- A program that takes every copy over keeps what handOs pasted. The clipboard manager of an X11 desktop is recognised; XFCE has one that takes pictures over.
- Evidence: a_paste_puts_the_clipboard_back_after_the_application_has_fetched_it and six more in the host; a_page_comes_back_with_all_its_formats_after_a_paste on Wayland and on X11. Texts and a picture were pasted into a GTK window and texts into a terminal, on XFCE, labwc (no terminal) and Hyprland; the HTML page copied before was there again each time.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Typing in any script, chords, clipboard, windows and screenshots on Wayland. A paste puts the clipboard back as it was. Tested against a compositor written for the tests, on labwc, and on Hyprland 0.57.2 in an emulated computer. Not run on a computer with a graphics card yet.
<!-- SECTION:FINAL_SUMMARY:END -->
