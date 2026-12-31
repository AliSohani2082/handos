---
title: Sound and voice
description: Play notes, record audio and turn speech into text in a flow.
---

Play a short sound to acknowledge a gesture, or record speech in a flow and send the clip to a transcription provider.

## Play a note

Call `h.audio.play` from a handler or flow. It needs `audio.play` and a working sound output. Preview can play sound. Playback is silent if `audio.sound` is disabled in `handos.yaml`.

:::example{film="sound-note"}
```luau
local h = handos
local g = h.gesture
h.std.setup()

h.on(g.pose({ is = "thumb_up" }):hold(0.5), function()
    h.audio.play({ note = "E♭5", voice = "bell", gain = 0.4 })
end)
```
:::

| Option | Use |
| --- | --- |
| `note` | A note name such as `"C4"` or `"F#4"`, or a MIDI number such as `60` for middle C. |
| `pitch` | A frequency in Hz in place of `note`. The synthesiser clamps frequencies to at least 20 Hz and at most 8,000 Hz, with a lower ceiling at low output sample rates. |
| `voice` | `"string"` for a plucked string (default), `"bell"` or `"sine"`. |
| `gain` | Level from 0 to 1. Defaults to 0.7 for a note or 1 for a clip. |
| `pan` | Stereo position from −1 (left) to 1 (right). Defaults to 0 (centre). |
| `decay` | Fade time in seconds. Defaults to 2.5. Non-negative values are clamped to 0.05–20 seconds. |
| `bright` | Tone from 0 (dull) to 1 (bright). Defaults to 0.5. |
| `clip` | An `Audio` from recording. Supply only `gain` alongside it. |

## Record and play back

`h.audio.record({ max = 3 })` opens the default microphone and starts recording immediately. It needs `audio.record` and an applied script. The default maximum is 15 seconds. The API clamps non-negative limits to 0.1–3,600 seconds. The `audio.max_seconds` setting can lower that limit and defaults to 60 seconds. Use `sample_rate` to change the default of 16,000 samples per second, within 8,000–48,000.

A recording exposes the live signals `rec.level` (0–1) and `rec.elapsed` (seconds). Wait for `rec.done` in a flow, then call `rec:stop()` to collect the clip once. You can also call `stop` early, or call `rec:cancel()` to discard it. An `Audio` clip exposes `duration` in seconds and `sample_rate`.

:::example{film="sound-record"}
```luau
local h = handos
local g = h.gesture
h.std.setup()

h.flow("listen back", { trigger = g.pose({ is = "thumb_up" }):hold(0.5) }, function(p)
    local rec = h.audio.record({ max = 3 })
    h.std.waveform({ at = h.point.output(0.5, 0.25), level = rec.level })
    p:wait(rec.done)
    h.audio.play({ clip = rec:stop() })
end)
```
:::

## Turn speech into text

Configure a provider with a `transcribe` method and give the package `provider:stt`, or the capability for the provider name you choose. Recording also requires `audio.record`. Apply the script to use the microphone and the provider.

- `h.std.voice.record(p, opts)` returns a clip after a stop gesture or the time limit. Set `stop` to one trigger or a list, `max` to a limit in seconds (default 15), and `at` to an optional point for a level display.
- `h.std.voice.transcribe(audio, opts)` sends the clip to the provider and returns the reply's `text`. Set `provider` to choose a name (default `"stt"`) and `language` to pass a language hint. By default the provider decides the language.
- `h.std.voice.dictate(p, opts)` records and transcribes in one call. If you give `at`, it shows a waveform during recording and a spinner during transcription.

## Choose notes for a canvas string

`h.std.music.number("E♭5")` gives 75, and `h.std.music.name(75)` gives `"E♭5"`. Use `h.std.music.scale(root, kind, low, high)` for a list of MIDI numbers in an inclusive range. The kinds are `major`, `minor`, `major_pentatonic`, `minor_pentatonic` and `chromatic`.

Use `h.canvas.string` for the visible string and `h.gesture.cross` to detect a fingertip crossing it. Call `string:pluck(e.along)` to animate the vibration and `h.audio.play` to sound the note. The air strings example measures each string and chooses a lower note for a longer string.

## Next

- [Try the examples](/start/examples/)
- [Set up providers](/use/providers/)
- [Flows](/scripting/flows/)
