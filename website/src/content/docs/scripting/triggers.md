---
title: Gesture triggers
description: Choose what handOs watches for, combine gestures, and decide which binding wins when gestures overlap.
---

Use `h.gesture` to describe what handOs should watch for. Pass the trigger to `h.on` with a handler, the function to run when the gesture happens.

:::example{film="trigger-tap"}
```luau
local h = handos
h.std.setup()

-- A quick pinch with the left hand is a middle click, where the right hand points.
h.on(h.gesture.pinch({ hand = h.hand.left }):tap(), function()
    h.desktop.click("middle")
end)
```
:::

## Choose a trigger

In the table, `g` stands for `h.gesture`. Wherever a trigger takes `hand`, it defaults to `h.hand.any`. You can specify `h.hand.left` or `h.hand.right`, or use the strings `"left"`, `"right"` and `"any"`. Finger names are `"thumb"`, `"index"`, `"middle"`, `"ring"` and `"pinky"`. A hand unit (hu) is about a palm's width.

| Trigger | What it watches for | Options |
| --- | --- | --- |
| `g.pinch(opts?)` | Thumb tip meets another fingertip. A folded finger cannot start a pinch, and closing the hand into a fist can cancel it. | `hand`, `finger` (default `"index"`), `enter` and `exit` (0.75 and 0.45). |
| `g.near(opts)` | Two points come close. Direct hand landmarks are compared in the camera image. For landmarks on different hands, the hands must appear roughly the same size. | Required `a` and `b` points, `within` (default 0.35 hu, using the hand of `b` if available, otherwise `a`). At least one point must depend on a hand. |
| `g.pose(opts)` | A named hand shape. | `hand`, required `is` (`"open"`, `"fist"`, `"point"`, `"peace"` or `"thumb_up"`), `enter` and `exit` (0.7 and 0.5). |
| `g.facing(opts?)` | The requested side faces the camera. | `hand`, `side` (`"palm"` by default, or `"back"`), `enter` and `exit` (0.75 and 0.6). |
| `g.extended(opts)` | The listed fingers are straight. | `hand`, required non-empty `fingers` list, `others` (`"any"` by default, or `"curled"`), `enter` and `exit` (0.7 and 0.5). |
| `g.motion(opts)` | A palm swipe travels at least 2 hu along its main axis within 0.3 seconds. A shake reverses direction at least three times, travelling 0.4 hu per reversal, within 0.6 seconds. However long you go on shaking, it counts once. | `hand`, required `kind` (`"swipe"` or `"shake"`). A swipe accepts `direction` (`"left"`, `"right"`, `"up"`, `"down"`). A shake accepts `axis` (`"x"` or `"y"`). Omit the direction or axis to accept any. |
| `g.cross(opts)` | A fingertip crosses a line segment on screen. The endpoints can move. | `hand`, required `line` (a line or string item, or a pair of points), `fingers` (one name or a list, default index), `min_speed` (default 1.5 hu per second). |
| `g.inside(opts)` | A point enters a region. | Required `point` and `region`. |
| `g.present(opts?)` | A hand is tracked, including while its position is briefly estimated. | `hand`. |
| `g.custom(name, fn, opts?)` | A function you write reports a score from 0 to 1, or a Boolean. | Required `name` and `fn`, `enter` and `exit` (0.7 and 0.5). |

For triggers with a score, `enter` is the threshold to begin and `exit` is the threshold below which the trigger ends. Keep `exit` at or below `enter`. A lower exit threshold lets the score wobble without repeatedly starting the gesture. A `near` trigger has its own margin and ends when the points reach 1.4 times `within`.

Motion and crossings fire once. A swipe event includes `direction`. A crossing gives you `finger`, `along` (0 at the first endpoint, 1 at the second), `speed` in hu per second and `side` (for a line pointing right, 1 below and −1 above).

:::example{film="trigger-swipe"}
```luau
local h = handos
local g = handos.gesture
h.std.setup()

h.on(g.motion({ kind = "swipe", direction = "down" }), function()
    h.notify("Downward swipe")
end)
```
:::

A custom recogniser runs each camera frame. It can read signals with `:get()` and must return without waiting. handOs disables a recogniser if it errors or exceeds 0.2 ms for 30 consecutive frames. `g.learned` raises an unsupported error in this version. Combine `pose`, `extended` and `facing` to describe a shape.

:::example{film="trigger-custom"}
```luau
local h = handos
local g = handos.gesture
h.std.setup()

local roll = h.hand.right.roll
local tilt = g.custom("tilt right", function()
    local angle = roll:get()
    return angle ~= nil and angle > 0.7
end)

h.on(tilt:hold(0.5), function()
    h.notify("Right hand tilted")
end)
```
:::

Use a circle around a screen-relative point to make a target for a fingertip. A region can also be a rectangle in pixels, a canvas item or a region made from a stroke.

