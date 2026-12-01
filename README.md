# handOs

handOs lets you control a Linux desktop with your hands through a webcam. A Python tracker runs MediaPipe on camera frames and sends hand landmarks over a Unix socket to a Rust daemon. The daemon conditions the landmarks, recognises gestures, and drives the pointer.

> **Status: milestone M1 (pointer) is feature complete; its exit tests are next.** The daemon draws hand skeletons on a click-through overlay and drives the pointer: move, pinch click, drag, right click and scroll, with an open-palm wake and a fist sleep. It reads `handos.yaml`, answers on a control socket (`handos status`, `toggle`, `pause`, …), calibrates to your reach and pinch (`handos calibrate`), and checks the machine (`handos doctor`). What is left for M1 is the measurements in `docs/m1-results.md` that need a person at the desk. The plan is `.claude/PRPs/plans/handos-m1-pointer.plan.md`.

## How it fits together

```
 webcam ──► handos-tracker-mp (Python, MediaPipe)
                 │  HandFrame packets over a SOCK_SEQPACKET Unix socket
                 ▼  $XDG_RUNTIME_DIR/handos/tracker.sock
            handos daemon (Rust)
                 ├─ spawns the tracker and restarts it if it stalls or exits
                 ├─ validates packets (protocol version, size, shape)
                 ├─ optionally records them to a .htrace file
                 ├─ hands → gestures → virtual pointer and layer-shell overlay
                 └─ control socket: $XDG_RUNTIME_DIR/handos/control.sock (JSON-RPC, used by the CLI)
```

The daemon starts the tracker itself. You don't run the two side by side.

## Requirements

