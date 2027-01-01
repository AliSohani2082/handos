---
title: Files and directories
description: Find handOs settings, fitted data, package files and temporary session files.
---

handOs uses the XDG base directories for your files. Stop the daemon and commands using its files before removing saved or runtime data.

## Base directories

| Directory | Default | Override |
| --- | --- | --- |
| Configuration | `~/.config/handos/` | `$XDG_CONFIG_HOME/handos/` |
| Data | `~/.local/share/handos/` | `$XDG_DATA_HOME/handos/` |
| State | `~/.local/state/handos/` | `$XDG_STATE_HOME/handos/` |
| Runtime | `$XDG_RUNTIME_DIR/handos/` | Set by the login session. |

For the first three, an unset or relative override falls back to the default under `HOME`. The global option `handos --config FILE` selects a different settings file and uses its parent as the configuration directory for the project. State and data locations stay shared. Some offline project operations can use a `run/` directory under the state directory when `XDG_RUNTIME_DIR` is missing. The daemon and commands that connect to it require `XDG_RUNTIME_DIR`.

## Configuration

| Path inside the configuration directory | Contents and removal |
| --- | --- |
| `handos.yaml` | Settings, package declarations and grants. Removing it restores default settings on the next load. |
| `init.luau` | Your entry script. With no script on disk, handOs uses its bundled starter. Keep a copy of your edits. |
| `modules/` | Luau modules the entry script can load. Keep any referenced modules with the script. |
| `secrets.yaml` | Optional provider and script secrets. Use mode `0600`. handOs rejects a secrets file with any group or other permission bits. |
| `types/handos.d.luau`, `.luaurc`, `.vscode/settings.json` | Editor support written by `handos init`. You can remove these if you no longer need the editor configuration. |

`handos init` creates missing starter and editor files without overwriting existing ones. New files use private mode `0600`. With `--force`, existing files keep their mode.

## Data and state

| Location | Contents and removal |
| --- | --- |
| Data `models/hand_landmarker.task` | Cached MediaPipe model, verified before use. Remove it to force another download. Preserve a verified copy if you run offline. The tracker saves the model to a temporary file in the same directory before moving it into place. |
| Data `packages/<name>/` | Git checkouts of installed packages, including the package's `package.yaml`, entry script and modules. Use `handos pkg remove` to remove a package and its configuration together. |
| State `handos.lock` | Pinned package revisions. Keep it with your package declarations and checkouts to preserve the installed revisions. |
| State `calibration.yaml` | Calibrated reach and pinch. Removing it resets those measurements on restart. |
| State `layout.yaml` | Saved physical arrangement of screens. Removing it discards that arrangement on restart. |
| State `generations/<id>.json` and `generations/history.json` | Saved script generations for rollback and restart recovery. Removing the directory discards saved generations and history. |
| State `store/<package>.json` | Per-script or package values saved with the storage API. Removing them loses the stored values. A corrupt file may be kept beside it with a `.corrupt` suffix. |

Calibration, layout, package pins and generation snapshots use private `0600` files. Package commands that edit an existing settings file preserve its mode. The script store uses a `0700` directory and `0600` files.

## Runtime and logs

| Path inside the runtime directory | Purpose |
| --- | --- |
| `tracker.lock` | A `0600` lock file created to prevent two daemons from running in the same session. The lock releases when the daemon exits. |
| `tracker.sock` | Tracker socket. Its mode depends on the process umask and access is restricted by the private runtime directory. |
| `control.sock` | CLI command socket, set to mode `0600`. |
| `blobs/` | Temporary sound or provider files passed by path. The directory uses `0700` and handOs-created blobs use `0600`. |

The runtime directory must be owned by your user and have mode `0700`. You can remove its leftover contents after stopping the daemon and any automatic restart. Daemon logs go to stderr, which systemd captures in the journal when you use the supplied service. The daemon keeps up to 1,000 recent info, warning and error messages in memory for `handos logs`.

## Other files you may use

- Capture, replay and render commands read and write the paths you give them. This includes traces, choreographies and the scripts, films or backgrounds you select. Capture refuses to overwrite an existing trace. Keep these files if you want to use or replay them again.
- `handos bench` writes `bench/<time>-<revision>.json` under the current directory. These reports can be removed.
- `handos check` may create temporary script-checking files, including definitions for the language server. Package install and update also use temporary checkout directories.
- For live use, the tracker opens the configured camera device, `/dev/video0` by default. Wayland and X11 use the session display connection. The renderer discovers installed fonts. The daemon reads process information under `/proc/` to check tracker ancestry, and the benchmark reads it for CPU and memory measurements. Hyprland uses its socket under `$XDG_RUNTIME_DIR/hypr/`; Sway window operations use its session socket. Wayland Vulkan selection reads driver descriptions under `/usr/share/vulkan/icd.d` and `/etc/vulkan/icd.d` and GPU vendor information under `/sys/class/drm/`.
- With the user service, you install `~/.config/systemd/user/handos.service` in mode `0644`. See [how to remove it](/start/service/).

## Environment variables

| Variable | Use |
| --- | --- |
| `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_RUNTIME_DIR` | Locate the directories above. |
| `PATH` | Find installed commands such as the tracker, providers, Git and audio helpers. |
| `WAYLAND_DISPLAY`, `DISPLAY` | Select the Wayland or X11 connection. The daemon tries Wayland first when that variable is set. |
| `HYPRLAND_INSTANCE_SIGNATURE`, `SWAYSOCK` | Locate compositor IPC for supported features. |
| `VK_DRIVER_FILES`, `VK_ICD_FILENAMES` | Choose Vulkan driver descriptions. These take precedence over `overlay.vulkan_driver`. |
| `HANDOS_LOG` | Log filter, default `info`. |
| `NO_COLOR` | Disable colour in terminal log output. |
| `HANDOS_SECRET_NAME` | Supply the value for a secret named `NAME`. |
| `TMPDIR` | Base for temporary files used by commands such as `handos check`. |
| `OPENCV_VIDEOIO_V4L_SELECT_TIMEOUT` | Tracker camera read timeout setting. The tracker sets it to `1` if absent. |

## Next

- [Settings](/reference/settings/)
- [Commands](/reference/commands/)