:::example{film="trigger-inside"}
```luau
local h = handos
local g = handos.gesture
h.std.setup()

local target = h.point.output(0.5, 0.2)
h.canvas.shape({ kind = "ellipse", at = target, size = 100 })
h.on(g.inside({
    point = h.hand.right.index.tip,
    region = { center = target, radius = 50 },
}):hold(0.5), function()
    h.notify("Target reached")
end)
```
:::

## Change when a trigger fires

Each modifier returns a new trigger. Save the original when you want several versions of the same gesture.

| Modifier | Effect |
| --- | --- |
| `:hold(seconds, opts?)` | Begins once the gesture lasts this long. Use `or_move` to start sooner if the hand moves that many hu, or `still` to restart the timer if it moves farther than that many hu. Choose only one. Set `ring = false` to hide the progress ring. |
| `:tap(max?)` | Fires on release if the gesture lasted less than `max` seconds (default 0.4) and moved less than 0.3 hu. Also accepts `{ max = ... }`. |
| `:double_tap(gap?)` | Fires on release of the second valid tap. Each tap uses the default duration and movement limits. The second must begin within `gap` seconds of the first release (default 0.4). Also accepts `{ gap = ... }`. |
| `:cooldown(seconds)` | Blocks a new start for this long after an end, cancellation or fire. Both hands share a binding's cooldown. |
| `:priority(number)` | Gives a binding precedence over a competing binding of the same rank with lower priority. Default 0. The `priority` option to `h.on` overrides it. |
| `:claims(...)` | Replaces the default resource claims. Pass names as separate arguments or a list. Pass `{}` to clear the claims. |

Use hold and tap modifiers on gestures that last, such as a pose or a pinch. A swipe, shake, crossing or tap is instantaneous. To give a pinch separate tap and hold actions, derive both from the same trigger value. Once the hold begins, its sibling taps are suppressed for that pinch. The example uses the left hand, because the standard pointer already uses the right hand's index and middle pinches.

:::example{film="trigger-hold"}
```luau
local h = handos
local g = handos.gesture
h.std.setup()

local pinch = g.pinch({ hand = h.hand.left, finger = "middle" })

-- Quick: go back in the browser.
h.on(pinch:tap(), function()
    h.desktop.key("alt+left")
end)

local function release()
    h.desktop.key_up("ctrl")
end

-- Held: Ctrl stays down, so that the right hand can select several things.
h.on(pinch:hold(0.4), {
    began = function()
        h.desktop.key_down("ctrl")
    end,
    ended = release,
    cancelled = release,
})
```
:::

## Combine triggers

| Combination | When it matches | What `h.hand.any` means |
| --- | --- | --- |
| `g.all({ a, b, ... })` | Every part matches at once. | Each run uses the same hand for every positive `any` part. |
| `g.any({ a, b, ... })` | At least one part matches. If a matching part stays active, the combination stays active too. | Each hand has its own run. Either or both can match. |
| `g.none({ a, b, ... })` | No part matches. | Checks both hands, even inside a combination that is running for one hand. |
| `g.seq({ a, b }, within?)` | The second trigger begins within `within` seconds of the first beginning. Default 0.8 seconds. The first can still be active. | Both positive parts use the same hand unless you name a specific hand in one of them. |

Use explicit left and right selectors when two different hands must contribute. All combinations need a non-empty list, and a trigger can have up to 128 parts, counting each gesture and each combination. `seq` takes exactly two.

:::example{film="trigger-palm"}
```luau
local h = handos
local g = handos.gesture
h.std.setup()

local palm = g.all({
    g.pose({ is = "open" }),
    g.facing({ side = "palm" }),
})
h.on(palm:hold(0.6):cooldown(2), function()
    h.notify("Open palm held towards the camera")
end)
```
:::

:::example{film="trigger-seq"}
```luau
local h = handos
local g = handos.gesture
h.std.setup()

h.on(g.seq({
    g.pose({ is = "peace" }),
    g.pose({ is = "thumb_up" }),
}, 1), function()
    h.notify("Confirmed")
end)
```
:::

## Resolve competing gestures

A pinch claims its finger on the hand that performed it. Other primitives claim nothing by default. A combination claims the pinch resources from all its positive branches, even with `any` when only one branch matches. Set `:claims` on the combined trigger to replace that list.

Use `"hand:left"` or `"hand:right"` for a whole hand, `"pinch:right:index"` for a single pinch, and `"pointer"` or `"keyboard"` for shared desktop resources. A whole-hand claim conflicts with any pinch claim on that hand. Separate pinch fingers can be claimed independently. An `any` claim, such as `"hand:any"`, follows the hand selected by a positive `any` trigger. Use an explicit side when the trigger has no such selector.

When bindings compete for the same resources, grabs and process claims can take precedence over ordinary bindings. Binding mode rank comes before priority. Within the same rank, higher priority wins, then more primitive triggers, then earlier registration. A winning start can cancel an active lower-ranked gesture. A losing start must wait for a fresh gesture. Release anything your handler holds down in both `ended` and `cancelled`.

## Next

- [Hands and signals](/scripting/hands-and-signals/)
- [Handlers and modes](/scripting/handlers-and-modes/)