| Need | Version | Notes |
|---|---|---|
| Linux | any recent | Uses Unix sockets, `flock` and `XDG_RUNTIME_DIR`. The daemon needs a Wayland compositor with wlr layer shell and virtual pointer manager version 2. Hyprland is the target desktop. `--headless` needs neither. |
| Rust | stable (pinned by `rust-toolchain.toml`) | Developed with 1.99. `rustup` installs rustfmt and clippy automatically. |
| Python | 3.12 or newer | For the tracker. The stub tracker in one Rust test runs on any `python3`. |
| [uv](https://docs.astral.sh/uv/) | 0.12 | Manages the tracker's virtualenv and lockfile. |
| Webcam | V4L2 device | `/dev/video0` by default. Your user must be able to read it, which usually means being in the `video` group. |
| Network (first run only) | | The tracker downloads the MediaPipe hand model once (see below). |

`XDG_RUNTIME_DIR` must be set. A normal desktop login session sets it; a bare `ssh` or `sudo` shell may not.

## Install

```bash
git clone https://github.com/AliSohani2082/handos.git handos
cd handos

# 1. Build and install the Rust daemon and CLI (to ~/.cargo/bin/handos)
cargo install --locked --path crates/handos

# 2. Install the tracker so `handos-tracker-mp` is on your PATH
uv tool install ./trackers/mediapipe-py
```

`uv tool install` puts `handos-tracker-mp` in `~/.local/bin`. If that directory isn't on your PATH, run `uv tool update-shell` and open a new shell. Otherwise the daemon fails with `could not start tracker`.

If you'd rather not install the tracker globally, create its virtualenv in place and point the daemon at it (see [Run](#run)):

```bash
(cd trackers/mediapipe-py && uv sync)
# the tracker is now at trackers/mediapipe-py/.venv/bin/handos-tracker-mp
```

### The hand model

On its first start the tracker downloads `hand_landmarker.task` (float16) from Google's MediaPipe model bucket to:

```
~/.local/share/handos/models/hand_landmarker.task
```

The file is checked against a pinned SHA-256 every time it loads. If the check fails, the tracker refuses to start. Delete the file and it is downloaded again. On an offline machine, copy the file to that path by hand.

## Run

### Check the machine first

```bash
handos doctor
```

`doctor` needs no daemon. It checks that `handos.yaml` parses, that the Wayland compositor offers the layer shell and the virtual pointer (version 2), which Vulkan driver is chosen and that it opens, that the tracker is on PATH, that the model file matches its pinned SHA-256, and that the camera delivers at least 24 fps (below that the room is usually too dark). It prints one line per check and exits 1 if a required one fails. While the daemon runs it owns the camera, so `doctor` skips the camera check; stop the daemon to test the camera.

### Start the daemon

```bash
handos daemon
# tracker in the local virtualenv instead of on PATH
handos daemon --tracker trackers/mediapipe-py/.venv/bin/handos-tracker-mp
```

Press Ctrl+C (or send SIGTERM) to stop. On startup the daemon:

1. reads `~/.config/handos/handos.yaml` (or `--config FILE`), and stops with the offending line if anything in it is wrong,
2. creates `$XDG_RUNTIME_DIR/handos/` with mode 0700, refusing to continue if the directory is owned by someone else or has looser permissions,
3. takes an exclusive lock (a second daemon exits with `daemon already running`),
4. listens on `tracker.sock` and `control.sock` (mode 0600), and spawns `<tracker> --socket <path> --camera … --width … --height … --fps …` in its own process group,
5. accepts packets only from the process it spawned or its descendants (checked with the peer PID), so a tracker started through a wrapper such as `uv run` works,
6. unless `--headless`, connects to the Wayland display and picks one Vulkan driver (the Intel, else AMD, GPU's).

If the tracker fails to connect within 30 s or stops sending frames for 1 s, the daemon kills its whole process group and starts a new one, waiting 1, 2, then 5 s between attempts. Whenever the tracker goes away, on sleep, pause, shutdown, and after an internal panic, the daemon first releases any held button and clears the overlay.

### Using it

Wake handOs with an open palm held toward the camera for half a second (either hand), or with `handos toggle`. A green dot appears at the top right of the target output.

| Gesture (right hand) | Action |
|---|---|
| Move the hand | The pointer sits between the thumb, index and middle fingertips; while you pinch it holds still and moves only with the wrist, so clicks land where you aimed |
| Quick thumb–index pinch | Left click (on release) |
| Thumb–index pinch held or moved | Drag |
| Quick thumb–middle pinch | Right click |
| Thumb–middle pinch held, then move up or down | Scroll |
| Fist held 1 s, or 30 s without hands | Sleep |

A pinch reads the fingers' speed as well as their distance: closing them quickly starts it early, and opening them quickly lets go at once, measured from how far that pinch closed. Pinches are measured in the hand's own wrist-fixed frame (wrist at the origin, middle knuckle straight up), so turning the hand does not change them. The top corners show each visible hand in that frame (right hand top-right, left hand top-left), upright and still, with the thumb-to-index and thumb-to-middle lines turning green while a left or right click is on. Hand lines are white on a dark rim, so they read as dark on bright windows and light on dark ones.

### Calibrate

```bash
handos calibrate                    # asks which screen if more than one is connected
handos calibrate --output HDMI-A-1  # or name it
```

With the daemon running, `calibrate` first numbers every screen (a big number and the output's name) and asks in the terminal which one should show the calibration; Enter picks the focused one. After that the keyboard is not needed. The chosen screen walks you through seven steps: your comfortable centre, the furthest comfortable left, right, top and bottom, then thumb and index spread open and pinched closed. Each step shows what to do in a panel at the top, a dashed line to move past and an arrow, your hand's skeleton, and a ring around your palm that fills while you hold still; when it is full the step is captured and the next one starts. The terminal prints the same steps. Ctrl-C in the terminal cancels at any point.

While calibrating, gestures are off: the pointer does not move and pinches click nothing. Calibration only sets how far the hand travels on screen; the drawn hand always keeps its real shape, and it may run past a screen's edge (the pointer stops at the edge). The result goes to `~/.local/state/handos/calibration.yaml` and applies at once; a file from before the cursor moved to the fingertips (version 1) is ignored until you calibrate again. A `mapping.box` in `handos.yaml` wins over the calibrated box; `handos status` says which one is in use.

### More than one screen

```bash
handos layout
```

Wayland places outputs side by side unless told otherwise, so a monitor standing above the laptop is usually "to the right" as far as the mouse is concerned. handOs drives each output's pointer directly, so the hand can follow the desk instead: tell it where the screens stand and the hand moves from the laptop straight up into the monitor above it.

`handos layout` (with the daemon running) opens a map of your screens in the terminal at their real sizes, taken from what each monitor reports; it asks for the diagonal of a screen that reports none. Three ways to move a screen:

- drag it with the mouse (it snaps to the other screens' edges when close),
- press `t`, `b`, `l` or `r` to put the selected screen on top of, below, left of or right of the other one, centred (a monitor above the laptop is Tab, then `t`),
- nudge it with the arrows (Shift for finer steps); pushed into another screen it stops flush against it.

Tab (or the screen's number) picks a screen, `[` and `]` make it smaller or bigger, and `i` types its size in inches. Screens never overlap. While you arrange, every monitor shows its number, its size, and an arrow at each edge that touches another screen, naming it ("HDMI-A-1 ABOVE"), so you can check the map against the desk. Enter saves `~/.local/state/handos/layout.yaml`, and the pointer then spans all screens as arranged. `mapping.target` in `handos.yaml` still wins if you set it.

If Hyprland places the screens differently, `handos layout` then prints the `monitor =` lines that make the mouse cross the same way and offers to apply them at once (until Hyprland reloads its config); add the lines to `hyprland.conf` to keep them. handOs never edits `hyprland.conf` itself.

`handos calibrate` offers "all screens" when more than one is connected (or `--output all`): the guidance spans the arrangement and your hand moves across the screens as on the desk. Without a saved arrangement it opens the editor first.

### Settings

`~/.config/handos/handos.yaml` is optional; every key has a default. Parsing is strict: unknown keys, duplicate keys, anchors, custom tags and YAML 1.1 booleans (`yes`/`no`) are errors, and keys from later milestones (`limits`, `permissions`, `providers`, `packages`) are rejected with the milestone that brings them.

```yaml
tracker:
  command: [handos-tracker-mp]   # program and arguments
  camera: /dev/video0
  resolution: [640, 480]
  fps: 30                        # highest rate; 15 when nothing moves, idle_fps without hands
  idle_fps: 5
  filter: {min_cutoff: 1.5, beta: 8.0, d_cutoff: 1.0}         # 1€ filter, image landmarks
  filter_world: {min_cutoff: 1.5, beta: 15.0, d_cutoff: 1.0}  # 1€ filter, world landmarks
overlay:
  outputs: all                   # or a list such as [eDP-1]
  skeleton: true                 # false: only the mode dot
  vulkan_driver: null            # a path in /usr/share/vulkan/icd.d to force one driver
mapping:
  target: active-output          # focused at wake; all-outputs; or a name such as HDMI-A-1
                                 # (unset: all-outputs once `handos layout` saved an arrangement)
  box: null                      # [[left, top], [right, bottom]] of the cursor point, mirrored image 0–1
  hand_scale: 0.6                # drawn hand size: 1.0 = camera picture height fills the screen
pointer:
  hand: right
  scroll_gain: 1.0
clutch:
  wake: both                     # gesture | hotkey | both; hotkey also turns the camera off asleep
control:
  eval: false                    # accepted for M2
```

### Run as a service, with a hotkey

```bash
install -Dm644 packaging/systemd/handos.service ~/.config/systemd/user/handos.service
systemctl --user daemon-reload
systemctl --user enable --now handos
```

The user service needs your session's Wayland variables. Under uwsm that is automatic; otherwise add this to `hyprland.conf`:

```
exec-once = dbus-update-activation-environment --systemd WAYLAND_DISPLAY HYPRLAND_INSTANCE_SIGNATURE XDG_CURRENT_DESKTOP
bind = SUPER, H, exec, handos toggle
```

`Restart=on-failure` brings the daemon back within a second or two if it crashes. Its log is in `journalctl --user -u handos`.

### Commands

| Command | What it does |
|---|---|
| `handos daemon [--tracker PATH] [--record FILE] [--headless] [--replay FILE [--speed X]]` | Run the daemon. `--record` also writes every valid tracker packet to `FILE`. `--headless` runs without drawing or moving the pointer. `--replay` plays a trace instead of starting the tracker. |
| `handos status` | The running daemon's state as JSON: mode, tracker state and rate, outputs, target, Vulkan driver, calibration in use. |
| `handos toggle`, `sleep`, `wake` | Change the mode. Prints the new mode. |
| `handos pause`, `resume` | Turn the camera off and on. The mode is kept. |
| `handos layout` | Arrange the screens as they stand on the desk (above). |
| `handos calibrate [--output NAME] [--seconds S]` | Measure your reach and pinch, hands-free, with guidance on screen (above). `NAME` may be `all`. `S` is how long each position is held. |
| `handos doctor` | Check the machine (above). |
| `handos bench` | Against the running daemon: 20 s asleep, then 20 s with hands up. Prints CPU of daemon, tracker and compositor, daemon RSS, frame rate and capture → draw latency, and writes JSON to `bench/`. |
| `handos bench --jitter TRACE [--windows REPS.json] [--output WxH]` | Offline: replay a trace and report pointer jitter (px RMS) over the `hold` windows. |
| `handos trace record FILE [--seconds S]` | Ask the running daemon to record its tracker packets until Ctrl+C or `S` seconds. |
| `handos trace replay FILE [--speed X] [--headless] [--awake]` | Play a trace through the pipeline on its own clock. `--speed 0` plays as fast as possible. Without `--headless`, the skeletons appear and **the system pointer moves**. `--awake` starts awake. |
| `handos --help`, `handos <cmd> --help` | Usage. |

Every command takes `--config FILE`. Exit codes: 0 success, 1 error, 2 usage error, 3 the daemon is not running. Recording never overwrites: if `FILE` exists, the command fails.

### Logging

Logging goes to stderr. Set the level with `HANDOS_LOG` (same syntax as `RUST_LOG`). The default is `info`.

```bash
HANDOS_LOG=debug  handos daemon   # one line per detected hand (track id, handedness)
HANDOS_LOG=trace  handos daemon   # one line per frame as well
HANDOS_LOG=handos=debug,warn handos daemon
```

The daemon logs malformed tracker packets at most once per second, so a misbehaving tracker can't flood the log.

## Tests

Everything below runs without a camera or a person in front of it.

```bash
# Rust: unit, property (proptest), golden-file and trace-replay tests
cargo test --workspace

# The recording fakes in handos-platform sit behind a feature flag
cargo test -p handos-platform --features fake

# Lints, as strict as review expects
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check

# Python tracker tests
cd trackers/mediapipe-py
uv run pytest
```

What the suites cover:

| Suite | Checks |
|---|---|
| `handos-proto` tests and `tests/golden/` | Frame encoding round-trips (proptest) and a golden packet, `two_hands.bin`, that the Python encoder must also reproduce byte for byte |
| `handos-hands` `tests/replay.rs` | Hand identity, outlier rejection, 1€ filter and prediction on recorded traces |
| `handos-gesture` `tests/actions.rs`, `tests/replay.rs` | Wake/sleep clutch, pinch click vs drag, scroll and claims, plus a replay of `pluck-good.htrace` |
| `handos` unit tests | Settings parsing and rejections, calibration and its precedence, the pressed-set guard, the JSON-RPC framing, the bench maths |
| `handos` `tests/daemon.rs` | Starts the real binary with a stub tracker, sends one bad packet and one valid frame, and checks that only the valid one is recorded and the socket is released |
| `handos` `tests/cli.rs` | Exit codes, a bad settings file, `doctor` without a display, and the control socket against a headless daemon replaying a trace, including a calibration capture |
| `handos` `tests/replay.rs` | The recorded traces replay intact; the pipeline draws only on the focused output; 49 of 50 recorded clicks fire inside their windows; every release path leaves no button down |
| `trackers/mediapipe-py/tests` | Packet encoding against the Rust golden packet, camera handedness label conversion, and track IDs that survive reordering and brief dropout |

The `daemon` integration test runs a small Python 3 script as its stub tracker, so `python3` must be on PATH for `cargo test`.

### Trace fixtures

`traces/` holds real recordings used by the replay tests:

| File | Content |
|---|---|
| `palm-good.htrace` + `.reps.json` | Palm-touch session from the M0 spike, with hold and rep time windows |
| `pluck-good.htrace` + `.reps.json` | Fingertip-pluck session from the M0 spike |
| `live-check.htrace` | A short live recording from the M1 tracker |
| `click-good.htrace` + `.reps.json` | 50 guided thumb-to-index clicks, recorded with the M0 guide script |

New fixtures come from `handos trace record`. `tools/convert_spike_trace.py` converts an old M0 JSONL recording (in git history) into an `.htrace` file plus its `.reps.json` windows. It imports the tracker package, so run it through the tracker's environment:

```bash
uv run --project trackers/mediapipe-py python tools/convert_spike_trace.py old.jsonl traces/new.htrace
```

## Repository layout

```
crates/
  handos/                    the binary: CLI, daemon loop, tracker process, trace commands, per-frame pipeline
  handos-proto/              wire protocol: HandFrame encoding, control messages, .htrace files
  handos-hands/              hand conditioning: stable identity, outliers, 1€ filter, prediction, features
  handos-gesture/            pure gesture state machines: clutch, pinch phases, pointer mapping, claims
  handos-render/             display list, skeleton drawing and the wgpu backend
  handos-platform/           Overlay and Input traits plus recording fakes (feature `fake`)
  handos-platform-wayland/   Wayland backend: overlay, virtual pointer, Vulkan driver choice, Hyprland focus
trackers/mediapipe-py/       the Python MediaPipe tracker (uv project)
traces/                      recorded traces used by the tests
packaging/systemd/           the user service
tools/                       click-test.html (the 95/100 exit test) and one-off scripts
docs/                        M0 spike results and M1 exit-test results
```

The M0 spikes were deleted at the end of M1; their write-up and raw results are in `docs/m0-spike-results.md`, their code in git history.

## Troubleshooting

| Symptom | Cause and fix |
|---|---|
| `set XDG_RUNTIME_DIR` | You're in a shell without a login session. Run from your desktop session, or `export XDG_RUNTIME_DIR=/run/user/$(id -u)`. |
| `daemon already running` | Another daemon holds the lock. Stop it first. The lock is released automatically when that process exits, even if it crashed. |
| `... must be a private directory owned by this user (0700)` | `$XDG_RUNTIME_DIR/handos` has the wrong owner or mode. Remove it and let the daemon recreate it. |
| `could not start tracker` | `handos-tracker-mp` isn't on PATH. Install it with `uv tool install`, or pass `--tracker` with the full path. Under systemd, the unit adds `~/.local/bin` to PATH. |
| `the daemon is not running` (exit 3) | Start it with `handos daemon` or `systemctl --user start handos`. |
| Pinches don't click, or click by themselves | Run `handos calibrate`, which measures your open and closed pinch. Keep the hand facing the camera: a hand turned edge-on shrinks the pinch distance. |
| The pointer can't reach the screen edges | Run `handos calibrate`, or widen `mapping.box`. |
| The service starts but nothing appears | The user manager lacks `WAYLAND_DISPLAY`. See "Run as a service". |
| `cannot open camera /dev/video0` | Wrong device or no permission. List devices with `v4l2-ctl --list-devices` and check you're in the `video` group. |
| `model SHA-256 mismatch` | The downloaded model is corrupt or has changed upstream. Delete `~/.local/share/handos/models/hand_landmarker.task` and restart. |
| `ignoring malformed tracker packet` with `incompatible tracker protocol N` or `unsupported HandFrame protocol version N` | The tracker and daemon come from different versions. The daemon keeps running but drops every frame, logging this at most once per second. Reinstall the tracker from this checkout. |
| Low fps in `tracker status` | MediaPipe on CPU takes about 30 ms per frame on a 2018 laptop, which limits it to about 15 fps there (see `docs/m0-spike-results.md`). A `performance` CPU governor helps. |

## License

MIT OR Apache-2.0, as declared in `Cargo.toml`.
