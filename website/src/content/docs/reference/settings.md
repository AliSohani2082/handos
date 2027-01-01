---
title: Settings
description: Look up the keys, defaults and reload behaviour of handos.yaml.
---

Edit `~/.config/handos/handos.yaml` to change how handOs tracks your hands, draws the overlay and runs scripts. If you set `XDG_CONFIG_HOME`, the file is in its `handos` subdirectory. Use `--config FILE` to select another settings file.

## Parsing and reload

A missing or empty file uses the defaults. Omit a key to keep its default, except where a field is required. The parser rejects unknown keys, duplicate keys, anchors, aliases, merge keys and unsupported tags. Use `true` and `false` for booleans. Invalid values stop the settings from loading.

Run `handos apply` to reread the file the daemon started with and load the scripts with the new settings. A failed apply keeps the running scripts and settings. For the two startup-only keys under [Overlay](#overlay), restart the daemon. `handos check` reads settings for its own check. Preview and rollback use the daemon's current settings.

## Tracker

A successful apply restarts the tracker if any tracker setting changed. The daemon appends the socket path, camera, width, height and frame rate as `--socket`, `--camera`, `--width`, `--height` and `--fps`. Starting the daemon with `--tracker PATH` replaces the configured program and its arguments.

| Key | Type | Default | Allowed values and effect |
| --- | --- | --- | --- |
| `command` | List of strings | Automatic | The daemon looks for `handos-tracker` on `PATH` first, then `handos-tracker-mp`. To choose a tracker, give a non-empty program name or path followed by its arguments. |
| `camera` | String | `/dev/video0` | Camera passed to the tracker. |
| `resolution` | Pair of integers | `[640, 480]` | Capture width and height in pixels. Each is a positive 32-bit unsigned integer. |
| `fps` | Number | `30` | Maximum capture rate, greater than 0 and at most 30. The intermediate rate is half this value or the idle rate, whichever is higher. |
| `idle_fps` | Number | `5` | Idle capture rate, greater than 0 and at most `fps`. |
| `filter` | Mapping | See the three image defaults below | One Euro smoothing for image landmarks. Supply all three fields if you set this mapping. |
| `filter.min_cutoff` | Number | `1.5` | Finite and greater than 0. Base cutoff for smoothing slow motion. |
| `filter.beta` | Number | `8.0` | Finite and at least 0. How much the cutoff increases with speed. |
| `filter.d_cutoff` | Number | `1.0` | Finite and greater than 0. Cutoff for smoothing the speed estimate. |
| `filter_world` | Mapping | See the three world defaults below | One Euro smoothing for world landmarks. Supply all three fields if you set this mapping. |
| `filter_world.min_cutoff` | Number | `1.5` | Finite and greater than 0. Base cutoff for smoothing slow motion. |
| `filter_world.beta` | Number | `15.0` | Finite and at least 0. How much the cutoff increases with speed. |
| `filter_world.d_cutoff` | Number | `1.0` | Finite and greater than 0. Cutoff for smoothing the speed estimate. |

## Overlay

Apply changes to `skeleton` with `handos apply`. Restart the daemon for changes to `outputs` or `vulkan_driver`.

| Key | Type | Default | Allowed values and effect |
| --- | --- | --- | --- |
| `outputs` | String or list of strings | `all` | `all` or a non-empty list of connector names such as `[eDP-1, HDMI-A-1]`. Selects where to draw the overlay. |
| `skeleton` | Boolean | `true` | Draw the tracked hand skeleton by default. Scripts can hide it. |
| `vulkan_driver` | Path or null | `null` | Vulkan driver manifest for the Wayland overlay. Leave unset for driver selection. `VK_DRIVER_FILES` or `VK_ICD_FILENAMES` takes precedence if set. |

## Mapping

Apply mapping changes with `handos apply`. An explicit `target` wins over the automatic choice. A saved layout supplies the screen arrangement when the target is `all-outputs`.

| Key | Type | Default | Allowed values and effect |
| --- | --- | --- | --- |
| `target` | String or null | `null` | `active-output` selects the active screen at wake. `all-outputs` spans the outputs. A connector name selects that screen. With `null`, handOs uses `all-outputs` if you saved a layout and `active-output` otherwise. |
| `box` | Two pairs of numbers or null | `null` | Reach box in mirrored camera coordinates as `[[left, top], [right, bottom]]`. Each coordinate is in 0–1 inclusive, with left less than right and top less than bottom. |
| `hand_scale` | Number | `0.6` | Greater than 0 and at most 4. Sets the size of the drawn hand. At 1, the camera picture height fills the screen. |

The explicit `mapping.box` wins over the box in `calibration.yaml`. With neither, handOs uses `[[0.15, 0.15], [0.85, 0.85]]`. Pinch thresholds come from calibration when usable, or from the built-in pinch model. An explicit box still lets handOs use the calibrated pinch. Use `handos calibrate` and `handos layout` to save and activate their results.

## Pointer

Apply changes with `handos apply`. Scripts can read these values through `h.config.pointer`.

| Key | Type | Default | Allowed values and effect |
| --- | --- | --- | --- |
| `hand` | String | `right` | `left` or `right`. Selects the pointer hand. |
| `scroll_gain` | Number | `1.0` | Finite and non-zero within −20 to 20 inclusive. Multiplies standard pointer scrolling. A negative value reverses it. |

## Clutch

Apply changes with `handos apply`. Scripts can read this value through `h.config.clutch`.

| Key | Type | Default | Allowed values and effect |
| --- | --- | --- | --- |
| `wake` | String | `both` | `gesture` and `both` allow gesture wake. `hotkey` disables the gesture and releases the camera while asleep. The wake and toggle commands work with all three values. |

## Control

Apply changes with `handos apply`.

| Key | Type | Default | Allowed values and effect |
| --- | --- | --- | --- |
| `eval` | Boolean | `true` | Allows `handos eval` to run Luau in the daemon. |

## Limits

Apply changes with `handos apply` to load scripts with the new limits. A turn is one uninterrupted piece of script execution.

| Key | Type | Default | Allowed values and effect |
| --- | --- | --- | --- |
| `vm_memory_mib` | Integer | `64` | 8–1024 MiB inclusive. Caps script VM memory. |
| `turn_soft_ms` | Number | `2.0` | Greater than 0 and at most `turn_hard_ms`. Warns when a turn runs too long. |
| `turn_hard_ms` | Number | `50.0` | At least `turn_soft_ms` and at most 1000. Interrupts a turn that runs too long. |

## Permissions

Apply changes with `handos apply`. These booleans set ceilings for all scripts, including yours. A false value blocks the capability family. A true value lets the normal capability checks decide whether a script has access.

| Key | Type | Default | Effect |
| --- | --- | --- | --- |
| `input_pointer` | Boolean | `true` | Pointer movement, buttons and scrolling. |
| `input_keyboard` | Boolean | `true` | Keyboard input. |
| `clipboard_read` | Boolean | `true` | Reading the clipboard. |
| `clipboard_write` | Boolean | `true` | Writing the clipboard. |
| `screen_capture` | Boolean | `true` | Capturing the screen. |
| `windows_read` | Boolean | `true` | Reading window information. |
| `windows_focus` | Boolean | `true` | Focusing windows. |
| `audio_record` | Boolean | `true` | Recording audio. |
| `audio_play` | Boolean | `true` | Playing audio. |
| `control` | Boolean | `true` | Script control of handOs. |
| `net` | Boolean | `true` | Network requests. |
| `provider` | Boolean | `true` | Calling providers. |
| `secret` | Boolean | `true` | Access to named secrets. |
| `fs_read` | Boolean | `true` | Reading files through the scripting API. |
| `process_spawn` | Boolean | `false` | Launching external processes. |

## Audio

Apply changes with `handos apply`.

| Key | Type | Default | Allowed values and effect |
| --- | --- | --- | --- |
| `max_seconds` | Integer | `60` | 1–3600 seconds inclusive. Maximum audio recording length. |
| `sound` | Boolean | `true` | Enables sound playback. |

## Providers

`providers` is a mapping from provider names to settings. It defaults to `{}`. Apply changes with `handos apply`.

| Key under a provider name | Type | Default | Allowed values and effect |
| --- | --- | --- | --- |
| `command` | List of strings | Required | First entry must be a non-empty program name or path. The rest are its arguments. |
| `secrets` | List of strings | `[]` | Names from `secrets.yaml` to pass to the provider. |

## Packages

`packages` is a mapping from package names to settings. It defaults to `{}`. Names have 1–64 lowercase ASCII letters, digits or hyphens. The name `init` is reserved. Enabled packages load in the order you write them. Run `handos apply` to load the new package configuration.

| Key under a package name | Type | Default | Allowed values and effect |
| --- | --- | --- | --- |
| `source` | String | Required | Non-empty Git URL or local repository path used by package management. |
| `rev` | String or null | `null` | Optional Git revision to install or fetch. |
| `allow` | List of strings | `[]` | Known capabilities granted to this package, subject to the permission ceilings. |
| `enabled` | Boolean | `true` | Load this installed package when loading scripts. |

## Complete example

This file spells out the defaults, including empty mappings for providers and packages.

```yaml title="handos.yaml"
tracker:
  camera: /dev/video0
  resolution: [640, 480]
  fps: 30
  idle_fps: 5
  filter: {min_cutoff: 1.5, beta: 8.0, d_cutoff: 1.0}
  filter_world: {min_cutoff: 1.5, beta: 15.0, d_cutoff: 1.0}
overlay:
  outputs: all
  skeleton: true
  vulkan_driver: null
mapping:
  target: null
  box: null
  hand_scale: 0.6
pointer:
  hand: right
  scroll_gain: 1.0
clutch:
  wake: both
control:
  eval: true
limits:
  vm_memory_mib: 64
  turn_soft_ms: 2
  turn_hard_ms: 50
permissions:
  input_pointer: true
  input_keyboard: true
  clipboard_read: true
  clipboard_write: true
  screen_capture: true
  windows_read: true
  windows_focus: true
  audio_record: true
  audio_play: true
  control: true
  net: true
  provider: true
  secret: true
  fs_read: true
  process_spawn: false
audio:
  max_seconds: 60
  sound: true
providers: {}
packages: {}
```

## Next

- [Commands](/reference/commands/)
- [Calibrate your reach and pinch](/use/calibrate/)
- [Capabilities](/reference/capabilities/)
