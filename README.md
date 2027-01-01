# handOs

handOs lets you control a Linux desktop with your hands through a webcam, and lets you write what your hands do in a small script. A tracker finds your hands in the camera's pictures, with the hand model of Google's MediaPipe, and sends their landmarks over a Unix socket to a daemon. The daemon recognises gestures, runs your [Luau](https://luau.org) script, draws on a click-through overlay, plays sounds, and drives the pointer and the keyboard.

> **Status: milestones M1 to M4 are implemented.** M1 is the pointer, M2 the scripts, M3 the canvas (things that hang in the air and can be picked up), M4 flows, sound and providers (speech, language models). The measurements in `docs/m1-results.md` that need a person at the desk are still open. Of M5 the native tracker is there ([its numbers](docs/native-tracker.md)); learned poses have not begun.

The user documentation, from the first run to writing scripts and packages, is in [`website/`](website/). To read it, run `npm ci` and `npm run dev` there.

## What it does

Out of the box your hand is a mouse: it points, clicks, drags and scrolls ([gestures](#using-it)). Everything beyond that is a script, and the pointer itself is one too. `examples/` has three:

| Script | What happens |
|---|---|
| [`air_strings.luau`](examples/air_strings.luau) | Pinch with both hands and pull them apart: a glowing string hangs in the air. Flick it and it sounds; its length is its note. |
| [`five_words.luau`](examples/five_words.luau) | Touch your palm and speak a thought. Five words appear on your fingertips; pull one off, put it anywhere, type it with a double pinch. |
| [`lasso_screenshot.luau`](examples/lasso_screenshot.luau) | Draw a loop around something on the screen, and carry the cut-out picture away. |

```bash
handos daemon &                                # or as a service, see below
handos preview examples/air_strings.luau       # try it; Ctrl+C ends it
handos apply examples/lasso_screenshot.luau    # the other two act on the desktop, which a preview does not
handos rollback                                # back to what ran before
```

To see them without a camera and without a desktop, have a choreography from `scenarios/` performed into a video (needs `ffmpeg`):

```bash
handos trace render scenarios/air_strings.json --out strings.mp4
```

## How it fits together

```
 webcam ──► handos-tracker (Rust, the hand model of MediaPipe)
                 │  HandFrame packets over a SOCK_SEQPACKET Unix socket
                 ▼  $XDG_RUNTIME_DIR/handos/tracker.sock
            handos daemon (Rust)
                 ├─ spawns the tracker and restarts it if it stalls or exits
                 ├─ validates packets (protocol version, size, shape)
                 ├─ hands → gestures → your script (Luau, on its own thread)
                 ├─ canvas → click-through overlay (Wayland layer shell and Vulkan, or X11)
                 ├─ virtual pointer and keyboard, clipboard, windows, screenshots
                 ├─ sound, microphone, HTTP, providers (separate programs)
                 └─ control socket: $XDG_RUNTIME_DIR/handos/control.sock (JSON-RPC, used by the CLI)
```

The daemon starts the tracker itself. You don't run the two side by side.

## Requirements

| Need | Version | Notes |
|---|---|---|
| Linux | any recent | Uses Unix sockets, `flock` and `XDG_RUNTIME_DIR`. `--headless` needs no desktop. |
| Desktop | Wayland or X11 | On Wayland, a compositor with wlr layer shell and virtual pointer manager version 2, such as Hyprland (the target), Sway or labwc; GNOME and KDE have no such pointer. On X11, a window manager that composites, such as XFCE's; the overlay is drawn by the processor there. |
| Build packages | | A C++ compiler (for Luau), `pkg-config`, and the headers of ALSA, Wayland and libxkbcommon. Arch: `base-devel alsa-lib wayland libxkbcommon`. Debian: `build-essential pkg-config libasound2-dev libwayland-dev libxkbcommon-dev`. Fedora: `gcc-c++ pkgconf alsa-lib-devel wayland-devel libxkbcommon-devel`. |
| Sound | PipeWire, PulseAudio or ALSA | Plays through ALSA; if that reaches no sound server, through `pw-cat` or `pacat`. Without any of them handOs is silent and scripts still run. |
| Rust | stable (pinned by `rust-toolchain.toml`) | Developed with 1.101. `rustup` installs rustfmt and clippy automatically. |
| Processor | x86-64 with AVX2 | Most since 2013. Without AVX2 the tracker takes three times as long for a picture. |
| Webcam | V4L2 device | `/dev/video0` by default. Your user must be able to read it, which usually means being in the `video` group. |
| Network (first run only) | | The tracker downloads the hand model once (see below). |
| Python and [uv](https://docs.astral.sh/uv/) | 3.12, 0.12 | Only for the [providers](#providers) that come with handOs and for the [tracker in Python](#the-tracker-in-python). |

`XDG_RUNTIME_DIR` must be set. A normal desktop login session sets it; a bare `ssh` or `sudo` shell may not.

## Install

```bash
git clone https://github.com/AliSohani2082/handos.git handos
cd handos

# Build and install the daemon with its command line, and the tracker (to ~/.cargo/bin)
cargo install --locked --path crates/handos
cargo install --locked --path crates/handos-tracker
```

To update, run `git pull` and both commands again, and restart the daemon. The daemon and the tracker belong together, so don't update only one.

### The tracker in Python

There is a second tracker, written in Python around MediaPipe itself. It finds the same hands, but needs about 200 MB of memory instead of 25, and more time. It is there to compare with, and in case the first one does not get along with your camera.

```bash
uv tool install ./trackers/mediapipe-py     # puts handos-tracker-mp into ~/.local/bin
```

Choose it with `tracker: {command: [handos-tracker-mp]}` in `handos.yaml` ([Settings](#settings)). Without that handOs takes it only if `handos-tracker` is not installed. To try it without installing it:

```bash
(cd trackers/mediapipe-py && uv sync)
handos daemon --tracker trackers/mediapipe-py/.venv/bin/handos-tracker-mp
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

`doctor` needs no daemon. It checks that `handos.yaml` parses, that the Wayland compositor offers the layer shell and the virtual pointer (version 2), which Vulkan driver is chosen and that it opens (on X11: that the server lets handOs draw and click), that the tracker is on PATH, that the model file matches its pinned SHA-256, and that the camera delivers at least 24 fps (below that the room is usually too dark). It prints one line per check and exits 1 if a required one fails. While the daemon runs it owns the camera, so `doctor` skips the camera check; stop the daemon to test the camera.

### Start the daemon

```bash
handos daemon
```

Press Ctrl+C (or send SIGTERM) to stop. On startup the daemon:

1. reads `~/.config/handos/handos.yaml` (or `--config FILE`), and stops with the offending line if anything in it is wrong,
2. creates `$XDG_RUNTIME_DIR/handos/` with mode 0700, refusing to continue if the directory is owned by someone else or has looser permissions,
3. takes an exclusive lock (a second daemon exits with `daemon already running`),
4. listens on `tracker.sock` and `control.sock` (mode 0600), and spawns `<tracker> --socket <path> --camera … --width … --height … --fps …` in its own process group,
5. accepts packets only from the process it spawned or its descendants (checked with the peer PID), so a tracker started through a wrapper such as `uv run` works,
6. unless `--headless`, connects to the Wayland display and picks one Vulkan driver (the Intel, else AMD, GPU's), or to the X11 display if there is no Wayland.

If the tracker fails to connect within 30 s or stops sending frames for 1 s, the daemon kills its whole process group and starts a new one, waiting 1, 2, then 5 s between attempts. A tracker that is told to turn the camera off has 3 s to confirm that it did, or it is killed as well. Whenever the tracker goes away, on sleep, pause, shutdown, and after an internal panic, the daemon first releases any held button and clears the overlay.

### Using it

Wake handOs with an open palm held toward the camera for half a second (either hand), or with `handos toggle`. A badge with a blue dot appears at the top right of the target output.

| Gesture (right hand) | Action |
|---|---|
| Move the hand | The pointer sits between the thumb, index and middle fingertips; while you pinch it holds still and moves only with the wrist, so clicks land where you aimed |
| Quick thumb–index pinch | Left click, on release, where the pointer was when the fingers closed |
| Thumb–index pinch held or moved | Drag, once the hand has come a little way; until then it is a slow click |
| Thumb–middle pinch | Right click |
| Thumb–middle pinch, then move up or down | Scroll |
| Fist held 1 s, or 30 s without hands | Sleep |

A pinch reads the fingers' speed as well as their distance: closing them quickly starts it early, and opening them wide lets go at once. A small gap has to show in two pictures, because the camera sees one now and then that is not there. The filters below hold the pointer still, but a pinch does not wait for them. Pinches are measured in the hand's own wrist-fixed frame (wrist at the origin, middle knuckle straight up), so turning the hand does not change them. The top corners show each visible hand in that frame (right hand top-right, left hand top-left), upright and still, with the thumb-to-index and thumb-to-middle lines turning green while a left or right click is on. Hand lines are white on a dark rim, so they read as dark on bright windows and light on dark ones.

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

If Hyprland places the screens differently, `handos layout` then prints the monitor rules that make the mouse cross the same way and offers to apply them at once (until Hyprland reads its settings again); add them to `hyprland.lua`, or to `hyprland.conf` if yours still uses that, to keep them. handOs never edits Hyprland's settings itself.

`handos calibrate` offers "all screens" when more than one is connected (or `--output all`): the guidance spans the arrangement and your hand moves across the screens as on the desk. Without a saved arrangement it opens the editor first.

### Settings

`~/.config/handos/handos.yaml` is optional; every key has a default. Parsing is strict: unknown keys, duplicate keys, anchors, custom tags and YAML 1.1 booleans (`yes`/`no`) are errors.

```yaml
tracker:
  command: null                  # program and arguments; unset: handos-tracker, or else handos-tracker-mp
  camera: /dev/video0
  resolution: [640, 480]
  fps: 30                        # highest rate, also used during recording unless paused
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
  eval: true                     # allow `handos eval`
limits:                          # for every script
  vm_memory_mib: 64
  turn_soft_ms: 2                # a warning
  turn_hard_ms: 50               # the script is interrupted
permissions:                     # ceilings for every script, yours included
  process_spawn: false           # the only one that is off by default
  # input_pointer, input_keyboard, clipboard_read, clipboard_write, screen_capture, windows_read,
  # windows_focus, audio_record, audio_play, control, net, provider, secret, fs_read
audio:
  max_seconds: 60                # longest recording
  sound: true
providers: {}                    # see Providers
packages: {}                     # see Packages
```

`handos apply` reads this file again, too; the tracker is restarted only if its section changed.

### Scripts

```bash
handos init       # writes ~/.config/handos/init.luau, handos.yaml and the types for your editor
handos check      # looks for mistakes: loads the script without a daemon, and runs luau-lsp if installed
handos preview    # runs it on the real overlay; clicks and keys are only announced
handos apply      # makes it live, or leaves everything as it was if it does not load
handos rollback   # back to the last script that worked
```

`check`, `preview` and `apply` take a file or a folder with an `init.luau` instead of your own. `handos apply --watch` applies again whenever you save.

A script says what should happen when. This one hangs a note in the air at a peace sign:

```lua
--!strict
local h, g = handos, handos.gesture

h.std.setup({ pointer = true, clutch = true, items = true }) -- the defaults

h.on(g.pose({ hand = h.hand.right, is = "peace" }):hold(0.4), function(e)
	h.std.note({ text = "hello", at = e.point }) -- pinch it to carry it
end)
```

`handos api` prints everything there is, with examples; the standard library (`h.std`) is Luau too and yours to copy: `handos api --std pointer`. A script that raises errors, runs too long or takes too much memory is stopped without harming the session: buttons and keys are let go, its items disappear, and the log (`handos logs`) says why.

### Providers

A provider is a program that answers questions for scripts, such as "what was said" or "complete this". Two are included:

```bash
uv tool install ./providers/whisper   # speech to text on this machine
uv tool install ./providers/openai    # any OpenAI-compatible server: text, and speech to text
```

```yaml
providers:
  stt: { command: [handos-provider-whisper, --model, base] }
  llm:
    command: [handos-provider-openai, --base-url, 'http://localhost:11434/v1', --model, 'llama3.2']
    # secrets: [OPENAI_API_KEY]     # from secrets.yaml, see below
```

Scripts call them by name: `h.provider("llm"):call("complete", { prompt = "…" })`. The daemon starts them when they are needed, talks JSON-RPC over their standard input and output, and gives them only the secrets listed. Secrets are `NAME: value` lines in `~/.config/handos/secrets.yaml` (mode 0600), or `HANDOS_SECRET_NAME` in the daemon's environment.

### Packages

`handos pkg add <git-url>[@rev]` clones somebody else's script, pins it, and grants it nothing. It runs with the capabilities you allow one by one: `handos grant <package> <capability>`. What a package may do is listed when it is added and by `handos pkg list`.

### Run as a service, with a hotkey

```bash
install -Dm644 packaging/systemd/handos.service ~/.config/systemd/user/handos.service
systemctl --user daemon-reload
systemctl --user enable --now handos
```

The service starts with your session and needs its Wayland variables. Hyprland 0.57 takes care of both, as does uwsm. An older Hyprland needs a line in `hyprland.conf`:

```
exec-once = dbus-update-activation-environment --systemd WAYLAND_DISPLAY HYPRLAND_INSTANCE_SIGNATURE XDG_CURRENT_DESKTOP
```

A hotkey that wakes handOs and puts it to sleep, in `hyprland.lua`:

```lua
hl.bind("SUPER + H", hl.dsp.exec_cmd("handos toggle"))
```

or in `hyprland.conf`:

```
bind = SUPER, H, exec, handos toggle
```

`Restart=on-failure` brings the daemon back within a second or two if it crashes. Its log is in `journalctl --user -u handos`.

### Commands

| Command | What it does |
|---|---|
| `handos daemon [--tracker PATH] [--record FILE] [--headless] [--replay FILE [--speed X]]` | Run the daemon. `--record` also writes every valid tracker packet to `FILE`. `--headless` runs without drawing or moving the pointer. `--replay` plays a trace or a choreography instead of starting the tracker. |
| `handos status` | The running daemon's state as JSON: mode, tracker state and rate, outputs, target, Vulkan driver, calibration in use. |
| `handos toggle`, `sleep`, `wake` | Change the mode. Prints the new mode. |
| `handos pause`, `resume` | Turn the camera off and on. The mode is kept. |
| `handos layout` | Arrange the screens as they stand on the desk (above). |
| `handos calibrate [--output NAME] [--seconds S]` | Measure your reach and pinch, hands-free, with guidance on screen (above). `NAME` may be `all`. `S` is how long each position is held. |
| `handos doctor` | Check the machine (above). |
| `handos bench` | Against the running daemon: 20 s asleep, then 20 s with hands up. Prints CPU of daemon, tracker and compositor, memory of daemon and tracker, frame rate and capture → draw latency, and writes JSON to `bench/`. |
| `handos bench --jitter TRACE [--windows REPS.json] [--output WxH]` | Offline: replay a trace and report pointer jitter (px RMS) over the `hold` windows. |
| `handos trace record FILE [--seconds S]` | Record tracker packets until Ctrl+C or `S` seconds. The daemon requests full rate even asleep, unless paused. If the camera must reopen, the timer starts with the first picture. |
| `handos trace replay FILE [--speed X] [--headless] [--awake]` | Play a trace through your script on its own clock. `--speed 0` plays as fast as possible. Without `--headless`, the overlay appears and **the system pointer moves**. `--awake` starts awake. |
| `handos trace render FILE --out VIDEO [--script S] [--size WxH] [--desktop H] [--background B] [--awake] [--captions]` | Turn a trace, or a choreography from `scenarios/`, into a video with sound. `B` is a colour, a picture or a video, and `H` the height of the desktop in logical pixels: a lower one makes everything larger. Touches nothing on the desktop. `--events LIST` also writes down every click, key, note and log line, `--camera FILM` puts the film the hands come from behind them, and `--scene FILE` takes the script and the answers from a choreography. |
| `handos init`, `check`, `apply [--watch]`, `preview`, `rollback` | Work on your script ([Scripts](#scripts)). |
| `handos api [--types \| --std MODULE]` | The scripting reference, the Luau type definitions, or the source of a standard-library module. |
| `handos eval CODE`, `mode [NAME]` | Run a line of Luau in the daemon; print or set the mode. |
| `handos inspect [--json]`, `logs [-f]`, `hud on\|off` | Watch gesture scores and processes live, read what scripts log, show the debug overlay. |
| `handos pkg add\|remove\|update\|list`, `grant`, `revoke` | Scripts by other people ([Packages](#packages)). |
| `handos --help`, `handos <cmd> --help` | Usage. |

Every command takes `--config FILE`. Exit codes: 0 success, 1 error, 2 usage error, 3 the daemon is not running, 4 the scripts have mistakes, 5 the daemon refused them, 6 a capability is denied. Recording never overwrites: if `FILE` exists, the command fails.

### Logging

Logging goes to stderr. Set the level with `HANDOS_LOG` (same syntax as `RUST_LOG`). The default is `info`.

```bash
HANDOS_LOG=debug  handos daemon   # one line per detected hand (track id, handedness)
HANDOS_LOG=trace  handos daemon   # one line per frame as well
HANDOS_LOG=handos=debug,warn handos daemon
```

The daemon logs malformed tracker packets at most once per second, so a misbehaving tracker can't flood the log.

## Try it with your own hands

`tools/recorder` films you while an animated figure shows how to move your hands. There are seven scenes: the pointer, all gestures, carrying things around, leaving the picture in the middle of a drag, and the three example scripts.

```bash
python3 tools/recorder/record.py        # camera and handOs on the same computer
tools/recorder/record.sh me@server      # the camera here, the films and the tests there
```

The second one runs on the computer with the camera and needs only `ssh` and a browser there; copy that one file over. It expects handOs in `~/handos` on the server; name another folder behind the server. If the connection breaks, start it again: the page is still open and goes on with the take it could not send.

The figure is your mirror image. It moves slowly, but pinches, shakes and swipes are as quick as handOs needs them, so copy those as you see them. Everything has a key:

| When | Keys |
|---|---|
| Before a take | <kbd>Space</kbd> record, <kbd>P</kbd> see it again, <kbd>←</kbd> <kbd>→</kbd> other scene, <kbd>−</kbd> <kbd>+</kbd> speed, <kbd>V</kbd> spoken hints, <kbd>C</kbd> other camera, <kbd>E</kbd> results, <kbd>?</kbd> all keys |
| During it | <kbd>Space</kbd> stop, <kbd>R</kbd> start over, <kbd>Esc</kbd> cancel |
| After it | <kbd>Enter</kbd> submit, <kbd>R</kbd> redo, <kbd>Space</kbd> watch again, <kbd>S</kbd> save on this computer, <kbd>Esc</kbd> throw away |

A take that you submit is tested at once with `tools/testbench`: the tracker finds your hands in the film, then handOs runs the scene without a desktop, on XFCE (X11) and on labwc (Wayland). Both desktops run in a container without a screen, and a window there writes down which clicks and keys arrive. The results show all runs side by side with your film in the corner, and what was expected beside what happened. On a desktop every click also has to land where it does without one, and handOs must not complain in its log. A test that has begun goes on when you end the recorder; what is left comes when you start it again.

```bash
python3 tools/testbench/bench.py                 # every scene you recorded
python3 tools/testbench/bench.py --rehearse      # the choreographies themselves, without a recording
python3 tools/testbench/bench.py pointer --desktop xfce
python3 tools/testbench/bench.py --live --size 1024x576
```

With `--live` the film takes the place of the camera while handOs runs, so the tracker has to keep up with it. On a slow computer a small screen leaves it more time.

It needs `cargo`, `ffmpeg` and Docker; without Docker, only the run without a desktop. `--tracker trackers/mediapipe-py/.venv/bin/handos-tracker-mp` has the tracker in Python find the hands. Your films stay in `recordings/`, which git ignores, and are never sent anywhere else.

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

# Only with a webcam: the tracker's own code for cameras
cargo test -p handos-tracker --test camera -- --ignored

# The tracker in Python
(cd trackers/mediapipe-py && uv run pytest)

# The recorder and the test bench
python3 -m unittest discover tools/recorder
python3 -m unittest discover tools/testbench

# The X11 backend with a real window manager
docker build -t handos-testbench tools/testbench
tools/testbench/x11.sh
```

What the suites cover:

| Suite | Checks |
|---|---|
| `handos-proto` tests and `tests/golden/` | Frame encoding round-trips (proptest) and a golden packet, `two_hands.bin`, that the Python encoder must also reproduce byte for byte |
| `handos-tracker` | Every kind of step in the networks against the results of Google's own engine, with AVX2 and without; finding, following and numbering hands; the conversation with the daemon |
| `handos-hands` | Hand identity, outlier rejection, 1€ filter and prediction on recorded traces |
| `handos-gesture` `tests/engine*` | The trigger engine: taps, holds, sequences, claims, modes, lost hands, random input (proptest), and 50 recorded clicks |
| `handos-scene`, `handos-render` | Canvas items, grabbing, tethers, strings that swing; the pictures themselves (software renderer, and the shaders with a software Vulkan driver if there is one) |
| `handos-script` | The scripting API with fake hands, flows, reloading, limits, scripts that try to do harm, and the type definitions against the live API |
| `handos-services`, `handos-platform-wayland` | Sound, HTTP, providers, files; typing any text with a keymap of its own, screenshots, the clipboard |
| `handos-host` `tests/recordings.rs` | The starter script with a real person's hands: 49 of 50 clicks, 46 of 50 words plucked off a finger, waking, every way a drag can end |
| `handos-host` `tests/scenarios.rs` | Every choreography in `scenarios/` with its script, at two speeds |
| `handos` `tests/` | The real binary: commands and exit codes, the control socket, applying, refusing and rolling back scripts, a daemon that dies on a bad script and comes back with the last good one |
| `handos-platform-x11` `tests/xfwm.rs` | The overlay, pointer, typing, clipboard and screenshots under XFCE's window manager, in a container |
| `trackers/mediapipe-py`, `providers/*` | `uv run pytest` in each |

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
  handos/                    the binary: CLI, daemon loop, tracker process, settings, packages
  handos-host/               one handOs without threads, clock or devices: the daemon, the renderer and the tests run it
  handos-script/             the Luau runtime: API, flows, generations, limits
  handos-gesture/            the trigger engine, pinches, how the hand box maps onto the screen
  handos-scene/              the canvas: items, grabbing, strings, sparks
  handos-render/             display lists, text and images, drawn with Vulkan or in software
  handos-services/           sound, microphone, HTTP, providers, files, secrets
  handos-model/              the types they all share: triggers, items, commands, events
  handos-hands/              hand conditioning: stable identity, outliers, 1€ filter, prediction, features
  handos-tracker/            the tracker: camera, hand model, one number for each hand; a program of its own
  handos-proto/              wire protocol: HandFrame encoding, control messages, .htrace files
  handos-platform/           what a desktop must offer, plus recording fakes (feature `fake`)
  handos-platform-wayland/   Wayland: overlay, pointer, keyboard, clipboard, screenshots, Hyprland windows
  handos-platform-x11/       the same for X11
runtime/                     the starter script, the standard library and the type definitions, all Luau
examples/                    scripts to try and to copy from
scenarios/                   choreographies for two hands, for the tests and `handos trace render`
providers/                   speech and language models as separate programs (uv projects)
trackers/mediapipe-py/       the tracker in Python (uv project)
traces/                      recorded traces used by the tests
packaging/systemd/           the user service
website/                     the user documentation (Astro and Starlight)
tools/recorder/              films your hands while you follow a figure
tools/testbench/             plays the films to handOs on XFCE and Wayland and reports what happened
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
| `could not start tracker` | The tracker isn't on PATH ([Install](#install)). `handos doctor` says which one is missing; `--tracker` takes a full path. Under systemd, the unit adds `~/.cargo/bin` and `~/.local/bin` to PATH. |
| `the daemon is not running` (exit 3) | Start it with `handos daemon` or `systemctl --user start handos`. |
| Pinches don't click, or click by themselves | Run `handos calibrate`, which measures your open and closed pinch. Keep the hand facing the camera: a hand turned edge-on shrinks the pinch distance. |
| The pointer can't reach the screen edges | Run `handos calibrate`, or widen `mapping.box`. |
| The service starts but nothing appears | The user manager lacks `WAYLAND_DISPLAY`. See "Run as a service". |
| `cannot use the camera /dev/video0` | The rest of the line says why: another program uses it, it is no camera, or you may not read it. List devices with `v4l2-ctl --list-devices` and check you're in the `video` group. |
| `hand_landmarker.task is not the model that handOs was made for` | The download is damaged or the model has changed upstream. Delete the file; the tracker downloads it again. |
| `ignoring malformed tracker packet` with `incompatible tracker protocol N` or `unsupported HandFrame protocol version N` | The tracker and daemon come from different versions. The daemon keeps running but drops every frame, logging this at most once per second. Reinstall the tracker from this checkout. |
| My script does nothing, or stopped | `handos logs` says why; `handos inspect` shows the scores of every gesture while you move. |
| No sound | `handos logs` says why (`no sound output: …`). With PipeWire, installing its ALSA plugin (`pipewire-alsa`) helps most often. |
| Low `fps` in `handos status` | `command` beside it says which tracker runs. The one in Python reached about 15 fps on a 2018 laptop; install `handos-tracker`. If it is that one, the room is probably too dark: cameras then take fewer pictures (`handos doctor` measures it). |

## License

MIT OR Apache-2.0, as declared in `Cargo.toml`.
