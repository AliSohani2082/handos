---
title: Try the examples
description: Play air strings, cut out a screenshot and collect words from speech with your hands.
---

Three scripts come with handOs, in the `examples/` folder of the checkout you [installed it from](/start/install/). Run the commands on this page in that checkout, with the daemon running. If handOs is asleep, wake it with an open palm or `handos wake`.

## Play strings in the air

You need speakers or headphones. Preview shows the overlay and can play sound. Stop it with **Ctrl+C** to return to your active script.

```bash
handos preview examples/air_strings.luau
```

<video class="film" src="/air-strings.mp4" poster="/air-strings.jpg" controls playsinline preload="none" aria-label="Animated hands stretch glowing strings in the air and pluck them."></video>

1. Pinch thumb and index finger on both hands. Pull them apart and open both pinches. A string stays between the two points.
2. Flick an extended index or middle finger across the string. A longer string plays a lower note.
3. Pinch one end and move it to change the note. Bring the ends close together and let go to remove the string.
4. Hold both fists for a moment to clear every string.

The script disables the hand pointer while you play.

## Cut out part of the screen

You need a desktop that lets handOs take pictures of the screen. This prints `true` if yours does:

```bash
handos eval 'handos.backend.supports("capture.region")'
```

Apply this script because preview cannot capture the screen.

```bash
handos apply examples/lasso_screenshot.luau
```

1. Hold a peace sign for half a second to enter draw mode.
2. Pinch thumb and index finger, draw a loop around what you want to capture, and open the pinch near where you started. The area inside the loop becomes an item.
3. Hold a peace sign again to leave draw mode. Pinch the picture to move it. Release it over the window where you want it, then use two quick pinches on the picture to paste it.
4. To discard the picture, shake the hand while holding it.

Run `handos rollback` to restore the previous script.

## Collect five words from speech

You need a microphone and two configured providers named `stt` and `llm`. The first transcribes your speech. The script calls the second provider’s `complete` method to choose five words as a JSON array. See [Providers](/use/providers/) for configuration.

Apply this script because preview cannot record or call the providers.

```bash
handos apply examples/five_words.luau
```

<video class="film" src="/five-words.mp4" poster="/five-words.jpg" controls playsinline preload="none" aria-label="An animated hand speaks a thought, and five words appear on its fingertips. The other hand pulls two of them off."></video>

1. Hold your right palm towards the camera. Touch its centre with the tip of your left index finger, with the back of your left hand towards the camera. Hold briefly until the recording starts.
2. Take your finger away and speak. Make a right fist when done, then open it again.
3. When words appear on the right fingertips, pinch a word with your left hand and pull it away from the fingertip. Open the pinch to leave the word where you want it. Use two quick pinches on it to type it into the window underneath.
4. Shake your right hand to clear the words still on your fingertips.

Run `handos rollback` to restore the previous script.

## Next

- [Gestures](/use/gestures/)
- [Write your first script](/scripting/first-script/)
