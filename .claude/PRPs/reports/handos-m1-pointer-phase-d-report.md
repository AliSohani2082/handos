# M1 Pointer Phase D

Phase D makes handOs configurable and operable. It adds settings, a control socket with the CLI on top, pressed-button safety on every exit path, `doctor`, `bench`, calibration, a systemd unit and the click-test page, and it deletes the spikes. It also settles the pinch: 49 of 50 recorded clicks now fire (0 before), so the C7 click test runs again instead of being ignored. Every automated check passes. The M1 exit measurements (D8) need a person at the desk; `docs/m1-results.md` lists them with their procedures.

| Task | Result |
|---|---|
| D1 | `handos::settings`: the M1 subset of `handos.yaml`, parsed with serde-saphyr in strict mode. Unknown or duplicate keys, anchors, merge keys, custom tags and `yes`/`no` booleans are errors with a source snippet. `limits` and `permissions` name M2, `providers` M4, `packages` M5. Values are range-checked. The filters, tracker command, camera, rate, outputs, skeleton, Vulkan driver, mapping target, box, hand scale, pointer hand, scroll gain and wake mode all reach the daemon |
| D2 | `handos::pressed::Guarded` wraps the desktop and records every button down; `release_all` runs on sleep, pause, tracker loss, `shutdown`, SIGTERM/SIGINT, after a caught panic, and in `Drop`. The loop runs inside `catch_unwind`; a panic releases, logs and exits 1 for systemd to restart. A replay test grabs a real held drag from `click-good.htrace` and checks each path |
| D3 | `control.sock` (0600), JSON-RPC 2.0 one object per line, with per-connection buffers in calloop. Methods: `status`, `mode.get`, `clutch.toggle/sleep/wake`, `tracker.pause/resume`, `trace.record`, `bench.run`, `calibrate.*`, `subscribe` (`mode.changed`, `tracker.state`), `shutdown`; anything else is -32601. The CLI exits 0, 1, 2 (usage) or 3 (no daemon). Pause sends `off` and keeps the mode; the watchdog no longer counts missing frames while the tracker is `off` |
| D4 | `packaging/systemd/handos.service`, plus README sections for the service, the session environment and the Hyprland hotkey |
| D5 | `handos doctor`: settings, Wayland reachable, layer shell, virtual pointer v2, Vulkan driver and adapter, tracker on PATH, model SHA-256, camera probe (warns below 24 fps), Hyprland `enforce_permissions`, calibration. On this laptop every check passes except the two left to you (tracker, camera; see below) |
| D6 | `handos bench`: live against the daemon (CPU of daemon, tracker process group and Hyprland asleep and with hands, RSS, fps, capture → draw p50/p95), and `--jitter` offline. Both write `bench/<UTC>-<sha>.json` and print Markdown |
| D7 | `calibrate.capture` waits for a still, tracked pointer hand, then averages. `handos calibrate` walks the six steps with repeat and quit, rejects a box under 0.15 or a pinch span under 0.15 hu, writes `calibration.yaml` atomically and reloads it. Precedence `handos.yaml` > calibration > default is reported by `status` and `doctor` |
| D8 | `tools/click-test.html` and `docs/m1-results.md` with the offline numbers and a procedure for each pending one |
| D9 | `spikes/` removed from git; `RESULTS.md` and `results/` moved to `docs/m0-spike-results{.md,/}`. Local ignored files (build output, model, the three raw camera videos) were left on disk |

## The pinch

The B10 recording gave 0 of 50. Two causes, both measured on `traces/click-good.htrace`:

1. **A gesture bug, the larger cause.** The recording runs at 15 fps. A pinch whose last held frame came before the 0.3 s tap limit and whose release came after it was neither a click nor a drag, so it vanished. Rep 6, for example, began at 26.370 s, was last held at 268 ms and released at 332 ms. A pending index pinch that crosses the limit on its release frame now presses where it began and releases where it ended, which is the spec's drag rule applied on that frame. Tap motion is measured on the index knuckle, the pointer, rather than on the pinch midpoint, which travels as the fingers close.
2. **The distance.** The world gap never closes past 0.37 hu; the image gap closes to about 0.10. After the fix, image distance gives 49/50 at every anchor tried and no stray presses on the palm and pluck traces. World distance needs anchors tuned to this recording (50/50 at 1.1/0.5) and then presses 6 times on the pluck exercise. The default is now image distance with the spec's anchors; calibration measures the user's own. The sweep table is in `docs/m1-results.md`.

