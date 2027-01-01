---
title: Drawing on the canvas
description: Draw text, pictures and shapes over your desktop and attach them to your hands.
---

Use `h.canvas` to draw items over your desktop. Give an item a fixed screen point, attach it to a hand or place it inside a group.

## Put a label on your hand

This label trails your right palm and disappears when your hand leaves the picture.

:::example{film="canvas-label"}
```luau
local h = handos
h.std.setup()

h.canvas.text({
    text = "Right hand", at = h.hand.right.palm.center,
    offset = { 0, -65 }, follow = { stiffness = 180, damping = 24 },
    background = "#18324e", color = "white",
})
```
:::

## Place and style items

Screen coordinates are in pixels, with x increasing rightwards and y downwards. A point can follow a hand landmark or another item's centre. Lines, strokes and strings can place themselves from their points. Children of a group can use just an offset.

| Shared option | What it does |
| --- | --- |
| `at` | Point that places the centre. Use `h.point(x, y)`, a point from a hand or an item. |
| `offset` | Pair of values added to the anchor, in pixels. With no anchor in a group, it is relative to the group's centre. |
| `follow` | `"rigid"` (default) sticks to the point. A table makes it spring after the point, with `stiffness = 220` and `damping = 26` by default. |
| `rotation`, `scale` | Clockwise radians around the centre (default 0) and size multiplier (default 1). |
| `opacity`, `visible` | Opacity from 0 to 1 (default 1) and whether to draw (default true). |
| `z` | Draw order. Higher values are on top. Default 0, or −100 for skeletons. |
| `hit` | Where a [grab](/scripting/picking-up/) can reach the item: `"bounds"` (default), a radius in pixels or `false`. |
| `tags` | A string or list of strings to find the item later. |
| `on_anchor_lost` | `"hide"` until the anchor comes back (default), `"hold"` to keep the last position (default for strokes), or `"remove"`. |
| `data` | Your own value, available as `item.data`. Defaults to a table. |

Numeric properties such as `rotation`, `scale`, `opacity` and `z`, the components of `offset`, and the boolean `visible` can follow [signals](/scripting/hands-and-signals/).

## Choose an item

| Constructor | Options |
| --- | --- |
| `text` | `text` is a string or number. `font` defaults to system sans-serif, `size` to 24 pixels and `color` to white. Set `background` for a box, with `padding` and corner `radius` both defaulting to 8 pixels. `max_width` wraps text, `width` fixes the box width and `align` is `"left"` (default), `"center"` or `"right"`. |
| `image` | `image` or `source` takes an image value or a path relative to the package. A file outside the package needs `fs.read:<path>`. `size` defaults to the picture's own size. `fit` is `"contain"` (default, whole image), `"cover"` (crop) or `"fill"` (stretch). Corner `radius` defaults to 0. |
| `shape` | `kind` is `"rect"`, `"ellipse"`, `"line"` or `"polyline"`. Rectangles and ellipses need `size`. Lines need exactly two `points` and polylines need at least two. With `at`, coordinate pairs in `points` are offsets, while Points and items keep their positions. `fill` colours the inside (except for lines), and `stroke` colours the outline or line. Use `false` to clear either. Without a fill or stroke the default is a white outline. `stroke_width` defaults to 2 pixels, `glow` to 0, and a rectangle's corner `radius` to 0. An ellipse's `sweep` draws a fraction of its outline clockwise from the top, from 0 to 1 (default 1). |
| `stroke` | `from` is the moving pen point. `width` defaults to 4 pixels, `color` to white, `glow` to 0 and `smoothing` to 0.5 (from 0 to 1). |
| `string` | `from` and `to` are the endpoints. `width` defaults to 3 pixels, `color` to light blue and `glow` to 14 pixels. Call `:pluck(at, strength)` to make it vibrate. Both arguments range from 0 to 1, defaulting to 0.5 along the string and 0.7 strength. |
| `group` | `children` is a list of items. Children can use `offset` to sit around the group centre. Move, fade or remove the group as one item. |
| `skeleton` | Pass `"left"` or `"right"` directly to get handOs's drawing of that hand. Style it with `:set()`, including `color`, `width`, `outline` (colour or `false`) and `joints` (colour, `false` or `{ color = ..., radius = ... }`, default radius 4 pixels). Hide it with `visible = false`. |

