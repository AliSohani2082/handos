---
title: Handlers and modes
description: Run code at each stage of a gesture and choose which bindings are active.
---

Use `h.on` to bind a trigger to a handler. Pass one function to run at the start of a gesture or when an instant gesture fires. Pass a table of functions to choose what happens at each phase.

## Gesture phases

| Phase | When it runs |
| --- | --- |
| `began` | A sustained gesture becomes active. |
| `changed` | It stays active. The handler runs at most once per camera frame and skips updates while the previous call is waiting. |
| `ended` | The gesture finishes normally. |
| `cancelled` | It is interrupted, for example when a hand disappears or another binding takes over. Clean up work started in `began` here too. |
| `fired` | An instant gesture completes. Use it for taps, double taps, swipes, shakes and crossings. |

Pinches, poses and other sustained triggers have the first four phases. A hold delays the start of its sustained trigger.

Each handler receives an event table.

| Fields | Meaning |
| --- | --- |
| `phase` | The phase that called the handler. |
| `hand` | The hand that did the gesture, or `nil` for gestures that name no hand. |
| `point`, `origin` | The position now and the position where it started. |
| `score` | Recognition score from 0 to 1. |
| `t`, `duration` | Time on the `h.time()` clock and seconds since the start. |
| `direction` | Swipe direction, when available. |
| `finger`, `along`, `speed`, `side` | Crossing details. `along` runs from 0 to 1 along the line, `speed` is in palm widths per second and `side` is 1 or -1. |

Save the handle returned by `h.on` if you want to unregister the binding later. Call `handle:remove()` or `handle:cancel()`.

API calls marked “Waits” pause the calling handler while the rest of handOs keeps running. Use them inside a handler, flow, timer callback or `h.on_ready` callback. Top-level code, cleanup callbacks and callbacks that need to answer immediately cannot wait. If a binding fails three times in ten seconds, handOs disables it. Check `handos logs` for the cause.

## Start work on load or on a timer

Use `h.on_ready(fn)` to run a callback when the generation starts. Use `h.after(seconds, fn)` for a one-off timer and `h.every(seconds, fn)` for a repeating timer. A repeating interval is at least 0.005 seconds. A tick is skipped if its previous callback is still waiting. Remove a timer with its handle.

Use `h.notify(text)` to show a message. Set `{ level = "warn" }` or `{ level = "error" }` as the second argument when needed. The default level is `"info"`.

## Group bindings into modes

Define a mode at the top level, and assign a binding to it with the third argument of `h.on`.

:::example{film="modes-reading"}
```luau
local h = handos
local g = h.gesture

h.std.setup()
h.mode.define("reading", { badge = "Reading" })

h.on(g.pose({ is = "peace" }):hold(0.5), function()
    if h.mode.current() == "reading" then
        h.mode.set("default")
    else
        h.mode.set("reading")
    end
end, { mode = "any" })

h.on(g.motion({ kind = "swipe", direction = "down" }), function()
    h.desktop.key("pagedown")
end, { mode = "reading" })
```
:::

`h.mode.set(name)` replaces the base mode. The bindings of the mode it replaces are off until you set that mode again. In this example they include the standard pointer, which belongs to `"default"`: while you read, your hand neither points nor clicks.

`h.mode.push(name)` puts a mode above the base and returns a handle. The modes below it stay live, so the pointer keeps working. When two bindings want the same hand, the one in the pushed mode wins. Call `:pop()` on that handle to remove it. With `exclusive = true`, a mode hides bindings in the modes below it. A mode can set its badge text and use `on_enter` and `on_exit` callbacks for changes to the topmost mode.

Without an explicit mode, a binding belongs to `"default"`. Use `"any"` to make it available across modes while awake. `"any"` is reserved for binding options. `"sleep"` has its own bindings, such as the standard wake gesture. Use `h.mode.sleep()` to sleep and `h.mode.wake()` to resume the previous mode.

## Next

- [Flows](/scripting/flows/)
- [Debug a script](/scripting/debugging/)
