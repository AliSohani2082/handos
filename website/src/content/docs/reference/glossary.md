---
title: Glossary
description: The words handOs uses for its own things, in one or two sentences each.
---

A name in `code` is how the thing is called in a script. Each entry links to the page that explains it.

## Hands and gestures

| Word | Meaning |
| --- | --- |
| Hand unit, hu | A distance measured by the hand itself: 1 hu is about the width of your palm, near the camera or far from it. [Hands and hand units](/concepts/hands/) |
| Reach | The part of the camera picture that is stretched over the whole screen. Calibrating measures it. [Calibrate your hand](/use/calibrate/) |
| Pinch | The thumb touching another finger. handOs watches each finger separately. [Gestures](/use/gestures/) |
| Pose | The shape of a hand: open, fist, point, peace or thumb up. [Hands and signals](/scripting/hands-and-signals/) |
| Trigger | A description of what to watch for, such as a pinch held for 0.4 seconds. [Triggers, bindings and handlers](/concepts/gestures/) |
| Modifier | Makes a new trigger from an old one: `:hold(0.4)`, `:tap()`. [Gesture triggers](/scripting/triggers/) |
| Claim | What a trigger takes for itself, such as the index pinch of the right hand, so that one movement does not do two things. [Triggers, bindings and handlers](/concepts/gestures/) |
| Signal | A value that changes as your hands move, such as the place of a fingertip. [Signals](/concepts/signals/) |

## Scripts

| Word | Meaning |
| --- | --- |
| Handler | Your function that runs when a trigger fires. [Triggers, bindings and handlers](/concepts/gestures/) |
| Binding | A trigger and its handler, tied together with `h.on`. [Triggers, bindings and handlers](/concepts/gestures/) |
| Mode | A set of bindings that is live or not. Modes let one gesture mean several things. [Modes, awake and asleep](/concepts/modes/) |
| Awake, asleep | Whether handOs acts on your hands. Asleep, only the bindings of the mode `sleep` are live. [Modes, awake and asleep](/concepts/modes/) |
| Flow | A function that may wait, for an interaction with several steps. [Flows and processes](/concepts/flows/) |
| Process | One run of a flow. What it made goes when it ends. [Flows and processes](/concepts/flows/) |
| Detach | Let something outlive the process that made it. [Flows](/scripting/flows/) |
| Turn | The stretch in which a script runs without waiting. One that takes too long is stopped. [Generations and turns](/concepts/generations/) |
| Generation | One loaded set of scripts. `handos apply` replaces it as a whole. [Generations and turns](/concepts/generations/) |
| Store | `h.store`: values that outlast a changed script. [Services](/scripting/services/) |

## On the screen

| Word | Meaning |
| --- | --- |
| Canvas | The transparent layer over your windows that scripts draw on. [Canvas and items](/concepts/canvas/) |
| Item | One thing on the canvas: a text, picture, shape, stroke, string or group. [Canvas and items](/concepts/canvas/) |
| Anchor | What an item hangs on: a place, a signal or another item. [Canvas and items](/concepts/canvas/) |
| Grabbable | Said of an item that can be pinched and carried. [Picking up items](/scripting/picking-up/) |

## Around handOs

| Word | Meaning |
| --- | --- |
| Daemon | The part that runs in the background and does the work: `handos daemon`. [How handOs works](/intro/architecture/) |
| Tracker | The program that finds the hands in the camera picture. The daemon starts it. [How handOs works](/intro/architecture/) |
| Package | A folder with a script and its description, usually from a Git repository. It runs in an environment of its own. [Packages, capabilities and providers](/concepts/packages/) |
| Capability | One thing a package asks to do, such as using the clipboard. You grant it or not. [Capabilities](/reference/capabilities/) |
| Provider | A program that does a service for scripts, such as turning speech into text. [Use providers](/use/providers/) |
| Trace | A recording of hand points that can be replayed without a camera. [Debug a script](/scripting/debugging/) |

## Next

- [How handOs works](/intro/architecture/) shows how these parts work together.
- [Scripting API](/reference/api/) has every function and type.
