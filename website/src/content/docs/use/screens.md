---
title: Screens
description: Choose where your hand controls the pointer and arrange several screens to match your desk.
---

Use `mapping.target` to point at one screen or span them all. Run `handos status` with the daemon running to see your output names and the current target.

## Choose a target

Set `mapping.target` in `handos.yaml` and run `handos apply`.

```yaml title="handos.yaml"
mapping:
  target: HDMI-A-1
```

| Value | Where you point |
| --- | --- |
| An output name, such as `HDMI-A-1` | That screen whenever it is connected. |
| `active-output` | The focused screen when handOs wakes, or the first available screen if focus is unavailable. The choice sticks while that screen stays connected and handOs stays awake. |
| `all-outputs` | All screens together. handOs uses your saved arrangement when available and the desktop's layout otherwise. |
| Omitted | `active-output` before you save an arrangement with `handos layout`, then `all-outputs`. |

On Wayland, handOs queries Hyprland for the focused output and uses the first available output when that query is unavailable. On X11, it can also use the screen under the mouse when there is no recorded focus.

If a named output becomes unavailable, handOs falls back to a connected output. `overlay.outputs` controls which screens show the overlay and can be set independently of the pointer target.

## Arrange screens as they stand on your desk

With the daemon running and at least two screens connected, open the terminal editor.

```bash
handos layout
```

The editor draws a map using each screen's reported physical size. If a screen reports no size, the editor asks for its diagonal. The screens show their numbers and sizes. Where two edges touch, arrows on the screens name their neighbours so you can check the arrangement.

| Key or action | What it does |
| --- | --- |
| Tab or Shift+Tab | Select the next or previous screen. |
| `1` to `9` | Select a screen by its number. |
| Drag with the mouse | Move a screen on the terminal map. Edges snap together when close. |
| Arrow keys | Move the selected screen by 20 mm. |
| Shift+arrow keys | Move it by 5 mm. |
| `t`, `b`, `l`, `r` | Centre the selected screen above, below, left or right of its nearest neighbour. |
| `[` or `]` | Decrease or increase the diagonal by half an inch. |
| `i` | Type the diagonal in inches, from 5 to 120. Enter confirms the size, Backspace edits it and a quit key cancels size entry. |
| Enter | Save the arrangement. Move screens apart if the editor reports an overlap. |
| `q`, `Q`, Esc or Ctrl+C | Quit the editor without saving. |

The editor saves `layout.yaml` in the handOs state directory (usually `~/.local/state/handos/`) and applies it immediately. With `mapping.target` omitted or set to `all-outputs`, move your hand between screens in the same direction as their arrangement. For example, reach up from the laptop screen to point at the monitor above it.

## Match the mouse layout too

On Hyprland, if the compositor has different screen positions, the editor prints the monitor rules that match and offers to apply them. Answer `y` to apply them until Hyprland reads its settings again. To keep them, add the printed rules to `hyprland.lua`, or to `hyprland.conf` if yours still uses that. handOs never edits Hyprland's settings.

On other desktops, use your desktop's display settings to make the physical mouse cross screens the same way. The saved handOs arrangement controls how your hand crosses screens independently of those settings.

## Next

- [Calibrate across your screens](/use/calibrate/)
- [Look up mapping and overlay settings](/reference/settings/)
