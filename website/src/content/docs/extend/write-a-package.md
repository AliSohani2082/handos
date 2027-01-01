---
title: Write a package
description: Bundle a Luau script, its modules and its assets in a Git repository.
---

Put a manifest and an entry script at the root of your Git repository so people can install the package with `handos pkg add`.

## Make a small package

Create a directory called `launch-count` with these files.

```text
launch-count/
  package.yaml
  init.luau
```

```yaml title="package.yaml"
name: launch-count
version: "1.0"
api: 1
entry: init.luau
description: Remember how many times the script has started.
capabilities: []
gestures: []
```

Save this as `init.luau`.

:::example{film="package-count"}
```luau
local h = handos

h.on_ready(function()
    local previous = h.store.get("count")
    local count = if type(previous) == "number" then previous + 1 else 1
    h.store.set("count", count)
    h.log.info("Package starts: " .. tostring(count))
end)
```
:::

`h.store` keeps up to 1 MiB of JSON-compatible data per package across starts. Each package has its own keys. Read or write it from a handler such as `h.on_ready`.

## Add a module

When the package grows, move the formatting into `modules/label.luau`.

:::example{film="package-module"}
```luau title="modules/label.luau"
return function(count: number): string
    return "Package starts: " .. tostring(count)
end
```

Replace the call to `h.log.info` inside the handler with these lines.

```luau fragment
local label = require("label") :: any
h.log.info(label(count))
```
:::

`require("label")` loads `modules/label.luau` from this package. The `:: any` is for the type checker. Without it, `handos check` reports `Unknown require` when `luau-lsp` is installed, although the script runs.

For a nested file, use a name such as `format/label`. Use a relative name without the extension. Each package loads and caches its own modules. Keep module directories within eight levels below `modules/`.

## Manifest fields

| Field | Rule |
| --- | --- |
| `name` | Required. 1–64 ASCII lowercase letters, digits or hyphens. The name `init` is reserved. |
| `version` | Required, nonblank string. Quote a version that YAML would read as a number. |
| `api` | Required, unsigned integer. Use `1` for this version of handOs. A higher number requires a newer handOs. |
| `entry` | Required, path to a `.luau` file inside the package. Use a relative path with no parent components. |
| `description` | Optional string, empty by default. |
| `capabilities` | Optional list of recognised capability strings, empty by default. |
| `gestures` | Optional list of strings, empty by default. Package gesture samples are currently unsupported. Leave the list empty. |

The manifest rejects unknown fields. Save it, the entry script and each module as UTF-8 files of at most 4 MiB inside the package. `h.config` is read-only and exposes the pointer and clutch settings that handOs passes to scripts. This version rejects per-package `config:` in `handos.yaml`.

## Handle a missing grant

Declare the capabilities you need in `package.yaml`. The user chooses which to grant. Use `h.can` for optional features and `pcall` when you also need to catch failures during the action.

:::example{film="package-grant"}
```luau
local h = handos

h.on_ready(function()
    if not h.can("clipboard.read") then
        h.log.info("Clipboard access is off")
        return
    end

    local ok = pcall(function()
        h.desktop.clipboard.get()
    end)
    if not ok then
        h.log.info("Could not read the clipboard")
    end
end)
```
:::

Ask for `clipboard.read` in the manifest if you use this example. The main package example requires no grants.

## Include a picture

Commit a picture such as `assets/help.png`. Set `image = "assets/help.png"` in the options you pass to `h.canvas.image`. Relative paths resolve from your package root. Reading a picture inside the root needs no filesystem grant. A picture outside it needs `fs.read` for the resolved path.

## Try it locally and publish

From inside `launch-count`, commit the files first. The installer takes a Git checkout, so commit edits before each update.

```bash
git init
git add package.yaml init.luau
git commit -m "Add launch-count package"
handos pkg add .
handos check
handos apply
```

If you added the optional module, include `modules/label.luau` in your commit too. The daemon log shows the count when the package starts. To load another commit, run `handos pkg update launch-count` and `handos apply`.

Create a Git repository on your hosting service and push your branch to it. Give users the repository URL and the exact capabilities they need. Share a full commit ID if you want them to install the version you tested.

## Next

- [Use packages](/use/packages/)
- [Capabilities](/reference/capabilities/)
