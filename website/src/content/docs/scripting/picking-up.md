---
title: Picking up items
description: Let a hand pick up canvas items and drop them into a tray.
---

Use `h.interact.grab` to make a [canvas item](/scripting/canvas/) grabbable. handOs moves the item during the gesture and calls your handlers when something happens.

## Make a tray

Pinch the blue token with your index finger, carry it into the tray and release. The tray lights up as the token enters, then clears and removes the token on drop.

:::example{film="pickup-tray"}
```luau
local h = handos
h.std.setup()

local tray = h.canvas.shape({
    kind = "rect", at = h.point(510, 250), size = { 220, 150 },
    fill = "#263549", stroke = "#869bb4", radius = 16,
})
local token = h.canvas.shape({
    kind = "ellipse", at = h.point(230, 250), size = 56,
    fill = "#52afff", tags = "token",
})

h.interact.grab(token)
h.interact.target(tray, {
    accepts = "token",
    on_enter = function()
        tray:set({ fill = "#276653" })
    end,
    on_leave = function()
        tray:set({ fill = "#263549" })
    end,
    on_drop = function(item)
        tray:set({ fill = "#263549" })
        item:remove({ fade = 0.25 })
    end,
})
```
:::

## Set how an item is picked up

`h.interact.grab(item, opts)` and `h.interact.target(region, opts)` each return a handle. Call `:remove()` on the handle to stop that registration. `h.interact.held("left")` or `h.interact.held("right")` returns the item your package holds with that hand, or `nil`. Each hand can hold one item at a time.

A hand unit (hu) is about a palm's width. The grab and hover radii add reach around the item's hit area. To make an item ungrabbable, set `hit = false` on the item.

| Grab option | What it does |
| --- | --- |
| `by` | Gesture that stays active while you hold. Defaults to an index-finger pinch with either hand. |
| `hover_radius` | How close the hand needs to be for hover, in hu. Default 0.6. |
| `grab_radius` | How close the gesture must begin, in hu. Default 0.4. |
| `detach` | Default `false` picks up immediately. Use `true` for the default pull thresholds or a table with `distance` and `speed`. |
| `compliance` | How much of the pull an anchored item follows before it comes free, from 0 to 1. Default 0.35. |
| `tether` | What connects the item to its anchor while you pull. Use `"slime"` (default), `"line"` or `"none"`. |
| `grace` | Seconds to wait for a lost hand before cancelling. Default 0.3. |
| `on_hover(item, on, hand)` | The hand came near (`on = true`) or stopped hovering. |
| `on_grab(item, hand)` | The gesture picked up the item or began pulling it. |
| `on_detach(item, hand)` | The pull freed the item from its anchor. |
| `on_drop(item, at, target)` | The hand released a carried item. `at` is its position and `target` is the region value you registered, or `nil`. |
| `on_cancel(item, hand)` | The hold ended without a drop, for example when the hand stayed out of sight or released before detaching. |

Use your other hand to take an item anchored to one hand. For a note that follows a hand or sits in a group, `detach = true` makes you pull it free. The default distance is 1 hu and the default speed is 8 hu per second. A quick pull also needs at least 0.2 hu of stretch. If you release early, the item springs back. A carried item stays where you drop it.

## Receive items

A target can be a canvas item, a stroke region, a rectangle or a circle. handOs tests the centre of the carried item. When targets overlap, the topmost item target takes priority over a plain region. `accepts` defaults to all items. Give it a tag, a list of tags (any match counts) or a function that returns a boolean. The function cannot wait. It is asked during the hold and the answer is used for that hold.

Hover ends before `on_grab`. If you pull an item off its anchor, `on_detach` follows `on_grab`. As the carried item moves between targets, the old target gets `on_leave(item)` before the new one gets `on_enter(item)`. On release, the receiving target gets `on_drop(item, at)` before the grab's `on_drop(item, at, target)`. If the target removes the item, the grab callback is skipped. Clear your highlight in both `on_leave` and `on_drop`: a successful drop on the current target ends the hold without a separate leave.

## Use the standard gestures

`h.std.items.setup()` adopts existing and future items tagged `"grabbable"`. Pass `{ tag = "note", insert = false, discard = false }` to choose another tag and turn off the two extra gestures. By default, a double pinch inserts text or a picture into the window under the item, and a shake removes the held item.

Use `h.std.items.adopt(item, opts)` to adopt one item without tagging it. It returns the grab handle, accepts the grab options and defaults `detach` to `true`. Set `insert = false` to omit double-pinch insertion. A tap lasts less than 0.4 seconds and moves less than 40 pixels, with less than 0.4 seconds between taps. Call `h.std.items.insert(item)` to insert it directly from a handler. Insertion uses the same desktop permissions as [inserting text or images](/scripting/desktop/).

## Next

- [Standard library](/scripting/standard-library/)
