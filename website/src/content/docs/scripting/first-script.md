---
title: Your first script
description: Bind gestures to actions and try your Luau script before making it live.
---

You will write a script that hangs a note in the air at a peace sign, then add a keyboard shortcut and a gesture that needs both hands. [Install handOs](/start/install/) first. You do not need to know Luau, the small language that scripts are written in.

## Set up your editor

```bash
handos init
```

Open the directory printed by the command in your editor. It contains `init.luau` (the starter script), `handos.yaml` (settings), `types/handos.d.luau` (the API definitions), `.luaurc` (Luau settings) and `.vscode/settings.json` (VS Code settings). The command keeps files you already have.

Install the Luau Language Server extension in VS Code. In another editor, configure luau-lsp to load `types/handos.d.luau` as a definition file. The definitions give you completion for `handos` and flag mistakes such as a misspelt option.

## Hang up a note with a peace sign

Replace the contents of `init.luau` with this script. Your script replaces the starter. The call to `h.std.setup()` brings back the standard pointer and wake gesture.

:::example{film="first-note"}
```luau
local h = handos
h.std.setup()

h.on(h.gesture.pose({ is = "peace" }):hold(0.4), function(e)
    h.std.note({ text = "Time for a break", at = e.point })
end)
```
:::

The film beside a script shows what it does; the lines below it say what you see at each moment. The hands are animated, and web services, speech and language models give a prepared answer. Everything else, from recognising the gesture to drawing the note, is handOs running the script on the page.

This is most of the Luau you need:

- `local h = handos` gives the API a shorter name.
- `{ is = "peace" }` is a table of options, by name.
- `h.gesture.pose(…)` describes a gesture. `:hold(0.4)` makes a new one from it: the same pose, once it has lasted 0.4 seconds.
- `function(e) … end` is a block of code for later. `h.on` calls it when the gesture begins, and `e` says what happened. `e.point` is where the hand was.

The [standard library](/scripting/standard-library/) makes the note for you. Pinch it to carry it around, and shake your hand while you hold it to throw it away.

```bash
handos check
handos preview
```

`check` loads the script to find errors without a running daemon. It also checks types if `luau-lsp` is on your path. Look for `ok`. With the daemon running, preview the script, wake with an open palm if needed, and make a peace sign. Press Ctrl-C to reload the applied script in a fresh generation. You can also run `handos preview --stop` from another terminal.

## Send a key with a swipe

Add the swipe binding so the script looks like this. This example asks the desktop to switch windows.

:::example{film="first-swipe"}
```luau
local h = handos
h.std.setup()

h.on(h.gesture.pose({ is = "peace" }):hold(0.4), function(e)
    h.std.note({ text = "Time for a break", at = e.point })
end)

h.on(h.gesture.motion({ kind = "swipe", direction = "left" }), function()
    h.desktop.key("alt+tab")
end)
```
:::

Check and preview again. Preview runs the gestures, handlers and overlay. It prints actions such as sending a key in the terminal instead of sending them to your desktop. Sound can still play. Storage writes are announced without saving them. Calls that need a live answer, such as a screenshot, raise an error in preview. When you are ready to try the shortcut on your desktop, stop the preview and run:

```bash
handos apply
```

## Require both hands

Change the peace-sign binding to require both hands. An explicit hand on each pose makes the two peace signs part of the same trigger.

:::example{film="first-both"}
```luau
local h = handos
h.std.setup()

local g = h.gesture
local both = g.all({
    g.pose({ is = "peace", hand = h.hand.left }),
    g.pose({ is = "peace", hand = h.hand.right }),
})

h.on(both:hold(0.4), function(e)
    h.std.note({ text = "Time for a break", at = e.point })
end)

h.on(h.gesture.motion({ kind = "swipe", direction = "left" }), function()
    h.desktop.key("alt+tab")
end)
```
:::

Run `handos check` and try a preview. Then use `handos apply --watch` while editing. It applies the script and tries again when it sees file changes. Ctrl-C stops watching. To restore the previous applied version, stop the watcher and run `handos rollback`. Restore your source file separately if you want to keep editing from that version.

## Next

- [Build triggers](/scripting/triggers/)
- [Handlers and modes](/scripting/handlers-and-modes/)
