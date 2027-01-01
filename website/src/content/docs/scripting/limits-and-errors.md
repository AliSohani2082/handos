---
title: Limits and errors
description: Read API errors and understand the limits and cleanup of a running script.
---

Use `handos check` for load errors and `handos logs` for errors after the script starts. If an apply fails to load, handOs keeps the running generation.

## API error codes

An API error raises a table with `code`, `message` and, when available, `where`. You can catch API errors with Luau's `pcall`. Syntax errors, ordinary Luau exceptions and runtime budget errors can have other forms.

| Code | What happened |
| --- | --- |
| `capability_denied` | The script lacks the capability for the operation. |
| `timeout` | An operation did not complete before its deadline. |
| `provider_error` | A provider failed to complete the request. |
| `http_error` | An HTTP request failed. |
| `invalid_argument` | An argument, option or value is invalid. Check spelling and supported ranges. |
| `load_phase` | The call needs a running script. Move it into a handler, flow, timer or `h.on_ready`. |
| `asleep` | An operation that needs an active desktop ran while handOs was asleep, paused or calibrating. |
| `unsupported` | The operation is unavailable in this environment or run mode. |

The top level declares things such as bindings, modes and overlay items. Put actions such as sound playback, keyboard input, network calls and storage writes in callbacks. Calls that wait also need a callback that supports waiting.

## Runtime limits

A turn is the code that runs before a handler returns or waits. By default, handOs counts turns over 2 ms of CPU time in `handos inspect` and interrupts turns over 50 ms. Load has a separate 500 ms budget. The default Luau memory limit is 64 MiB for the whole generation. See [settings](/reference/settings/) for configurable limits.

| Resource | Limit |
| --- | --- |
| Canvas items | 2,000 |
| Canvas text and polylines | 4,096 characters per text item and 4,096 points per polyline |
| A flow with parallel concurrency | 16 live processes per flow |
| Spawning a function | Refused when 1,000 tasks are already waiting in the generation |
| Repeating timer interval | At least 0.005 seconds |
| Timer count | Subject to available resources, with no separate count cap |
| Trigger size | At most 128 parts, counting each gesture and each `all`, `any`, `none` and `seq` |
| Signal size | At most 256 parts. A part used twice counts twice. |
| Script or module file | At most 4 MiB |
| Module directory traversal | At most 8 levels |
| Data converted from Luau tables | At most 64 levels |
| Desktop typing | At most 100,000 bytes |
| HTTP request body | At most 16 MiB |
| Package storage | 1 MiB per package |

If handOs cannot recover from memory exhaustion, it tries to reload the script in a fresh generation. A repeat within 60 seconds stops the scripts. Fix the cause and run `handos apply` again. A binding that fails three times in ten seconds is disabled.

## What survives a reload

Each apply creates a generation. Its Luau globals, local state, bindings and timers are fresh. The old generation's processes end and run their cleanups, with a shared cleanup budget of 200 ms. handOs cancels outstanding requests and recordings, silences the old script's audio, releases held inputs and removes its owned items. Desktop actions already completed, such as a key press, have already taken effect.

Persistent storage survives applying a script. Sleep state survives too. The base mode stays if the new script still defines it, otherwise handOs uses `"default"`. Pushed modes are cleared. Rollback restores a saved script version and runs it in a fresh generation. The [debugging tools](/scripting/debugging/) show what is active now.

## Sandbox

Use standard Luau libraries such as `math`, `string`, `table` and `utf8`. Scripts have no general-purpose file I/O, shell, dynamic code loader or unrestricted module loader. Use the handOs APIs for permitted desktop, network, program and storage access. `require` loads modules from the script bundle or the standard library. The sandbox exposes restricted Luau libraries, including only safe parts of `os` and `debug`.

## Next

- [Debug a script](/scripting/debugging/)
- [API reference](/reference/api/)
