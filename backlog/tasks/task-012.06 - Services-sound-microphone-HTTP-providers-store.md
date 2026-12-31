---
id: TASK-012.06
title: 'Services: sound, microphone, HTTP, providers, store'
status: Done
assignee: []
created_date: '2026-12-29T20:58:44Z'
updated_date: '2026-12-31T05:03:02Z'
labels:
  - core
  - rust
dependencies:
  - TASK-012.01
modified_files:
  - crates/handos-services/Cargo.toml
  - crates/handos-services/src/audio/device.rs
  - crates/handos-services/src/audio/microphone.rs
  - crates/handos-services/src/audio/mod.rs
  - crates/handos-services/src/audio/pipe.rs
  - crates/handos-services/src/audio/resample.rs
  - crates/handos-services/src/audio/reverb.rs
  - crates/handos-services/src/audio/samples.rs
  - crates/handos-services/src/audio/speaker.rs
  - crates/handos-services/src/audio/string.rs
  - crates/handos-services/src/audio/synth.rs
  - crates/handos-services/src/audio/synth/tests.rs
  - crates/handos-services/src/exec.rs
  - crates/handos-services/src/files.rs
  - crates/handos-services/src/http.rs
  - crates/handos-services/src/images.rs
  - crates/handos-services/src/jobs.rs
  - crates/handos-services/src/lib.rs
  - crates/handos-services/src/process.rs
  - crates/handos-services/src/provider.rs
  - crates/handos-services/src/secrets.rs
  - crates/handos-services/src/store.rs
  - crates/handos-services/src/sync.rs
  - crates/handos-services/src/tests.rs
  - crates/handos-services/src/wav.rs
parent_task_id: TASK-012
ordinal: 18000
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Flows such as dictation need the outside world, and an instrument needs sound within a few milliseconds. None of it may block the script or the main thread.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Notes and clips play with a plucked string, bell and sine voice; the synthesiser also renders offline
- [x] #2 Recording, HTTP, provider processes and exec honour timeouts and cancellation
- [x] #3 The store and secrets follow the documented files and permissions
<!-- AC:END -->

## Implementation Notes

<!-- SECTION:NOTES:BEGIN -->
Evidence
- #1: strings_are_in_tune_from_c2_to_c7, a_clip_is_played_at_its_own_speed_and_released; the videos of `handos trace render` get their sound from the same synthesiser.
- #2: a_silent_server_is_a_timeout, a_cancelled_call_tells_the_provider_and_leaves_the_others_alone, a_command_that_takes_too_long_times_out_and_its_whole_group_ends, a_cancelled_recording_closes_the_device_and_never_calls_done.
- #3: values_survive_a_restart_in_private_files, a_file_others_can_read_is_refused_with_the_remedy.
<!-- SECTION:NOTES:END -->

## Final Summary

<!-- SECTION:FINAL_SUMMARY:BEGIN -->
Sound, microphone, HTTP, providers, commands, store and secrets, all with timeouts and cancellation. This server has no sound card, so speakers and microphone are only tested through stand-ins.
<!-- SECTION:FINAL_SUMMARY:END -->
