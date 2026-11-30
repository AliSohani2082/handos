# M1 results

The M1 exit criteria (PRD): the latency and jitter budgets are met or revised with measured values, pinch click reaches 95 of 100, and there is no false activation while asleep during 2 hours. This file records each number and how it was measured (plan Task D8). Rows marked *pending* need a person at the laptop. The procedure for each is below the table.

| # | Measure | Budget | Result | Status |
|---|---|---|---|---|
| 1 | Pointer jitter, 20 s still hold (`traces/still-hold.htrace`) | ≤ 3 px RMS | — | pending |
| 1a | Pointer jitter, rest gaps between clicks in `click-good.htrace` (49 gaps × 0.3 s, 1920×1080, default box) | ≤ 3 px RMS | 3.81 px RMS | provisional, offline |
| 2 | Pinch click on `tools/click-test.html` | ≥ 95 / 100 | — | pending |
| 2a | Recorded clicks that press inside their rep window (`click-good.htrace`, replay test) | ≥ 45 / 50 | 49 / 50 | met, offline |
| 3 | Wakes while asleep, 2 h of desk work | 0 | — | pending |
| 3a | Wakes outside open-palm holds, `pluck-good.htrace` from asleep (gesture replay test) | 0 | 0 | met, offline |
| 4 | `handos bench`: daemon RSS | ≤ 40 MB | — | pending |
| 4 | `handos bench`: compositor overhead while tracking | ≤ 6 % core | — | pending |
| 4 | `handos bench`: daemon + tracker asleep | ≤ 3 % core | — | pending |
| 4 | `handos bench`: capture → draw p50 / p95 | part of row 5 | — | pending |
| 5 | Motion-to-photon, slow-motion video | p50 ≤ 90 ms, p95 ≤ 130 ms | — | pending |
| D2 | Does Hyprland release a button held by a virtual pointer whose client is SIGKILLed? | — | — | pending |

## The pinch, settled in Phase D

B10 found that MediaPipe's world landmarks never close a real thumb–index pinch: the smallest 3D gap per click was 0.37–0.59 hu, against 0.30 to begin. Phase D measured both distances on `traces/click-good.htrace` and found a second cause.

**The lost release.** At 15 fps a frame is 67 ms. A pinch whose last held frame came before the 0.3 s tap limit and whose release frame came after it was neither a click (too long) nor a drag (the drag starts only on a held frame), so it vanished. Most of the B10 misses were this. A pending pinch that crosses the tap limit on its release frame is now a drag from where it began to where it ended, as the spec's drag rule implies. Tap motion is now measured on the index knuckle (the pointer), not on the pinch midpoint, which travels as the fingers close and open.

**The distance.** With the release fixed, the two distances compare like this on the same recording (sweep of the open and closed anchors; "palm" and "pluck" count left-button presses on the other two traces, where none is wanted):

| Distance | Anchors (open / closed hu) | Clicks of 50 | Presses on palm / pluck |
|---|---|---|---|
| World (3D) | 0.60 / 0.20 (spec) | 0 | 0 / 0 |
| World (3D) | 1.00 / 0.45 | 48 | 0 / 4 |
| World (3D) | 1.10 / 0.50 | 50 | 0 / 6 |
| Image (2D) | 0.60 / 0.20 | 49 | 0 / 0 |
| Image (2D) | 1.00 / 0.40 | 49 | 0 / 0 |

The world distance only works with anchors tuned to this recording, and then it presses on the pluck exercise. The image distance gives 49 of 50 across every anchor tried, with no stray presses. M1 uses the image distance with the spec's anchors (0.60 / 0.20) as the default, and `handos calibrate` measures the user's own open and closed distances in the same units. Its known weakness is a hand turned edge-on to the camera, where the image distance shrinks. The one miss (rep 0) never closed below 0.50 hu.

## Procedures

**1. Jitter.** Calibrate first (`handos calibrate`). Wake handOs, hold the right hand still at chest height, then `handos trace record traces/still-hold.htrace --seconds 20`. Write a windows file covering the hold, for example `{"hold": [{"start_us": <first frame + 2 s>, "end_us": <last frame>}]}`, and run `handos bench --jitter traces/still-hold.htrace --windows <that file> --output <your output's logical size>`.

**2. Clicks.** Open `tools/click-test.html` fullscreen (F11) on the output handOs targets. Wake handOs, pinch Start, then click all 100 dots by pinching. Copy the JSON result here.

**3. False activations.** `handos sleep`, then `handos trace record traces/desk-2h.htrace --seconds 7200` while doing normal desk work (typing, mouse, phone, coffee). Count wakes with `journalctl --user -u handos | grep 'mode changed' | grep Default`, or by subscribing to `mode.changed`. Keep the trace as a soak fixture if it stays under about 150 MB; otherwise cut a 20-minute excerpt.

**4. Bench.** With the daemon running and calibrated: `handos bench`. It sleeps handOs for 20 s with hands down, then wakes it for 20 s with both hands up, and prints the table. The JSON lands in `bench/`.

**5. Motion-to-photon.** Film the hand and the screen together with a phone at 240 fps. Make sharp moves and count frames from the hand's turn to the pointer's turn; 1 frame is 4.2 ms. Take p50 and p95 over at least 20 moves.

**D2. SIGKILL during a drag.** Start a drag with a held pinch, then `kill -9 $(pidof handos)`. Note whether the button is still held in the compositor (for example, the window keeps following the real mouse). systemd restarts the daemon within 2 s either way. Record the answer here and in the design doc's failure table.

When rows 1–5 are filled in, update the PRD budget table in the design doc: met, or revised to the measured value.
