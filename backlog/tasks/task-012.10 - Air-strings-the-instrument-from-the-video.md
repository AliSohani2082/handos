---
id: TASK-012.10
title: 'Air strings: the instrument from the video'
status: Done
assignee: []
created_date: '2026-12-29T20:58:47Z'
updated_date: '2026-12-31T05:03:04Z'
labels:
  - core
  - luau
  - demo
dependencies:
  - TASK-012.08
  - TASK-012.09
modified_files:
  - examples/air_strings.luau
  - scenarios/air_strings.json
parent_task_id: TASK-012
ordinal: 22000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
The goal that drives this work: hold up both hands, pull a glowing string out of the air, pluck it and hear the note, as in the reel the user shared.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Pinching with both hands and pulling apart leaves a string that can be moved by its ends
- [x] #2 A fingertip crossing a string makes it vibrate, sounds a note that depends on its length, throws sparkles and floats the note name
- [x] #3 A Live Tracking panel at the lower right lists hands, gestures and notes
- [x] #4 handos trace render turns a trace and the script into a video with sound for review without hardware
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1 and #2: air_strings, air_strings_are_tuned_and_taken_down, a_string_does_not_break_when_the_camera_is_mistaken_for_a_moment; both desktops of the test bench.
- #3: to be seen in every rendered video.
- #4: `handos trace render scenarios/air_strings.json --out strings.mp4`.
- A film of rendered hands went through the real tracker: 0 faults offline. With the film as the camera of a running handOs in XFCE, 3 of 4 strings were pulled and all flicks were heard.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
The instrument from the video, in about 300 lines of Luau. Not yet played by a person: the Reel itself is no use as a test film, because it shows the hands from the side and never two pinching ones.
<!-- SECTION:FINAL_SUMMARY:END -->
