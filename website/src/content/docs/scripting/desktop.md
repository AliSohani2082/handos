---
title: Controlling the desktop
description: Move the pointer, send keys, insert content and read information about your desktop.
---

Use `h.desktop` in a gesture handler to click, scroll, send a keyboard shortcut or put content into an application. Desktop calls that wait can also run in a flow. Check the [capabilities](/reference/capabilities/) your package needs before you use them.

## Move and click

| Call | What it does |
| --- | --- |
| `pointer.position` | Live point at the pointer. Call `:get()` to read its coordinates. |
| `pointer.follow(point, opts)` | Follows a point every frame. Pass `{ mode = "..." }` to choose a mode (default `"default"`). Remove the returned handle to stop following. |
| `pointer.move(point)` | Moves once to the point. Raises if the point has no position now. |
| `pointer.move_by(dx, dy)` | Moves once by the given pixels, right and down. |
| `pointer.down(button)`, `pointer.up(button)` | Hold and release a mouse button. |
| `click(button, opts)` | Clicks at the pointer by default. Give `opts.at` to move there first, and `opts.count` for one to three clicks (default one). |
| `scroll(dx, dy)` | Scrolls the content under the pointer by the given pixels, like moving it by touch. Use `scroll(0, 0)` to end the scroll and let the page glide where supported. |

These calls are under `h.desktop` and use `input.pointer`. Buttons are `"left"` (default), `"right"` and `"middle"`. A point can be a pair of screen coordinates, a hand landmark or a canvas item.

## Send keys

Use `h.desktop.key("ctrl+shift+t")` for a chord. Separate names with `+`. Names ignore case and spaces around each name. handOs presses them in the order written, so write modifiers first. A chord releases newly pressed keys in reverse order. Use `h.desktop.key_down(name)` and `h.desktop.key_up(name)` to hold and release one key. All three calls need `input.keyboard`.

Wake handOs, then swipe left with your left hand to switch windows using the desktop's Alt+Tab shortcut.

:::example{film="desktop-swipe"}
```luau
local h = handos
h.std.setup()

h.on(h.gesture.motion({ hand = h.hand.left, kind = "swipe", direction = "left" }), function()
    h.desktop.key("alt+tab")
end)
```
:::

| Keys | Accepted names |
| --- | --- |
| Letters and numbers | `a` through `z`, `0` through `9` |
| Modifiers | `ctrl` or `control`, `shift`, `alt`, `altgr`, `super` or `meta` |
| Editing and navigation | `esc` or `escape`, `enter` or `return`, `backspace`, `tab`, `space`, `capslock`, `home`, `end`, `left`, `right`, `up`, `down`, `pageup`, `pagedown`, `insert`, `delete`, `menu` |
| Punctuation | `-` or `minus`, `=` or `equal`, `[`, `]`, `;` or `semicolon`, `'` or `apostrophe`, a backtick or `grave`, a backslash or `backslash`, `,` or `comma`, `.` or `period`, `/` or `slash` |
| Function keys | `f1` through `f12`, `print` |
| Media and brightness | `mute`, `volumedown`, `volumeup`, `next`, `playpause`, `previous`, `brightnessdown`, `brightnessup` |

For punctuation that requires Shift on a US keyboard, spell the chord with the base key, for example `shift+equal` for plus. To enter literal text, use `type`.

## Type, paste and use the clipboard

| Call | What it does |
| --- | --- |
| `type(text)` | Types into the focused application. Needs `input.keyboard`. |
| `insert_text(text, opts)` | Types by default (`method = "type"`). With `method = "paste"`, goes through the clipboard and sends the paste shortcut. Needs `input.keyboard`, plus `clipboard.read` and `clipboard.write` for paste. Give `at` to click first (also needs `input.pointer`). |
| `insert_image(image, opts)` | Pastes an image value. Give `at` to click first or omit it to use the current focus. Needs `input.keyboard`, `input.pointer`, `clipboard.read` and `clipboard.write`. |
| `clipboard.get()` | Returns a string, an image or `nil`. Needs `clipboard.read`. |
| `clipboard.set(value)` | Puts text or an image on the clipboard. Needs `clipboard.write`. |

These calls wait for a result. Text input accepts up to 100,000 bytes per call. A paste goes through the clipboard, which then gets back what was on it before. If no application takes the pasted content within a second, that content stays on the clipboard. handOs uses Ctrl+V, or Ctrl+Shift+V when it recognises a terminal.

## Read windows, screens and command output

- `windows()` lists windows, `active_window()` returns the focused window or `nil`, and `window_at(point)` returns a window at a point or `nil`. These calls wait and need `windows.read`. A window has `id`, `title`, `app`, `output`, `focused` and, where available, a rectangle in `x`, `y`, `width` and `height`.
- `focus(window)` takes a window table or its ID and waits for the focus request. Needs `windows.focus`.
- `outputs()` returns the known screens immediately. Each has a connector `name`, a `primary` flag and a rectangle in `x`, `y`, `width` and `height`.
- `screenshot(opts)` waits for an image with `width` and `height`. Omit options for the primary output, use `output` to name another, or pass a `region` to capture part of the output under its centre. A region takes precedence over an output name. Needs `screen.capture`. You can display the result with `h.canvas.image`.
- `exec(cmd, args, opts)` runs a program directly without a shell and waits for `code`, `stdout` and `stderr`. Pass arguments as a list of strings. `opts.timeout` is in seconds (default 30, maximum 600). Needs `process.spawn:<cmd>`.

## Check your backend

`h.backend.supports(name)` checks the display's features. Package permissions still apply.

| Feature | What varies |
| --- | --- |
| `"overlay"`, `"pointer.absolute"` | On a supported Wayland or X11 connection, handOs can draw the overlay and place the pointer. Wayland needs layer shell and the version 2 virtual pointer protocol. |
| `"keyboard.unicode"` | Wayland needs virtual keyboard support and a seat. X11 needs room in its keymap for typing Unicode. |
| `"clipboard"` | Wayland needs an active data-control device (`ext-data-control` or `wlr-data-control`). X11 supplies clipboard access. |
| `"capture.region"` | Wayland needs `wlr-screencopy` and shared memory support. X11 supplies region capture. |
| `"windows.geometry"` | Wayland uses Hyprland or Sway's window interface for positions. A compositor with the foreign-toplevel protocol can list windows without their positions. X11 needs an EWMH window manager for geometry support. |
| `"windows.focus"` | Wayland uses Hyprland, Sway or foreign-toplevel with a seat. X11 reports support with an EWMH window manager. |

## Sleep, release and preview

While asleep, paused or calibrating, pointer following stops moving the pointer. Pointer moves, buttons, clicks, scroll and keys are ignored. Waiting typing and insertion calls report an asleep error. Clipboard, window and capture operations are outside this input restriction.

handOs releases the keys and buttons it holds when the owning flow ends, or when the handler that pressed them fails. It also releases held input on sleep, pause, reload, tracker loss and normal shutdown. When holding a key or button in a handler, pair the press with a release for the end of the gesture.

A preview describes pointer, keyboard, insertion, clipboard writes and focus actions without sending them to the desktop. Clipboard reads, window queries, screenshots and `exec` raise an unsupported error in preview. `outputs()` still returns the screens known to handOs.

## Next

- [Capabilities](/reference/capabilities/)
- [Picking up items](/scripting/picking-up/)
