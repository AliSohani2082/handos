---
title: Standard library
description: Configure the built-in gestures and widgets, or copy a module to tailor its behaviour.
---

Call `h.std.setup()` at the top of your script to install the familiar pointer, wake and sleep gestures, and item interactions. Turn on drawing or choose options for each part.

:::example{film="std-setup"}
```luau
local h = handos

h.std.setup({
    pointer = { hand = "left", scroll_gain = 0.8 },
    clutch = { auto_sleep = 60 },
    items = true,
    draw = true,
})
```
:::

Each of `pointer`, `clutch`, `items` and `draw` takes `true` for defaults, `false` to skip the part, or a table of options. All are on by default except `draw`. You can also call the individual setup functions, such as `h.std.pointer.setup(opts)`.

## Pointer

Quickly pinch thumb and index finger to click. Hold the pinch and move to drag. Use thumb and middle finger for a right click or to scroll.

| Option | Default and use |
| --- | --- |
| `hand` | `h.config.pointer.hand` or `"right"`. Choose `"left"` or `"right"`. |
| `scroll_gain` | `h.config.pointer.scroll_gain` or 1. Pixels scrolled per pixel of hand movement. |
| `right_click` | `true`. Enables the middle-finger right click. |
| `scroll` | `true`. Enables scrolling with a held middle-finger pinch and movement. |
| `back` | `false`. Set to `true` to use the pointer with the back of your hand towards the camera too. |
| `mode` | `"default"`. Sets the mode for the pointer bindings. |

## Clutch

The clutch switches hand control between awake and asleep.

| Option | Default and use |
| --- | --- |
| `wake` | `true` unless `h.config.clutch.wake` is `"hotkey"`. Hold an open palm still towards the camera for half a second with your fingers pointing up. |
| `sleep` | `true`. Hold a fist for one second to sleep. |
| `auto_sleep` | 30 seconds with no hands visible. Set `false` to disable. |

## Items

| Option | Default and use |
| --- | --- |
| `tag` | `"grabbable"`. Makes items with this tag available to pinch and move. |
| `insert` | `true`. Two quick pinches type the text or paste the picture at the item's position. |
| `discard` | `true`. Shake while holding an item to remove it. |

For a single item, call `h.std.items.adopt(item, opts)`. It accepts the options of `h.interact.grab` and turns on detaching from the anchor by default. Set `insert = false` to disable double-pinch insertion for that item. Call `h.std.items.insert(item)` to insert directly from a handler. Insertion needs desktop input capabilities, and pictures also need clipboard access.

## Drawing

Hold a peace sign for half a second to toggle draw mode. Pinch with thumb and index finger to start a stroke, then open them to finish. Shake a hand in draw mode to clear strokes.

| Option | Default and use |
| --- | --- |
| `hand` | `h.hand.any`. Selects which hand can draw. |
| `color` | `"#5cc7ff"`. Sets the stroke colour. |
| `width` | 5 pixels. Sets the line width. |
| `glow` | 12 pixels. Sets how far the glow reaches. |
| `closed` | 40 pixels. Sets how close the ends must be to count as a loop, in pixels. |
| `on_stroke` | Optional function receiving a finished stroke that `on_loop` did not take. |
| `on_loop` | Optional function receiving a closed stroke and the region inside it. |

## Widgets and helpers

Widgets return an item you can move or remove. The spinner, ring and waveform return groups. The note returns a text item. Use them directly as `h.std.spinner(opts)`, and likewise for the others, or through `h.std.widgets`. All accept `at` (anchor), `offset` (default `{ 0, 0 }`), `z` (stacking order) and `tags`.

| Widget | Options and defaults |
| --- | --- |
| `spinner` | Rotating progress indicator. `size` 48 pixels across, `width` 5 pixels, `color` `"#5cc7ff"`, `z` 1, no tags. |
| `ring` | Progress ring. `value` starts at 0 and fills at 1, `size` 64 pixels across, `width` 6 pixels, `color` `"#5cc7ff"`, `z` 1, no tags. |
| `waveform` | Moving bars. `level` is a number or signal from 0 to 1 and starts at 0 by default. `bars` 11, `size` `{ 130, 64 }` pixels, `color` `"#5cc7ff"`, `z` 1, no tags. |
| `note` | Paper note. `text` defaults to empty, font `size` to 24 pixels and `max_width` to 360 pixels. `color` sets the near-black text and `background` sets the pale yellow paper. `z` 0, tags `{ "grabbable" }`. |

`h.std.voice` provides `record`, `transcribe` and `dictate`. `h.std.music` converts note names and MIDI numbers and builds scales. See [Sound and voice](/scripting/sound-and-voice/).

Use `h.std.options(call, given, defaults)` in your own modules to fill in defaults and catch unknown keys. `nil` and `true` mean use the defaults. Use a default value of `false` for an option that can be absent, since a `nil` table entry is missing.

## Copy and change a module

From the directory containing your entry script, create `modules/` and copy the built-in pointer code into it.

```bash
mkdir -p modules
handos api --std pointer > modules/my_pointer.luau
```

Load it by its name inside `modules/`, without the extension. Turn off the built-in pointer in setup so only your copy installs pointer bindings.

:::example{film="std-copy"}
```luau fragment
local h = handos
local pointer = require("my_pointer") :: any

h.std.setup({ pointer = false })
pointer.setup()
```
:::

The `:: any` is for the type checker. Without it, `handos check` reports `Unknown require` when `luau-lsp` is installed, although the script runs.

For example, edit `HOLD` in `modules/my_pointer.luau` to change the hold threshold in seconds. With an `init.luau` entry script in this directory, run `handos check .` before applying.

## Next

- [Picking up items](/scripting/picking-up/)
- [Canvas](/scripting/canvas/)
- [Write a package](/extend/write-a-package/)
