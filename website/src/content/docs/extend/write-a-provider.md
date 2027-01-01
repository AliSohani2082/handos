---
title: Write a provider
description: Connect a program to handOs over JSON-RPC and call it from Luau.
---

Write a provider when your script needs to call a separate program. You can use any language that reads and writes JSON lines.

## Protocol

Read one JSON-RPC 2.0 request per line on stdin. Write one reply per request with an ID, followed by a newline, and flush stdout. Send logs to stderr. Replies carry the same numeric `id` and either a `result` or an `error` object with a numeric `code` and a string `message`. handOs limits messages to 32 MiB per line.

| Message | What to do |
| --- | --- |
| `initialize` | Reply within 10 seconds with an object. Include your provider's `name`, `version` and list of `methods`. The request has client name and version under `params.client`. |
| Method call | Read `params`, run the method and return its result. Replies use IDs so they can arrive out of order. |
| `$/cancel` | Read the call ID from `params.id` and stop work on that call if possible. It is a notification, so send no reply. |
| `shutdown` | Finish cleanup and exit. Also exit on stdin EOF. |

handOs asks an idle provider to shut down after 60 seconds. If it stays alive, handOs sends SIGTERM after one second and allows a further two seconds before killing it.

The script's default call timeout is 30 seconds. A positive `timeout` in the call options is clamped to 0.01–600 seconds. To handle cancellation for slow methods, keep reading stdin while calls run.

Audio and pictures in the call parameters arrive as temporary files. Audio becomes a 16-bit mono WAV described by `{path, sample_rate}`. A picture becomes a PNG described by `{path, width, height}`. Read the files during the call. handOs removes them when the call ends.

## A small Python provider

Save this as `shout.py`. The method finishes synchronously, so the loop can read the next request immediately afterwards.

```python
import json
import sys


def dispatch(method, params):
    if method == "initialize":
        return {"name": "shout", "version": "1", "methods": ["shout"]}
    if method == "shout":
        text = params.get("text")
        if not isinstance(text, str):
            raise ValueError("text must be a string")
        return {"text": text.upper()}
    if method == "shutdown":
        return {}
    raise KeyError(method)


for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue

    method = request["method"]
    reply = {"jsonrpc": "2.0", "id": request["id"]}
    try:
        reply["result"] = dispatch(method, request.get("params") or {})
    except ValueError as exc:
        reply["error"] = {"code": -32602, "message": str(exc)}
    except KeyError:
        reply["error"] = {"code": -32601, "message": "Method not found"}

    print(json.dumps(reply), flush=True)
    if method == "shutdown":
        break
```

## Try the protocol by hand

```bash
python3 shout.py <<'EOF_PY'
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"client":{"name":"handos","version":"test"}}}
{"jsonrpc":"2.0","id":2,"method":"shout","params":{"text":"hello"}}
{"jsonrpc":"2.0","method":"$/cancel","params":{"id":2}}
{"jsonrpc":"2.0","id":3,"method":"shutdown"}
EOF_PY
```

Expect three lines, with reply 2 containing `"result": {"text": "HELLO"}`.

## Connect it to handOs

Use the absolute path to your copy of the file. The command is an argument list. handOs launches it directly, so shell variables and `~` do not expand.

```yaml title="handos.yaml"
providers:
  shout:
    command: [python3, /home/you/shout.py]
```

For a provider that needs a key, add its name to `secrets:` in that provider entry. handOs looks up the value in the daemon's `HANDOS_SECRET_*` environment or in `secrets.yaml` and gives the program an environment variable under the original secret name. For example, a secret listed as `API_KEY` arrives as `API_KEY`. To form the input environment variable, handOs uppercases ASCII letters, keeps digits, and replaces other characters with underscores after the `HANDOS_SECRET_` prefix. Read the value with `os.environ`. Keep values out of logs and replies.

Run `handos apply` with a script such as this one and look for `HELLO` in the daemon log.

:::example{film="provider-shout"}
```luau
local h = handos

h.on_ready(function()
    local reply = h.provider("shout"):call("shout", { text = "hello" })
    h.log.info(reply.text)
end)
```
:::

A package needs `provider:shout` to make this call. Grant it only to packages you want to use this provider.

## Next

- [Use providers](/use/providers/)
- [Capabilities](/reference/capabilities/)