## Calibration, reworked after first use

The first `handos calibrate` asked questions in the terminal between steps, which cannot be answered with both hands up, and showed nothing on screen. It is now hands-free and guided on screen:

- `calibrate.identify` numbers every output on screen, and the CLI asks which one to use (Enter picks the focused one; `--output NAME` skips the question). This is the only keyboard input.
- `calibrate.run` runs `handos::calibration_flow::Flow`, a pure state machine, on that output. It has seven steps: a comfortable centre first, then the four edges, each of which must lie 0.12 (x) or 0.10 (y) beyond the centre so a step cannot capture before the hand has moved. Then the open pinch (at least 0.45 hu) and the closed pinch (under 0.45 × open). A step captures once the hand has been in place and still (under 0.3 hu/s) for `--seconds`, shows "got it" for 0.7 s and moves on. A result the checks reject repeats its steps automatically.
- The screen shows a text panel (step, instruction, live status, how to cancel), a dashed line to cross with an arrow, the hand's skeleton over the whole output, a progress ring around the palm, the edges captured so far, and the box when done. The text uses a new stroke font in `handos_render::text`: uppercase Latin, digits and punctuation drawn as line segments, a stopgap until M3's shaped text. The GPU instance cap went from 184 to 4096 (about 200 KB) to fit it.
- The terminal mirrors the steps through `calibrate.progress` notifications. Ctrl-C closes the connection; the daemon then clears the screen and turns gestures back on. During a session gestures are off (`Pipeline::set_gestures`): the hands are still conditioned, but the mode is frozen, the pointer does nothing and the pipeline draws nothing. The daemon saves `calibration.yaml` itself and applies it.
- `calibrate.capture`, `calibrate.begin` and `calibrate.end` are gone; `calibrate.cancel` was added. The screens were checked by rendering their display lists to PNG; they have not yet been seen on the real overlay.

## Several screens: the desk arrangement

Asked for after the calibration rework: one hand movement across a monitor that stands *above* the laptop, while Hyprland places it to the right.

