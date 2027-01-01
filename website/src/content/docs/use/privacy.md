---
title: Privacy
description: See what handOs reads, what it keeps locally and how to limit scripts' access.
---

The bundled tracker processes camera frames on your computer. The starter script uses the resulting hand positions to control the desktop. It leaves the microphone, screenshots and network requests to scripts that explicitly ask for them.

## When the camera is on

| State | Camera behaviour |
| --- | --- |
| Awake | The tracker reads the camera for hand positions. |
| Asleep with `clutch.wake: both` (the default) or `gesture` | The tracker keeps the camera open to look for an open palm. |
| Asleep with `clutch.wake: hotkey` | The tracker closes the camera. Use your configured keyboard shortcut or `handos wake` to wake it. |
| Paused | `handos pause` closes the camera. Use `handos resume` to resume tracking. |
| Daemon stopped | The bundled tracker stops and releases the camera. |

The live tracker sends hand landmarks to the daemon over a local socket. It does not write webcam footage to disk. If you explicitly run `handos trace record`, the trace stores landmark packets in the file you choose.

## Microphone and screenshots

The microphone opens when a script requests a recording. Look for the `mic` badge with a pulsing red dot at the top right of the overlay while recording. A script cannot turn off this indicator.

A screenshot is captured when a script requests one, for example to turn part of the screen into an image item. Availability on Wayland depends on compositor support. Recordings and captures are kept in memory during ordinary use. When you send one to a provider, handOs makes a private temporary WAV or PNG file and removes it when the call ends.

## What leaves your computer

When the bundled MediaPipe tracker needs its model file, it downloads it over HTTPS from `storage.googleapis.com` and checks it against a pinned SHA-256 hash. The download sends no webcam frames or hand landmarks. Once the model is cached and passes the check, the tracker uses the local copy.

Beyond that download, normal tracking and the starter gestures send no data off the computer. A script can make an HTTP request, or call a provider that sends the inputs you pass it to a remote service. A local provider can process them on your computer. Provider programs run separately from handOs and can make their own network requests.

## What stays on disk

| Location with default XDG paths | What it holds |
| --- | --- |
| `~/.config/handos/` | Your settings and scripts, and `secrets.yaml` if you set up secrets. |
| `~/.local/share/handos/models/` | The cached MediaPipe hand model. |
| `~/.local/state/handos/` | Your calibration, screen layout and any values scripts save in their store. |
| `$XDG_RUNTIME_DIR/handos/blobs/` | Temporary audio and image files for provider calls. The daemon cleans up stale files after a crash on its next start. |

See [Files](/reference/files/) for XDG overrides and the other paths used by handOs.

## Block access in scripts

Set permissions to `false` in `handos.yaml` to block whole capability families for every script, including your own. For example, these settings block recording, screenshots, HTTP, provider calls and launching external commands through the scripting API.

```yaml title="handos.yaml"
permissions:
  audio_record: false
  screen_capture: false
  net: false
  provider: false
  process_spawn: false
```

Run `handos apply` to load the updated settings. `process_spawn` is already off by default. These settings govern the scripting API. To keep the camera off, use pause or hotkey wake as described above. The tracker handles its own model download.

## Next

- [See which permissions you can block](/reference/capabilities/)
- [Choose a provider](/use/providers/)
