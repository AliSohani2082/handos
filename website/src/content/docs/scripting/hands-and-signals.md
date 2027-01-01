---
title: Hands and signals
description: Read hand landmarks and shape, and use live points and numbers to move or resize things on screen.
---

Use a hand's fingertip as the position of a canvas item and it follows your finger as you move. The fingertip is a signal, a value that the host updates without calling your script. Use `:get()` when you need the value at one moment.

:::example{film="signal-between"}
```luau
local h = handos
h.std.setup()

local left = h.hand.left.index.tip
local right = h.hand.right.index.tip
h.canvas.text({ text = "Between your fingers", at = h.signal.mid(left, right) })
```
:::

## Name a hand and its parts

`h.hand.left` and `h.hand.right` give you the user's left and right hands. Their `side` fields are `"left"` and `"right"`. Pass either to `h.hand.other(hand)` for the opposite hand. In a trigger, `h.hand.any` stands for either hand and its only field is `side = "any"`.

| Hand member | What it gives you |
| --- | --- |
| `wrist`, `palm.center` | Points at the wrist and the middle of the palm. |
| `aim` | A point between the thumb, index and middle tips, stabilised during a pinch. Use it to steer the pointer. |
| `thumb`, `index`, `middle`, `ring`, `pinky` | The named fingers. |
| `fingers` | The five fingers in the same order, starting at index 1. |
| `facing` | A number from 0 with the palm facing the camera to 1 with the back facing it. |
| `roll` | An angle in radians. Zero is fingers up, positive leans right. |
| `quality` | 1 when seen, 0.5 while its position is estimated, 0 when gone. |
| `visible` | A Boolean signal that is true while seen or estimated. |
| `:pinch(finger)` | A table with `point` halfway between the tips and `strength` from 0 (apart) to 1 (closed). For example, `h.hand.right:pinch("index")`. |
| `:pose()` | A name and score from 0 to 1 sampled now. Names are `"open"`, `"fist"`, `"point"`, `"peace"`, `"thumb_up"` and `"other"`. Returns two `nil` values when pose data is unavailable. |
| `align` | A shape-only view with `wrist`, all five named fingers and `fingers`. Its joint points remove position, rotation and size. Use them for shape rules. |

Each finger has a string `name`, a `tip` point and an `mcp` point (the knuckle at the palm). The index, middle, ring and pinky also have `pip` (middle joint) and `dip` (joint next to the tip). The thumb has `cmc` (joint at the wrist) and `ip` (joint next to the tip). Aligned fingers expose the same joint names and `name`. Screen-space fingers also have an `extension` signal from 0 (bent) to 1 (straight). For openness, use the `"open"` pose or read the individual extensions.

:::example{film="signal-pinch"}
```luau
local h = handos
h.std.setup()

local pinch = h.hand.right:pinch("index")
h.canvas.shape({
    kind = "ellipse",
    at = pinch.point,
    size = pinch.strength:remap(0, 1, 8, 40),
})
```
:::

## Use screen coordinates

Screen points use desktop pixels. Increasing `x` moves right and increasing `y` moves down. Use `h.point(x, y)`, `h.point({ x, y })` or `h.point({ x = x, y = y })` to make a fixed point. Where an API asks for a `PointLike`, you can pass a point signal, a coordinate table, or a canvas item for its centre.

To locate something on a screen without knowing its size or desktop position, use `h.point.output(fx, fy)`. Fractions `0, 0` give the top left and `1, 1` give the bottom right. The default screen is the one the hands reach. Use `h.point.output(name, fx, fy)` to select a screen by name. An unavailable screen gives the point no value.

A hand unit (hu) is about a palm's width. Gesture distances such as `near` and tap travel use hu so that moving closer to the camera does not require the same pixel distance. Offsets and `h.signal.distance` use pixels. Angles from `h.signal.angle` use radians, starting at zero to the right and increasing clockwise.

:::example{film="point-top"}
```luau
local h = handos

h.canvas.text({ text = "Top centre", at = h.point.output(0.5, 0.1) })
```
:::

handOs draws nothing while it is asleep. This script does not call `h.std.setup()`, so no gesture wakes it: run `handos wake` to see the text.

## Read or watch a signal

All three signal types have `:get()` and `:watch(hz, fn)`. Watching calls your function with the initial value and then when it changes, at most `hz` times a second and capped at 60. Save the returned handle and call `:remove()` to stop watching.

| Type | Current value from `:get()` | When the value is absent |
| --- | --- | --- |
| `Point` | A `Position` with plain numbers `x` and `y`. | `nil`. |
| `Number` | A plain number. | `nil`. A hand's `quality` reports 0 when the hand is gone. |
| `Boolean` | `true` or `false`. | A hand's `visible` reports `false` when it is gone. |

A position is a snapshot. It also offers `:get()` (the same position), `:offset(...)` and `:smooth(...)`. On a live `Point`, `.x` and `.y` are live `Number` signals. A point or number derived from a missing input normally has no value either. Smoothing and springs start fresh when their input returns. Check for `nil` before using a sampled point or number.

This script writes to the log where the right index finger is, each time the hand comes into view. Read it with `handos logs -f`.

:::example{film="signal-visible"}
```luau
local h = handos
local right = h.hand.right

right.visible:watch(4, function(visible)
    if visible then
        local tip = right.index.tip:get()
        if tip then
            print("Right index tip", tip.x, tip.y)
        end
    end
end)
```
:::

## Make a derived signal

Transforms return a new signal. Pass it straight to an API that accepts a live point or number.

| Point method | Result |
| --- | --- |
| `:offset(dx, dy)` | Moves the point by the given pixels. Either offset can be a number signal. Negative `dy` moves it up. |
| `:smooth(tau)` | Tracks the point with a smoothing time in seconds. Larger `tau` gives more smoothing and more lag. |

| Number method | Result |
| --- | --- |
| `:scale(k)` | Multiplies the value by `k`. |
| `:clamp(lo, hi)` | Keeps the value between `lo` and `hi`. |
| `:remap(from_a, from_b, to_a, to_b)` | Maps one range to another. Values outside the input range continue beyond the output range. |

| Function | Result |
| --- | --- |
| `h.signal.lerp(a, b, t)` | A point at fraction `t` from `a` to `b`, with 0 for `a` and 1 for `b`. The fraction can be a number signal. |
| `h.signal.mid(a, b)` | The halfway point. |
| `h.signal.distance(a, b)` | Distance in pixels as a number signal. |
| `h.signal.angle(a, b)` | Direction from `a` to `b` in radians as a number signal. |
| `h.signal.constant(value)` | A fixed number signal. |
| `h.signal.spring(target, opts?)` | A number that follows the target like a spring. The defaults are `stiffness = 220` for the pull and `damping = 26` for how much it slows down. |
| `h.signal.timer(seconds)` | A number that goes from 0 to 1 over the given seconds, starting at creation. It stays at 1 after that. |

## Next

- [Gesture triggers](/scripting/triggers/)
- [Canvas](/scripting/canvas/)
