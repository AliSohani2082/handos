---
title: Services
description: Call providers, make HTTP requests, and work with JSON, stored values, secrets and configuration.
---

Use a provider for a configured tool such as transcription, or make an HTTP request to a web address. Use the store for small values your package should remember between restarts.

## Call a provider

`h.provider("stt")` gives you a handle for the provider named `stt` in `handos.yaml`. Call `provider:call(method, params, opts)` in a handler or flow. The provider defines the methods, parameter names and reply fields. Pass a JSON-compatible value for `params`, which can also contain recordings and pictures. The call waits and returns the provider's reply. It needs `provider:<name>` and an applied script. `provider:stream` raises `unsupported`.

Provider replies are limited to 32 MiB per protocol line. A new provider process has 10 seconds to initialise. A provider can raise `provider_error` if it fails or rejects the method. A deadline raises `timeout`. See [Providers](/use/providers/) for configuration.

## Request a web address

:::example{film="http-request"}
```luau
local h = handos
h.std.setup()

h.on_ready(function()
    local ok, response = pcall(function()
        return h.http.request({ url = "https://example.com/", timeout = 5 })
    end)
    if ok then
        h.log.info("HTTP status", response.status)
    else
        h.log.warn("Request failed", response)
    end
end)
```
:::

Apply this script with the `net:example.com` capability to make the request. HTTP and provider calls suspend the current task while they wait. Both default to 30 seconds. Set `timeout` in seconds to change it, within 0.01–600 seconds. There are up to four concurrent service jobs and time in the queue counts towards the deadline.

| HTTP option | Use |
| --- | --- |
| `url` | A full HTTP or HTTPS address. The lower-case host determines the `net:<host>` capability. |
| `method` | The method, such as `"GET"` (default) or `"POST"`. |
| `headers` | A table mapping header names to strings or numbers. |
| `body` | A string up to 16 MiB. For JSON, encode it yourself and set the content type. |
| `timeout` | Overall deadline in seconds. DNS lookup and opening a connection also have 2-second limits. |

The response has `status`, lower-case `headers` and a `body` string up to 16 MiB. Check the status yourself, including for 4xx and 5xx. handOs follows at most five redirects, within the same scheme, host and port or through an HTTP-to-HTTPS upgrade on the same host. A redirect that stays unfollowed returns its 3xx status. Transport failures, including DNS and connection setup failures, raise `http_error`. An overall deadline raises `timeout`.

## Encode JSON and store values

`h.json.encode(value)` makes a JSON string. `h.json.decode(text)` reads one. Use strings, booleans, finite numbers and tables with string keys or consecutive integer indexes starting at 1. Functions, points and cyclic tables raise errors. Encoding also rejects mixed list and object keys and values nested more than 64 levels deep. An empty table encodes as an object. A decoded object field whose value is JSON null becomes `nil`. A null in an array becomes `h.json.null`.

`h.store.get(key)` returns a stored value or `nil`. Use `h.store.set(key, value)` from a handler or flow to save a JSON-compatible value. Set it to `nil` or call `h.store.delete(key)` to remove it. Each package has its own persistent store, limited to 1 MiB. A write that would exceed the limit raises an error and leaves the store as it was. Preview announces writes without saving them.

## Read secrets and settings

`h.secret(name)` needs `secret:<name>`. It returns a string or `nil` if the secret is missing. handOs checks `HANDOS_SECRET_<NAME>` in the daemon's environment first, then the entry in `secrets.yaml`. For the environment variable, uppercase ASCII letters in the name and replace characters other than ASCII letters or digits with underscores. The secrets file is limited to 1 MiB. Keep secrets out of script source, logs and stored values.

`h.config` is a read-only view of `pointer.hand`, `pointer.scroll_gain` and `clutch.wake` from `handos.yaml`. Read it at the top level when setting up a script. For example, `h.config.pointer.hand` gives the configured pointer hand.

## Next

- [Capabilities](/reference/capabilities/)
- [Settings](/reference/settings/)
- [Write a provider](/extend/write-a-provider/)
