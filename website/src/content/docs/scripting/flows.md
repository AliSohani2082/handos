---
title: Flows
description: Use flows to wait for gestures and manage work that lasts beyond one event.
---

Use a flow when an interaction takes several steps. A flow describes the steps, and each run is a process with its own lifetime. While a process waits, handOs can keep handling other gestures.

## Start with a gesture

This flow starts when you hold a thumbs-up. Try it while handOs is awake.

:::example{film="flow-confirm"}
```luau
local h = handos
local g = h.gesture
h.std.setup()

h.flow("confirm", {
    trigger = g.pose({ is = "thumb_up" }):hold(0.5),
}, function(p)
    p:state("waiting for confirmation")
    h.log.info("Pinch with your left hand to confirm")
    local event = p:wait(g.pinch({ hand = h.hand.left }), { timeout = 5 })
    if event then
        h.log.info("Confirmed")
    end
end)
```
:::

## Let the user back out

Add a choice between pinching and showing a peace sign. Use a process-owned prompt so it disappears on confirmation, cancellation or timeout. This version claims the left index pinch while it waits.

:::example{film="flow-cancel"}
```luau
local h = handos
local g = h.gesture
h.std.setup()

local left = h.hand.left
h.flow("confirm", {
    trigger = g.pose({ hand = left, is = "thumb_up" }):hold(0.5),
    timeout = 10,
}, function(p)
    p:claim("pinch:left:index")
    p:state("waiting for confirmation")
    h.canvas.text({
        text = "Left pinch to confirm, peace sign to cancel",
        at = h.point.output(0.5, 0.3),
    })

    local choice = p:wait_any({
        g.pinch({ hand = left }),
        g.pose({ hand = left, is = "peace" }),
        timeout = 5,
    })
    if choice == 1 then
        h.log.info("Confirmed")
    end
end)
```
:::

## Choose how a flow starts

Pass options as in the examples, or use `h.flow(name, fn)` for a flow you only start from code. Save the returned flow and call `flow:start(value)` from a handler, timer or another flow. The callback receives the process and your value as its second argument. With a trigger it receives the gesture event instead. The process starts after the current turn. If concurrency prevents a start, `start` returns `nil`.

| Option | What it does |
| --- | --- |
| `trigger` | Starts a process when the trigger begins or fires. Leave it out for manual starts. |
| `mode` | Chooses where the trigger is live. Defaults to `"default"`. |
| `concurrency` | `"single"` ignores new starts while a process runs and is the default. `"restart"` cancels the previous process. `"parallel"` allows up to 16 live processes for this flow. |
| `timeout` | Cancels the whole process after this many seconds. By default there is no process deadline. |
| `on_sleep` | `"cancel"` ends the process when handOs sleeps and is the default. `"keep"` lets it continue. Desktop input still requires handOs to be awake. |

`flow:remove()` and its alias `flow:cancel()` remove the trigger. Active processes continue, and you can still call `flow:start(value)`.

## Work inside a process

| Method | What it does |
| --- | --- |
| `p:wait(x, opts)` | Waits for one trigger, a number of seconds or an awaitable such as `rec.done`. Returns the event or resolved value. |
| `p:wait_any(list)` | Waits for the first entry to finish. Returns its position starting at 1, then its event or value. Put `timeout` and `phase` in the same table as the entries. |
| `p:sleep(seconds)` | Pauses this task for the given time. |
| `p:spawn(fn)` | Starts a child task in the same process. Wait for it with `task:join()` to get its result, or include it in a wait. |
| `p:claim(...)` | Reserves resources such as `"hand:left"`, `"pinch:right:index"`, `"pointer"` or `"keyboard"`. Pass names or a list of names. Name a definite hand in hand and pinch claims. |
| `p:push_mode(name)` | Pushes a defined mode for this process. Call `:pop()` on the returned handle to end it sooner. |
| `p:state(label)` | Shows the current step in `handos inspect`. The process also exposes its number as `p.process` and the flow name as `p.name`. |
| `p:detach(item)` | Lets an item owned by the process outlive it. The item's children and grab behaviour go with it. |
| `p:on_cleanup(fn)` | Registers a function to call at the end. Functions run in reverse registration order and cannot wait. |
| `p:cancel()` | Ends this run. Keep the process handle if another handler needs to cancel it. |
| `p:alive()` | Reports whether the process is still running. |

Waits and sleeps belong inside the process or its child tasks. A wait's `timeout` returns `nil, "timeout"` so you can handle it. For gestures the default phase is the beginning or an instant event. You can also wait for `"changed"`, `"ended"` or `"cancelled"`. An `"ended"` wait also accepts cancellation. If a gesture might already be over, wait for `g.none({ trigger })` to continue as soon as it is inactive.

## What ends with the process

Returning from the flow function ends the process, even if a child task is still running. Cancellation, an error, a process timeout and replacing the script also end it. handOs stops its tasks, waits and recordings, then runs the registered cleanups. It removes its bindings, timers, watches, interactions and owned canvas items, and releases claims, pushed modes and held inputs. Detach items you want to keep. A sound can finish playing after a normal return. Cancellation or failure stops the process's playback.

## Next

- [Sound and voice](/scripting/sound-and-voice/)
- [Handlers and modes](/scripting/handlers-and-modes/)
