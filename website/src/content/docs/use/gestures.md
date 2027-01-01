---
title: Gestures
description: Use the starter script to control the pointer, move canvas items and draw in the air.
---

To wake handOs, face an open palm towards the camera with your fingers pointing up. Hold still for half a second. Either hand can wake it. The right hand controls the pointer in the starter script. You can also use `handos toggle` to wake or sleep from the terminal.

The film shows the main gestures in turn, performed by an animated hand.

<video class="film" src="/pointer.mp4" poster="/pointer.jpg" controls playsinline preload="none" aria-label="An animated hand clicks, double-clicks, drags, right-clicks, scrolls and falls asleep, with captions."></video>

## Control the desktop

Keep your palm towards the camera to aim or start a pinch. Turning your hand away stops the pointer, but a drag or scroll already in progress continues until you release.

The pointer follows a point between the thumb, index and middle fingertips. During a pinch, moving your wrist moves the aim without the fingertips closing together pulling it away.

| To do this | Use this gesture |
| --- | --- |
| Left click | Touch your thumb to your index fingertip and open again quickly. The click lands where the pointer was when the pinch began. |
| Drag | Pinch thumb to index and hold or move. The button goes down at the starting point. Move your hand farther to carry the pointer, then open to release. |
| Right click | Touch your thumb to your middle fingertip and open again without moving far. The click lands where you started. |
| Scroll | Pinch thumb to middle and move the hand up or down. Open to stop scrolling. |
| Sleep | Hold a fist for one second with either hand, or take both hands out of view for 30 seconds. |

A pinch held for about 0.35 seconds or moved by about 0.3 hand units (roughly a third of a palm width) can start the hold action. Dragging and scrolling wait until the aim moves more than 24 screen pixels from the start. If you hold an index pinch still, you press and release the left button in place. If you hold a middle pinch still, releasing it right-clicks.

## Pick up a canvas item

The canvas is the layer where scripts put things such as notes and pictures. Aim at an item tagged `grabbable`, pinch thumb to index and move it with your hand. Open your fingers to drop it.

- Double-pinch quickly in place to insert the item's text or paste its picture into the desktop beneath it, if the item has content.
- Shake the hand while holding an item to remove it.

The starter script handles items that other scripts put on the canvas. See [Picking up items](/scripting/picking-up/) to make one.

## Turn on drawing

Drawing starts disabled. In your starter script (`~/.config/handos/init.luau` by default), change `draw = false` to `draw = true`, then run `handos apply` to load your edit.

1. Hold a peace sign for half a second to enter draw mode.
2. Pinch thumb to index to start a stroke. Move your hand to draw and open your fingers to finish. You can draw with either hand.
3. Shake a hand in draw mode to clear the strokes.
4. Hold a peace sign again to leave draw mode.

## Read the marks

| Mark | Meaning |
| --- | --- |
| Mode badge | A blue dot with the word "handOs", or the name of a mode, at the top right shows that handOs is awake. The badge becomes faint after a few seconds. The sleep badge fades away entirely. Amber reports a problem or a pause. |
| Hand skeleton | The lines show the tracked fingers and palm near your aim. The white lines have a dark rim so you can see them against light and dark windows. |
| Corner hands | The upright diagrams show the left hand at the top left and the right hand at the top right. On the pointer hand, the diagrams label the pinches **LEFT CLICK** and **RIGHT CLICK**. The lines show how close the pinches are and turn green when recognised. |
| Pinch dot | A brief flash marks the start of a pinch the script listens for. |
| Hold ring | The ring fills while a timed gesture counts down. The starter's pointer pinches omit the ring. |

## Use your left hand

In the starter script, change `pointer = { hand = "right" }` to `pointer = { hand = "left" }`. In `handos.yaml`, set `pointer.hand` to `left` as well, then run `handos apply` so calibration and the corner widget use the same hand. The starter script's explicit choice takes precedence over the YAML for pointer gestures.

## Make pinches easier to read

Aim first, then close the thumb and chosen fingertip cleanly. Open them wide to release promptly. Keep the fingertips visible to the camera so the tracker can see the gap open and close. If clicks fire too early or fail to register, measure your own open and closed pinch.

## Next

- [Calibrate your reach and pinch](/use/calibrate/)
- [Choose which screen to control](/use/screens/)
