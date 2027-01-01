# The tracker in Rust

`handos-tracker` finds the hands in the camera's pictures. Since January 2027 it does so in place of `handos-tracker-mp`, which is written in Python. Both use the same model, `hand_landmarker.task` of Google's MediaPipe, and talk to the daemon in the same way, so they can be compared and exchanged.

## What it gained

| | In Python | In Rust | Goal |
|---|---|---|---|
| Memory | 195 MB | 24 MB | 90 MB: reached |
| From its start to the first hands | 0.8 s | 0.3 s | 1.5 s: reached |
| Distance between the two, on average | | 0.016 hand units | 0.1: reached |
| Hands found, of 2262 in six films | 97.1 % | 96.5 % | |
| How far they are from the truth | 5 to 9 mm | 5 to 9 mm | |
| Age of a picture when its hands arrive, one hand | 38 ms | 10 ms | |
| … two hands | 37 ms | 19 ms | |

A hand unit is the width of the palm. What it costs, as a part of one processor core:

| In the picture | Pictures a second | In Python | In Rust |
|---|---|---|---|
| An empty room | 5 | 10.6 % | 1.0 % |
| Somebody, but no hands | 5 | 10.3 % | 3.1 % |
| One hand | 15 | 38 % | 18 % |
| One hand | 30 | 73 % | 33 % |
| Two hands | 15 | 35 % | 28 % |
| Two hands | 30 | 67 % | 55 % |

The daemon asks for 30 pictures a second while hands move fast or pinch, for 15 while they rest, and for 5 while nobody is there.

With the starter script, handOs can stay at `tracker.idle_fps` (5 by default) while asleep even with hands on the keyboard. It speeds up when a hand comes into view or begins the wake gesture. A script that listens for a swipe during sleep keeps the rate above idle while hands are visible.

In a film of somebody at a desk, whose hands are in the picture most of the time, that makes 8 pictures a second in place of 25, and 16 % of a core in place of 44 % with the tracker in Rust. The one in Python used to need 58 % there. A palm that comes into the picture wakes it a little sooner than before because the three pictures it takes to recognise the hand are closer together.

## What is not reached

The goals for the processor are 3 % of a core asleep and 35 % with two hands, both together with the daemon.

- **Asleep:** reached in an empty room. Somebody who sits there moves a little all the time, and then the tracker alone needs these 3 %. `tracker: {idle_fps: 3}` in `handos.yaml` makes that 2.2 %, and waking takes 0.07 s longer on average. Hands in the picture cost more, as in the film above.
- **Two hands:** possible at 15 pictures a second, not at 30. For every hand the model needs 330 million multiplications per picture. The tracker does them at three quarters of the speed that a processor with AVX2 has at best, so only another model would be much cheaper.

`handos bench` measures both on your computer.

## How it works

1. It reads the camera through the kernel's interface (V4L2), without compression if the camera can do that at the wanted rate, or else as JPEG. Only pictures that are needed are decoded.
2. A first network finds palms in the whole picture. It runs 20 times a second at most while no hand is known, 7 times while one is, and once a second as long as nothing changes in the picture.
3. A second network finds the 21 points of a hand in a cut-out around the palm. They also say where to cut in the next picture, so the first network has nothing to do while both hands are known.
4. Every hand keeps its number, even if it is lost for a moment.

The design had planned to run the networks with ONNX Runtime. That would have needed a converted model and a large C++ library. These two networks have only 13 kinds of steps, so `crates/handos-tracker/src/network.rs` reads Google's file as it is and does just these, and that is where most of the memory was saved. Its tests compare each kind of step with the results of Google's own engine.

## How it was measured

On a virtual server with two cores of an AMD EPYC 9354P, three times each, both trackers in turns. Pictures of 640 × 480 came from memory at 30 a second, as from a webcam: uncompressed for the one in Rust, as JPEG for the one in Python, because that is what each asks a webcam for. If a camera has only JPEG, the one in Rust needs about 1 ms more for a picture. Accuracy was measured with films for which the place of every point of each hand is known.

Not measured yet: a real webcam (the code for cameras was tested with the one that the Linux kernel pretends to have, `vivid`), and a laptop. Without AVX2 the tracker needs about three times as long for a picture.

## Comparing them yourself

```bash
handos bench                                                     # with the daemon and your camera: memory, processor, delay
handos-tracker --film hands.mp4 --trace rust.htrace              # the hands in a film, for `handos daemon --replay`
handos-tracker-mp --film hands.mp4 --trace python.htrace
```
