---
title: Use packages
description: Install scripts from Git and choose what they can do on your desktop.
---

A package is a script bundle from a Git repository. Review its source and requested capabilities before you load it.

## Install and update

```bash
handos pkg add https://example.com/you/voice-notes.git
handos pkg list
handos apply
```

Replace the example URL with the repository you want. You can also use an SSH Git URL or an existing local Git repository. The name in `package.yaml` is the name you use in subsequent commands.

Append `@REV` to the source to select a revision. For example, `handos pkg add https://example.com/you/voice-notes.git@v1.0` selects the `v1.0` tag. A full commit ID pins the source to that commit. A branch or a movable tag can resolve to a different commit next time you update. The installed commit stays in place until you update.

```bash
handos pkg update voice-notes
handos apply
```

Omit the name to update all packages. Read the changes before applying an update. New capability requests require a grant, and grants for capabilities the package stops declaring are dropped. Existing grants still apply to capabilities it continues to declare.

## Allow an action

A new package starts with an empty grant list. Its scripts first run when handOs loads the package. Once loaded, it can still register handlers, react to gestures, use the canvas, read its own assets and keep data in its own store. To record audio or call a provider, it needs the corresponding grants.

```bash
handos grant voice-notes audio.record
handos grant voice-notes provider:stt
handos apply
```

Use the exact capability string declared in the manifest. A grant can only take effect if the matching setting under `permissions:` permits it.

```bash
handos revoke voice-notes provider:stt
handos apply
```

Check what each capability lets the package access and where that data could go. A combination such as `audio.record` and `net:*` lets the package record audio and send it to any host. Review the code for the commit you install, including its modules. Prefer a specific host or provider over an unrestricted grant when the package offers that choice.

## Configure or disable a package

The installer writes an entry under `packages:` in `handos.yaml`. The entries run in file order before your own script.

```yaml title="handos.yaml"
packages:
  voice-notes:
    source: https://example.com/you/voice-notes.git
    allow: [audio.record]
    enabled: false
```

| Key | Meaning |
| --- | --- |
| `source` | Git URL or local repository path. Required. |
| `rev` | Revision to resolve when installing or updating. Omit it to follow the repository's default revision. |
| `allow` | Granted capabilities. Defaults to an empty list. |
| `enabled` | Whether to load the package. Defaults to `true`. |

Set `enabled: false` and apply to leave the package installed without loading it. This version rejects a per-package `config:` key.

To remove the package instead, run `handos pkg remove voice-notes` and then `handos apply`.

## Next

- [Capabilities](/reference/capabilities/)
- [Use providers](/use/providers/)
- [Write a package](/extend/write-a-package/)
