---
title: Capabilities
description: Look up the grants and permission settings that govern script actions.
---

A capability lets a script use a particular desktop or service feature. Your own script can use every capability that `permissions:` permits. A package also needs a grant from its declared capabilities. Declarations alone give it no access.

## Capability and permission settings

The `permissions:` setting applies to everyone, including your own script. Set the corresponding key to `false` to block the whole family, including every target. A value of `true` lets the normal grant check decide.

| Capability | What it allows and which calls use it | Key under `permissions:` | Default |
| --- | --- | --- | --- |
| `input.pointer` | `h.desktop.pointer.follow`, `move`, `move_by`, `down` and `up` on the pointer, plus `h.desktop.click`, `scroll`, `insert_image` and `insert_text` with `at`. | `input_pointer` | `true` |
| `input.keyboard` | `h.desktop.key`, `key_down`, `key_up`, `type`, `insert_text` and `insert_image`. | `input_keyboard` | `true` |
| `clipboard.read` | `h.desktop.clipboard.get`, `h.desktop.insert_image` and `h.desktop.insert_text` with the paste method. | `clipboard_read` | `true` |
| `clipboard.write` | `h.desktop.clipboard.set`, `h.desktop.insert_image` and `h.desktop.insert_text` with the paste method. | `clipboard_write` | `true` |
| `screen.capture` | Read a picture of the screen with `h.desktop.screenshot`. | `screen_capture` | `true` |
| `windows.read` | Read window information with `h.desktop.windows`, `active_window` or `window_at`. | `windows_read` | `true` |
| `windows.focus` | Change the focused window with `h.desktop.focus`. | `windows_focus` | `true` |
| `audio.record` | Start a microphone recording with `h.audio.record`. | `audio_record` | `true` |
| `audio.play` | Play audio with `h.audio.play`. | `audio_play` | `true` |
| `control` | Recognised capability with no script API check in this version. | `control` | `true` |
| `net:<host>` | Send a request to the named host with `h.http.request`. | `net` | `true` |
| `provider:<name>` | Call the named provider with `h.provider(name):call`. Voice helpers that call a provider need it too. | `provider` | `true` |
| `secret:<name>` | Read the named secret with `h.secret`. | `secret` | `true` |
| `fs.read:<path>` | Load a picture outside the package root, for example from a filename in `h.canvas.image`. | `fs_read` | `true` |
| `process.spawn:<command>` | Run the named executable with `h.desktop.exec`. The grant covers arguments passed to that executable. | `process_spawn` | `false` |

For example, to switch off network requests from scripts:

```yaml title="handos.yaml"
permissions:
  net: false
```

A provider is a separate program with the access of the account running handOs. The `net` ceiling governs script HTTP requests. Control script access to a provider with the `provider` ceiling and the package's provider grants.

## Target matching

- For `net`, use the hostname without the scheme, port or path. It matches case-insensitively. `net:*.example.com` covers `api.example.com` and `a.b.example.com`. It excludes the parent `example.com`.
- For `fs.read`, use a resolved absolute file or directory path. A directory grant matches descendants by path components. `fs.read:/srv/pictures` covers `/srv/pictures/cat.png` and excludes `/srv/pictures-old/cat.png`.
- For `process.spawn`, use the executable string supplied to the API, such as `notify-send` or `/usr/bin/notify-send`. Those two strings match different grants.
- For `provider` and `secret`, use the exact name passed by the script. Provider names come from `providers:`. Secret matching uses the script name even when the lookup uses a normalised environment variable.
- A target of `*` covers the entire targeted family. Apart from this and the subdomain form for `net`, targets have no glob matching.

## When access is refused

Use `h.can("provider:stt")` to check a permission before attempting a call. It checks the ceiling and the grant. The call itself can still fail, for example if its provider is missing.

An action refused for lack of access raises `capability_denied`. If a ceiling blocks it, the error points to `permissions:` in `handos.yaml`. For a missing package grant, handOs logs and shows the first refusal for that capability and suggests a `handos grant` command. If the manifest declares a broader matching capability, such as `net:*.example.com`, the grant command requires that exact declaration.

Packages can use the canvas, register handlers, read their own package pictures and use their own persistent store without grants.

## Next

- [Use packages](/use/packages/)
- [Write a package](/extend/write-a-package/)
