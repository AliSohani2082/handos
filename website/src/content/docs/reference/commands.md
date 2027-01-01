---
title: Commands
description: Look up handos commands, options, output and exit codes.
---

Use `handos` to run the daemon, change its state, work on scripts, and record or replay hand tracking. Square brackets in command syntax mark optional arguments.

## Global options

| Option | Effect |
| --- | --- |
| `--config FILE` | Select a settings file. Defaults to `~/.config/handos/handos.yaml`, or `$XDG_CONFIG_HOME/handos/handos.yaml` when set. Commands that contact a running daemon still use that daemon's session and startup settings path. |
| `-h`, `--help` | Print usage for the command at that position. Use `handos help [COMMAND]` for help by name, including nested commands. |
| `-V`, `--version` | Print the handos version at the top level. |

Help and version need no daemon. For example, run `handos trace render --help`.

## Run

### daemon

`handos daemon [--tracker PATH] [--record FILE] [--headless] [--replay FILE [--speed X]]`

Starts the daemon in the foreground. No existing daemon needed. It logs to stderr. Example: `handos daemon`.

| Option | Effect |
| --- | --- |
| `--tracker PATH` | Override the [tracker selection](/reference/settings/#tracker) for this run. |
| `--record FILE` | Write valid tracker packets to a new trace file while the daemon runs. By default it records nothing. |
| `--headless` | Run the pipeline without drawing or sending desktop input. By default desktop output is enabled. |
| `--replay FILE` | Use a trace or a JSON choreography in place of live tracking. By default the daemon starts the tracker. |
| `--speed X` | Replay at a finite rate greater than zero. Defaults to 1 and requires `--replay` when explicitly supplied. |

### status

Needs the daemon. Prints its state as formatted JSON, including mode, tracker state and rate, outputs, target, Vulkan driver and calibration source. Example: `handos status`.

### toggle

Needs the daemon. Wakes if asleep and sleeps otherwise. Prints the resulting mode. Example: `handos toggle`.

### sleep

Needs the daemon. Puts handOs to sleep and prints the resulting mode. Example: `handos sleep`.

### wake

Needs the daemon. Wakes handOs and prints the resulting mode. Example: `handos wake`.

### pause

Needs the daemon. Turns off the camera while keeping the mode and prints `paused`. Example: `handos pause`.

### resume

Needs the daemon. Resumes automatic camera operation and prints `resumed`. The current mode and wake settings determine whether tracking runs. Example: `handos resume`.

## Set up

### doctor

Checks the desktop, GPU, tracker, model and camera. No daemon needed. Prints diagnostic results and returns 1 if checks fail. Example: `handos doctor`.

### init

`handos init [--force]` writes starter settings, a script and editor configuration. No daemon needed. It reports which files it writes or keeps. Existing files are kept by default. Use `--force` to replace them. Example: `handos init`.

### layout

Needs the daemon. Opens the interactive screen arrangement editor. Saving applies the arrangement and reports where it was saved. On Hyprland, the command can also print monitor rules and offer to apply them for the current compositor session. Example: `handos layout`.

### calibrate

`handos calibrate [--seconds S] [--output NAME]` needs the daemon. Follow the on-screen prompts to measure reach and pinch. The command reports progress and prints the saved calibration path, reach box and pinch thresholds.

| Option | Effect |
| --- | --- |
| `--seconds S` | Hold each position for this many seconds. Defaults to 1. Allowed range is 0.1–10 inclusive. |
| `--output NAME` | Select a connector or use `all` for the saved arrangement. If the arrangement is missing, `all` opens the layout editor first. Omit the option for automatic selection or an interactive choice. |

Example: `handos calibrate --output eDP-1 --seconds 2`.

## Scripts

For `check`, `apply` and `preview`, optional `PATH` selects a Luau file or a directory containing `init.luau`. Omit it to use your project's script.

### check

`handos check [PATH]` loads and checks scripts offline. Prints diagnostics or a summary of the scripts and their registrations. Example: `handos check ./my-script.luau`.

### apply

`handos apply [PATH] [--watch]` needs the daemon. It checks locally, then asks the daemon to load the settings and scripts. Type-check errors warn. If loading fails, the previous scripts keep running. Success prints the generation number and package names. By default it runs once. With `--watch` it applies again when files change, until Ctrl-C. Example: `handos apply --watch`.

### preview

`handos preview [PATH]` needs the daemon. It temporarily runs scripts with desktop actions announced, prints the preview generation and streams notices. Press Ctrl-C to return to the applied scripts. From another terminal, `handos preview --stop` ends the preview and prints `preview stopped`. `--stop` cannot be combined with `PATH`. Example: `handos preview ./my-script.luau`.

### rollback

Needs the daemon. Loads the previous working scripts and prints the running generation. Example: `handos rollback`.

### eval

`handos eval CODE` needs the daemon and `control.eval` enabled. Runs a line of Luau in the daemon and prints the value. Quote the code so the shell passes it as one argument. Example: `handos eval 'return 2 + 2'`.

### mode

`handos mode [NAME]` needs the daemon. With a name, sets the base mode. Without a name, reads it. Both print the mode name. Example: `handos mode default`.

## Look inside

### hud

`handos hud on|off` needs the daemon. Shows or hides the debug overlay and prints `hud on` or `hud off`. Example: `handos hud on`.

### logs

`handos logs [-f|--follow] [-n|--lines N]` needs the daemon. Prints script log history, up to 100 lines by default. Use `-n 0` to skip history. Output ends after the history unless you add `-f` to stream new entries. Example: `handos logs -n 20 -f`.

### inspect

`handos inspect [--json]` needs the daemon. Shows live hands, triggers, claims and processes in a terminal view. `--json` prints one snapshot and exits. Example: `handos inspect --json`.

### api

`handos api [--types | --std MODULE]` prints a scripting reference by default. `--types` prints the Luau definitions. `--std MODULE` prints the named standard-library module's source. No daemon needed. Example: `handos api --std pointer`.

## Packages

Package commands work on disk and need no daemon. Use `handos apply` to load changes into the running session.

### pkg

`handos pkg` groups package installation, removal, updates and listing. Choose one of the subcommands below. Example: `handos pkg --help` prints the available subcommands.

### pkg add

`handos pkg add SOURCE` clones a Git URL or local repository. Append `@REV` to select a revision. It prints the installed name, version and commit, plus any requested capabilities. Grants start empty. Example: `handos pkg add ../my-package`.

### pkg remove

`handos pkg remove NAME` removes the installed package and prints a confirmation. Example: `handos pkg remove my-package`.

### pkg update

`handos pkg update [NAME]` fetches and updates one package, or all installed packages if you omit the name. Prints the result for each package it processes. Example: `handos pkg update my-package`.

### pkg list

Lists packages in configuration order with version, commit, source, disabled status where applicable, and capability grants or requests. Example: `handos pkg list`.

### grant

`handos grant PACKAGE CAPABILITY` records a capability the named package requests and prints a confirmation. Example: `handos grant my-package clipboard.read`.

### revoke

`handos revoke PACKAGE CAPABILITY` removes the grant and prints a confirmation. Example: `handos revoke my-package clipboard.read`.

## Recordings and videos

### trace

`handos trace` groups landmark recording, replay and rendering. Choose a subcommand below. Example: `handos trace --help` prints the available subcommands and needs no daemon.

### trace record

`handos trace record FILE [--seconds S]` asks the daemon to record tracker packets to a new file and reports progress on stderr. Recording fails if the destination already exists. The daemon requests the full frame rate even during sleep, unless tracking is paused.

Press Ctrl-C to stop, or give a positive duration in seconds. If the camera needs to reopen, a timed recording waits up to 30 seconds for the first picture before starting the timer. For example, run `handos trace record gestures.htrace --seconds 5`.

### trace replay

`handos trace replay FILE [--speed X] [--headless] [--awake]` replays a trace through your scripts on the recording's clock. No daemon needed. The desktop overlay and pointer respond unless you pass `--headless`. A headless replay runs the pipeline without desktop output. Replay logs a completion summary with the frame count and mode changes.

| Option | Effect |
| --- | --- |
| `--speed X` | Defaults to 1. Takes a finite non-negative number. Zero runs as fast as possible. |
| `--headless` | Run without the desktop. Off by default. |
| `--awake` | Start awake. By default replay starts asleep. |

Example: `handos trace replay gestures.htrace --headless --awake --speed 0`.

### trace render

`handos trace render FILE` turns a `.htrace` recording or a JSON choreography into a video with sound, an event list, or both. Supply `--out` or `--events`. Rendering needs no daemon, camera or desktop. Video output uses ffmpeg. Success prints the paths written.

| Option | Effect |
| --- | --- |
| `-o FILE`, `--out FILE` | Write video to this path, for example `demo.mp4`. Required if you omit `--events`. |
| `--events FILE` | Write one JSON object per line for events such as clicks, keys, sounds, modes and logs. |
| `--scene JSON` | Supply the choreography for a recording, including its script and provider replies. |
| `--script PATH` | Override the script with a Luau file or a directory containing `init.luau`. Otherwise use the choreography's script when available, the built-in starter for a choreography without one, or your project scripts for a trace without a scene. |
| `--size WIDTHxHEIGHT` | Video size in pixels. Defaults to `1920x1080`. Both dimensions must be even. Width is 64–7680 and height is 64–4320. |
| `--desktop HEIGHT` | Height of the desktop in the video, in logical pixels from 240 to 4320. Defaults to `1080`. A lower one makes everything that scripts draw larger, which keeps a small video readable. |
| `--fps N` | Output frames per second, 1–240 inclusive. Defaults to 60. |
| `--background B` | Colour, image or video behind the overlay. Defaults to `#0d1117`. Quote hex colours in the shell. |
| `--camera FILM` | Use the source camera film as the mirrored backdrop. Cannot be combined with an explicit `--background`. |
| `--awake` | Start awake. A trace always does. A choreography otherwise has to wake handOs with a gesture that the script allows. |
| `--captions` | Include instructions as captions when rendering a choreography directly. Off by default. |

Example: `handos trace render gestures.htrace -o demo.mp4 --events events.jsonl`.

## Measure

### bench

Live mode needs the daemon. It measures two phases, asleep and awake with hands up, and leaves handOs asleep. It prints CPU, memory, frame rate and capture-to-draw latency where available. Offline jitter mode needs no daemon. Both print a table and write a JSON result in `bench/` under the current directory.

| Option | Effect |
| --- | --- |
| `--seconds N` | Live phase duration in whole seconds. Defaults to 20 per phase. Must be positive in live mode. |
| `--jitter TRACE` | Replay a trace offline and report pointer jitter in pixels RMS, a measure of variation around the mean position. |
| `--windows FILE` | Use the `hold` intervals from a `.reps.json` file for jitter measurement. Requires `--jitter`. By default use the full trace. |
| `--output WIDTHxHEIGHT` | Set the simulated output size for jitter using positive whole numbers. Defaults to `1920x1080`. Requires `--jitter` when explicitly supplied. |

Examples: `handos bench --seconds 10` and `handos bench --jitter gestures.htrace --windows holds.reps.json`.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success. |
| 1 | General error, including eval errors or disabled eval. |
| 2 | Invalid command-line usage or an unknown `api --std` module. |
| 3 | The command could not find a running daemon. |
| 4 | Local script checking failed, or `apply` could not prepare the script bundle locally. |
| 5 | The daemon refused to load the scripts. |
| 6 | Evaluation failed with a capability denial. |

## HANDOS_LOG

Diagnostic logs go to stderr. `HANDOS_LOG` uses the same filter syntax as `RUST_LOG` and defaults to `info`. Use `debug` to include detected-hand details or `trace` to include per-frame details. You can also set levels by target.

```bash
HANDOS_LOG=handos=debug,warn handos daemon --headless
```

## Next

- [Settings](/reference/settings/)
- [Troubleshooting](/use/troubleshooting/)
