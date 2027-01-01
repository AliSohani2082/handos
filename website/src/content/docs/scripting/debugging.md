---
title: Debug a script
description: See what your script is doing and test it with recorded or synthetic hand movements.
---

Start with the log if a handler fails. Use the live inspector if the gesture never reaches the handler.

## Follow a script while it runs

```bash
handos status
handos logs -n 20 --follow
```

`status` checks the running daemon. `logs` prints recent script messages and errors. Add `h.log.info(e.phase)` inside a handler to check that it ran and which phase called it. Use `h.log.warn` and `h.log.error` for problems. `print` writes to the info log.

```bash
handos inspect
handos inspect --json
handos hud on
handos hud off
```

The live inspector shows hands, triggers, claims and processes in the terminal. Look for an active trigger and its mode when a handler seems to do nothing. Use `--json` for a single snapshot. The HUD is a debug overlay, so it needs a desktop to display it.

Use `eval` to ask the active script something, such as what mode it is in:

```bash
handos eval 'handos.mode.current()'
```

It works unless you turned off `control.eval` in the [settings](/reference/settings/). An expression prints its value, such as `sleep` when handOs is asleep. You can also give `eval` statements to run in the live script environment, where they can change state or perform actions.

## Record and replay hand movements

Record while the daemon is tracking hands. This saves tracker packets to a file, so you can test the same movements again without the camera.

```bash
handos trace record gesture.htrace --seconds 10
handos trace replay gesture.htrace --headless --speed 0 --awake
```

Without `--seconds`, stop the recording with Ctrl-C. Headless replay uses the configured script with no desktop drawing or pointer movement. `--speed 0` runs without pacing and `--awake` starts the replay awake.

If you have the project checkout, try the included recording:

```bash
handos trace replay traces/palm-good.htrace --headless --speed 0 --awake
```

With the starter script, the final log line includes:

```text
replay complete frames=2412 mode_changes=0
```

## Render an overlay or examine its events

Render a recording with a specific script. Use `--events` to capture a JSON object per line for events such as keys, clicks, modes, sounds and log lines. Video output needs ffmpeg.

```bash
handos trace render gesture.htrace --script ./init.luau --out gesture.mp4 --events gesture.jsonl
```

If you have the project checkout, you can render a choreography from `scenarios/` without recording anything. A choreography supplies synthetic hand frames. Some also supply their own script or stand-in provider answers. Run these commands from the checkout:

```bash
handos trace render scenarios/gestures.json --events gestures.jsonl
handos trace render scenarios/pointer.json --out pointer.mp4 --captions
```

Two lines from `gestures.jsonl` show the switch to the default mode and a recognised peace sign. Times are seconds into the run.

```json
{"mode":"default","t":0.623,"what":"mode.changed"}
{"level":"info","package":"init","t":3.789666,"text":"right peace","what":"script.log"}
```

You can also feed a choreography to a headless daemon to try `inspect` and `logs` against synthetic movement. Stop any running handOs daemon before starting another one on the same runtime directory.

```bash
handos daemon --headless --replay scenarios/gestures.json
```

Leave out `--out` for an event-only run. Use `--script` to test your own script against the choreography. With a recorded trace you can use `--scene scenarios/gestures.json` to borrow that choreography's script and provider answers while retaining the recorded hand movements.

## Next

- [Limits and errors](/scripting/limits-and-errors/)
