---
title: Calibrate your hand
description: Measure your comfortable reach and pinch distances with guidance on screen.
---

Run calibration if the pointer is hard to move to the screen edges or your pinches are hard to recognise. The daemon must be running on your desktop.

```bash
handos calibrate
```

## Follow the on-screen steps

1. If several screens are connected, handOs numbers them and asks which to use. Type a screen number or output name, press Enter to use the focused screen, or type `a` to use all screens. With one screen, handOs chooses it for you.
2. Rest your elbows as you would while working. Hold your pointer hand where it is most comfortable, with your palm towards the camera. Keep it still to measure the centre.
3. Reach left, right, up and down in that order. On each step, move past the dashed guide as far as is comfortable and hold still.
4. Return to the middle. Spread your thumb and index finger wide apart with your palm towards the camera and hold still.
5. Press your thumb and index fingertip firmly together and hold still.

The ring fills as you hold still. Each completed step advances by itself, and the terminal also prints the instructions and progress. If your reach is too narrow or the open and closed pinch measurements are too close, handOs asks you to repeat the relevant steps.

Normal gestures and pointer actions are suspended during calibration. Press Ctrl+C in the terminal to cancel and return to normal use.

## Choose a screen or hold time

```bash
handos calibrate --output HDMI-A-1
handos calibrate --output all --seconds 2
```

| Option | What it does |
| --- | --- |
| `--output NAME` | Shows the guides on the named output and skips the screen menu. |
| `--output all` | Spans the screens as arranged on your desk. If no arrangement is saved, handOs opens the layout editor first. |
| `--seconds S` | Sets how long to hold each position still for averaging. The default is 1 second. The accepted range is 0.1 to 10 seconds. |

The choice of screen is for the calibration session. Set `mapping.target` separately to change which screen your hand normally controls.

## What changes

Calibration saves the rectangle of camera space that your pointer hand can comfortably reach. handOs maps this rectangle to your target screen or screens. It also saves your open and closed thumb-to-index distances, in hand units, to tune pinch recognition. One hand unit is about a palm’s width.

The result applies immediately and goes in `~/.local/state/handos/calibration.yaml`, or under `$XDG_STATE_HOME/handos/` if you set an absolute state directory. `handos status` shows which box and pinch settings are in use.

If you set `mapping.box` in `handos.yaml`, that box takes precedence. Remove the setting to use the calibrated reach. The pinch calibration can still apply when you set your own box.

## Undo calibration

Move `calibration.yaml` out of the state directory and restart the daemon. handOs then uses its default pinch distances and uses either your explicit `mapping.box` or the default reach box. To restore those measurements later, move the file back and restart again.

## Next

- [Set up multiple screens](/use/screens/)
- [Check the starter gestures](/use/gestures/)