- **Why it works without touching Hyprland:** the virtual pointer is per output and takes that output's own pixels, so handOs can map the hand over its own arrangement. `handos::layout::Arrangement` stores each screen's position and real size in millimetres. `Plane` binds it to the connected outputs and resolves a point to "this output, at these pixels". The `all-outputs` target, and moves and skeletons on it, now go through the plane. Without a saved arrangement the plane is the compositor's layout, so the old `all-outputs` behaviour is unchanged. A test walks the hand upwards on the motivating desk (27" above 14", side by side in the compositor) and checks one crossing, from the laptop's top edge into the monitor's bottom edge, at the horizontal position where the laptop sits.
- **Sizes:** `OutputInfo` gained `physical_mm` (EDID via `wl_output`, rotated to match). It is used when plausible (10–100", aspect within 10 %); otherwise the editor asks for the diagonal.
- **`handos layout`:** a raw-mode terminal editor. A box map at true relative size; Tab or a number selects, arrows move by 2 cm (Shift: 0.5 cm), edges within 25 mm snap (adjacent, aligned or centred), overlaps are pushed out, `[`/`]` or `i` resize. Each change is sent as `layout.preview`, and every monitor draws its number, size and named arrows at the edges that touch another screen. Enter saves `layout.yaml` and sends `layout.reload`. Then, on Hyprland, it shows the `monitor =` rules for the same arrangement (built from `hyprctl -j monitors`, keeping mode, scale and transform) and applies them with `hyprctl keyword monitor` only if you answer `y`. It never edits `hyprland.conf`.
- **Precedence:** `mapping.target` became optional. An explicit value wins; unset, a saved arrangement means `all-outputs`, else `active-output`. `status` reports the target and the arrangement.
- **Calibrating across screens:** `calibrate.run {output: "*"}` draws one canvas over the plane and projects each monitor's part into its own pixels (line widths scaled, off-screen shapes dropped). `handos calibrate` lists "a) all screens", and `--output all` does the same. It opens the editor first when nothing is arranged.
- **Fixed after first use:** the arrows could not move a screen. Each 20 mm press was pulled back by snapping to edges within 25 mm, and moving sideways into the other screen was pushed back too, so a monitor could never be lifted above the laptop. Arrow nudges now only snap forward onto an edge they approach, and stop flush when pushed into a screen. Added `t`/`b`/`l`/`r` to put the selected screen on that side of the other, centred, and mouse dragging in the terminal (SGR mouse reports; the map's scale is frozen while dragging). A test reproduces the stuck case and lifts the monitor over the laptop with arrows alone.
- Checked end to end: the installed binary was driven in a pseudo-terminal against a throwaway daemon on the real display (Tab, `t`, then a mouse drag), and the screen map showed HDMI-A-1 on top of eDP-1, then shifted right. The previews and the split calibration canvas were checked by rendering them to images; they have not been seen by a person on the real monitors.

## The hand on screen, reworked after use

- **No deformation.** `handos_gesture::mapping` no longer stretches the hand: only the aim point goes through the calibrated box (linear, *unclamped*), and every other point keeps its true offset, uniformly scaled (`hand_scale` × output height, × the camera's aspect across). Calibration sets travel, not shape. Before, the box map was applied to every point and clamped, which squashed hands at the edges.
- **No clamping.** Hands run past an output's edge; on the desk plane a hand is drawn on every output it overlaps (`display_lists`). The pointer stops at the edge (the backend clamps).
- **The cursor sits between the thumb, index and middle fingertips** (`handos_gesture::aim`): wrist + an offset to the fingertips' mean. The offset follows the fingers while relaxed (pinch strength ≤ 0.2) and is held while a pinch closes, so a click does not drag the cursor with the closing fingertip. Tap motion is still judged on the index knuckle. The recorded-click replay still fires 49 of 50.
- **Calibration measures the same point**, draws the hand rigidly around it, and writes version 2; version-1 files (palm centre) are rejected with "run `handos calibrate` again".
- Checked by rendering a real frame of `click-good.htrace`: proportions intact, cursor among the fingertips.

## Pinching by speed, the wrist-fixed frame, corner widgets

- **Speed-aware pinch** (`handos_gesture::pinch::PinchPhase`, used by the pointer): besides the fixed enter/exit thresholds, a pinch begins at strength 0.5 when it closes faster than 3 per second, ends 0.2 below its peak when it opens that fast, and ends 0.35 below its peak however slowly it opens (the old fixed exit at 0.45 made letting go feel stuck). Unit and property tests; the recorded clicks still fire 49 of 50 with no presses on the palm and pluck traces.
- **The wrist-fixed frame** (`handos_hands::local`) as the design doc's Learned poses section defines `local`: origin wrist, y to landmark 9, z the palm normal, x completing it, hand units, left hands mirrored. Built from image landmarks with depth instead of world landmarks, which never close a pinch. Tested invariant to 3D rotation, translation and scale. `PinchSpace::Local` measures pinches in it and is the new default: 49 of 50, 2 presses outside rep windows (4 with the 2D image distance). Calibration files measured in image space keep their box but their pinch is ignored until recalibrated. `HandState` carries the camera aspect for it.
- **Rigid palm in the corner view** (`local::fixed_palm`): measured live, the palm points wobble 0.08–0.14 hu (RMS over 9,425 tracked hands) because image depth is an estimate, so the palm outline deformed. The view now fits the measured palm onto a fixed template (the mean of those hands) by rotation, scale and shift, draws the palm exactly as the template, and moves each finger's base onto its knuckle with the move fading to nothing at the tip, so fingertips keep their true places (a pinch still shows the tips touching). Detection still uses the measured frame.
- **Corner widgets** (`handos::widget`): each visible hand, upright in its local frame, top-right (right hand) or top-left (left), with thumb-index and thumb-middle lines graded by strength and green while the click is on, and labelled percentages.
- **Readable on any background:** `Style::overlay()` draws a near-black rim under every bone and joint. The overlay cannot see what lies under it (that needs screen capture, which M1 does not do and Hyprland gates), so a light core on a dark rim stands in for "black on bright, white on dark".
- Checked by rendering a real frame of `click-good.htrace` on white and dark backgrounds.

## Validation

`cargo fmt --check`, Clippy with warnings as errors, 96 Rust tests (0 ignored), the tracker's pytest and ruff, and the release build all pass. New tests: settings (8), calibration (7), pressed set (2), JSON-RPC framing (3), bench maths (4), layout target and config (3), gesture regressions for the lost release and the knuckle tap (2), `tests/cli.rs` (5: exit codes, bad settings, doctor without a display, the control socket against a headless replay daemon, a calibration capture), and replay tests for every release path and for the hotkey-only wake.

`handos doctor` against the live session found layer shell v5, virtual pointer v2, the Intel driver and the UHD 620 adapter, and the pinned model. It ran with a nonexistent tracker so it would not open the camera. Offline jitter over the rest gaps of the click recording is 3.81 px RMS against the 3 px budget. That is provisional: those windows are 0.3 s and carry release motion, and D8's 20 s still hold is the real measurement.

Not run, because they need a person or would take over the desktop: the camera probe, `handos calibrate` live, `handos bench` live, the systemd unit, the kill -9 checks, the 100-target click test, the 2-hour asleep test and the slow-motion latency video.

## Deviations

- **Pinch model.** `PinchModel` (space, open, closed) replaces the fixed B5 formula. The default is image distance (see above); `PinchModel::SPEC` keeps the B5 world formula, and a test checks it matches.
- **Pointer fix** in `handos-gesture::pointer` (the lost release; knuckle tap motion). The plan put pinch tuning in D7; this was a bug found while doing it.
- **On-screen text** in M1 (a stroke font), which the plan had left to M3, for the calibration screens.
- **Stillness for calibration is 0.3 hu/s, not 0.1.** A hand resting between clicks measures a median 0.12 and a 75th percentile 0.23 hu/s after filtering, so 0.1 almost never held for 0.5 s.
- **Calibration runs hands-free in the daemon** (`calibrate.identify`, `calibrate.run`, `calibrate.cancel`) instead of the plan's CLI-driven `calibrate.capture` with `r`/`q` prompts. See above.
- **`bench.run` takes `{phase: start|stop}`**: the CLI drives the two 20 s windows and measures CPU itself from `/proc`.
- **`handos trace record`** is now a client of the running daemon (`trace.record`), with `--seconds`. `daemon --record` remains.
- **The tracker takes `--width`, `--height` and `--fps`** for `tracker.resolution` and `tracker.fps`, and honours `XDG_DATA_HOME` for the model, as `doctor` does.
- **`mapping.target`** now supports `all-outputs` (moves land on the output under the point) and named outputs, both left open by Phase C.
- **`clutch.wake`:** the control socket always wakes. `hotkey` also turns off the gesture and sends the tracker `off` while asleep, and does not start a tracker until woken.
- **Hyprland permissions.** `enforce_permissions` gates keyboards, screencopy, plugins and input capture, not virtual pointers or layer surfaces, so `doctor` reports that M1 needs no rule. It does not print rules.
- **D9 git grep.** The plan's `git grep "spikes/"` still matches `.gitignore` (`/spikes/` keeps the local leftovers ignored) and `.claude/plans/handos-m0-spikes.plan.md` (the M0 plan, a historical record like `.claude/PRPs/`).
- **The M0 recording guide** (`record.py --task click`, `guide.py`) went with the spikes. New fixtures with rep windows would need it ported; `handos trace record` records without annotations.

## Left for you

- Install: `cargo install --locked --path crates/handos` and `uv tool install --force ./trackers/mediapipe-py`, then `handos doctor` (it opens the camera for 2 s).
- `handos calibrate`, then the D8 measurements in `docs/m1-results.md`.
- The design doc: its CLI spec should list `calibrate.begin/end`, the `bench.run` phases, `--replay`/`--speed`, `trace record --seconds`, and the tracker's new flags. The Tracking spec should give the pinch as image distance with calibrated anchors. The design doc cites `spikes/RESULTS.md`, which is now `docs/m0-spike-results.md` (the PRD index does not). The five corrections from the plan's Notes are still open. I have not edited the design doc.
