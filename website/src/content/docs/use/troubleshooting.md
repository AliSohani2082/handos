---
title: Troubleshooting
description: Find out why handOs fails to start or why the camera, desktop, gestures, scripts or sound misbehave.
---

Run `handos doctor` from your desktop session to check the installation. For a service, read `journalctl --user -u handos`. When the daemon is running, `handos status` shows its current state and `handos logs` shows recent messages.

## Starting

| What you see | What to do |
| --- | --- |
| `set XDG_RUNTIME_DIR` | Run from your graphical login session, as your own user. |
| `daemon already running` | Use the running daemon or stop it before starting another. Check `systemctl --user status handos` if you did not start it in a terminal. |
| A path followed by `must be a private directory owned by this user (0700)` | Stop the daemon if it is running. Check the owner and mode of the reported runtime directory. If it is your directory, `chmod 700` restores the required mode. |
| `the daemon is not running (no` followed by a socket path | Start the daemon and check its startup log if it exits. This CLI error has exit status 3. |
| The daemon exits after reading settings | Run `handos doctor`, fix the reported settings error and retry. |

## Tracker and camera

| What you see | What to do |
| --- | --- |
| `could not start tracker` | Read the error field in the log. Check that the configured command exists and is executable on the daemon's `PATH`. Reinstall the tracker or use its full path. |
| `cannot open camera /dev/video0` | Check whether another application has the camera open, whether your user can open it and whether the device is the right one. Use `v4l2-ctl --list-devices` if available and set `tracker.camera` for a different device. |
| `camera stopped delivering frames` or `the tracker stopped answering: it is started again` | Check the camera connection, then stop the daemon and run `handos doctor` to probe it. If the probe reports a low frame rate, try brighter lighting. |
| `model SHA-256 mismatch at` followed by a path | Remove the cached model and restart with network access, or copy a verified model from a working installation of the same version. |
| `ignoring a packet from the tracker` with `incompatible tracker protocol` or `unsupported HandFrame protocol version` | Reinstall the daemon and tracker together from the same checkout and restart. |

A low rate in `handos status` can be normal when you hold still or take your hands out of view. The camera probe measures frame delivery directly. Stop the daemon before probing since the check skips it while the daemon is up.

## Desktop

- If the log contains `WAYLAND_DISPLAY is unset` or `DISPLAY is unset`, check the environment in the shell or [systemd user manager](/start/service/).
- If the Wayland check reports `zwlr_virtual_pointer_manager_v1 missing: the pointer cannot be driven`, use a supported Wayland compositor or log in to an X11 session. See [requirements](/start/install/).
- If the Vulkan adapter check fails, check the installed Vulkan drivers and any `overlay.vulkan_driver` override. Run `handos doctor` again from the same session.
- If the X11 log says `an X11 compositor improves the overlay's transparency`, enable compositing in your window manager.
- If your pointer goes to the wrong display, check `mapping.target` and your [screen arrangement](/use/screens/).

## Gestures

- If an open palm does nothing, check whether you set `clutch.wake: hotkey`. Try `handos wake`. If you paused the tracker, run `handos resume`.
- If pinches fire too early or fail to click, face your palm towards the camera and [calibrate your pinch](/use/calibrate/). Try `handos inspect` to see gesture scores as you move.
- If you cannot reach the edges, calibrate your reach. Check `handos status` and look for a `mapping.box` override in settings.
- If calibration stops and the log says `calibration timed out`, start again and hold each prompted position until the ring fills.

## Scripts

Run `handos check` to find load errors. If the daemon logs a message beginning with `not loaded:`, read the rest of that line for the reason. If a running script fails, read `handos logs` for its error. Use `handos rollback` if you need to return to a previous applied script.

If the log says `the scripts hang; going to sleep`, check the recent script messages and review any handler that does long-running work. See [Debugging scripts](/scripting/debugging/).

## Sound

If the log starts with `no sound output:`, read the device errors that follow it. Check that `audio.sound` is enabled. handOs tries ALSA and then available `pw-cat` or `pacat` helpers. On a PipeWire system, check that your session can play sound and that either the PipeWire ALSA plug-in or `pw-cat` is installed.

## Next

- [Settings](/reference/settings/)
- [Files and directories](/reference/files/)