For shape or image dimensions, give `size` as one number for both sides or `{ width, height }` as a pair. Colours accept `"#rgb"`, `"#rgba"`, `"#rrggbb"`, `"#rrggbbaa"`, `{ r, g, b, a }` or `{ r = ..., g = ..., b = ..., a = ... }` with channels from 0 to 1. Alpha is optional. Names include `white`, `black`, `gray` or `grey`, `red`, `orange`, `yellow`, `green`, `cyan`, `blue`, `purple`, `pink` and `transparent`.

## Change and find items

`item:set(props)` changes properties immediately. `item:animate(props, seconds, easing)` interpolates the anchor (`at`) and supported numeric and colour properties. Other properties change immediately. You can also pass `{ props = props, duration = seconds, easing = easing }`. Easing is `"linear"`, `"in"`, `"out"` (default) or `"in_out"`.

`item:position()` returns a live point. Call `:get()` on that point for its position now. `item:bounds()` returns the last drawn rectangle, or `nil` before drawing. `item:content()` returns the text or image, or `nil` for other items.

`h.canvas.find({ tag = "marker" })` lists matching items from your package, oldest first. Use `h.canvas.each({ tag = "marker" }, fn)` to run a function on matching items now and as more appear. Remove the returned handle to stop listening.

The green marker below starts small and grows to full size when you wake handOs and pinch. Each pinch also sends out sparks.

:::example{film="canvas-marker"}
```luau
local h = handos
h.std.setup()

h.canvas.shape({
    kind = "ellipse", at = h.point(360, 240), size = 68,
    fill = "#44d996", tags = "marker", scale = 0.3,
})

h.on(h.gesture.pinch(), function()
    for _, item in h.canvas.find({ tag = "marker" }) do
        item:set({ scale = 0.3 })
        item:animate({ scale = 1 }, 0.4, "out")
        h.canvas.burst({ at = item, color = "green" })
    end
end)
```
:::

## Draw a stroke and use its area

Create a stroke with a hand point as `from`. Call `:finish()` to stop sampling, and `:closed(tolerance)` to check if the ends are within a given distance (default 40 pixels). `:region()` returns the area inside the path once it has at least three points. Check `:closed()` yourself when you want a loop. You can pass the region to a drop target. A region can also be an item, a rectangle (`{ x = ..., y = ..., width = ..., height = ... }` or `{ x, y, width, height }`) or a circle (`{ center = point, radius = pixels }`).

:::example{film="canvas-loop"}
```luau
local h = handos
h.std.setup()
h.std.draw.setup({
    on_loop = function(stroke)
        stroke:set({ color = "yellow", glow = 8 })
    end,
})
```
:::

Hold a peace sign for half a second to enter draw mode. Pinch with your index finger, draw a loop and release. A completed loop turns yellow.

## Sparks, feedback and limits

`h.canvas.burst({ at = point })` does nothing when the point is missing. Options are `color` (white), `count` (24, maximum 300), `speed` (260 pixels per second, maximum 10,000), `life` (0.8 seconds, maximum 10), `size` (4 pixels, largest spark radius, maximum 200) and `gravity` (300 pixels per second squared downwards).

Use `h.canvas.feedback({ pinch_dot = false, hold_ring = false, hover = false, hands = false })` to switch off built-in feedback. Omitted switches keep their current setting. Set a switch to `true` to turn it back on.

Call `item:remove()` to remove it immediately or pass seconds or `{ fade = seconds }` to fade it out. Use `:exists()` to check whether the item remains registered. It becomes false as soon as you request removal, even during a fade. Built-in skeletons cannot be removed. Flow-owned items are cleaned up when the flow ends. `:persist()` is unsupported. Use `h.store` to save data you can recreate next time.

Scripts may have up to 2,000 items at a time. Text items accept up to 4,096 characters and polylines up to 4,096 points. Long strokes are thinned to stay within 4,000 samples. The renderer caps side lengths at 16,384 pixels, font size at 1,000 pixels, scale at 100 and line widths and glows at 512 pixels.

## Next

- [Picking up items](/scripting/picking-up/)
- [Hands and signals](/scripting/hands-and-signals/)
