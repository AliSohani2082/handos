---
title: Use providers
description: Set up speech recognition or a language model for your scripts.
---

A provider is a program handOs starts when a script calls it. Set up Whisper for local speech recognition or connect to an OpenAI-compatible API for language models and transcription.

## Install

```bash
uv tool install ./providers/whisper
uv tool install ./providers/openai
```

Run these commands from the handOs source checkout. Both providers require Python 3.12 or later. Make sure the daemon can find the installed commands on its `PATH`, or use absolute paths in `command`.

## Speech to text with whisper.cpp

Build whisper.cpp, put `whisper-cli` on the `PATH`, and download a model. The provider never
downloads anything by itself. Use the model path below if you use the default data directory.

```bash
mkdir -p ~/.local/share/handos/models
curl -L -o ~/.local/share/handos/models/ggml-base.bin \
  https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin
```

```yaml title="handos.yaml"
providers:
  stt: { command: [handos-provider-whisper, --model, base] }
```

`whisper-cli` loads the model for each request. To reuse a loaded model, start `whisper-server` and point the provider at it.

```bash
whisper-server -m ~/.local/share/handos/models/ggml-base.bin
```

```yaml title="handos.yaml"
providers:
  stt: { command: [handos-provider-whisper, --server, "http://127.0.0.1:8080"] }
```

| Option | Default | Meaning |
| --- | --- | --- |
| `--model` | `base` | A model name (`ggml-<name>.bin` in the models directory) or a model file |
| `--models-dir` | `$XDG_DATA_HOME/handos/models`, else `~/.local/share/handos/models` | Where named models are |
| `--binary` | `whisper-cli` | The program to run |
| `--server` | none | A running `whisper-server`; `--model`, `--binary` and `--threads` are then unused |
| `--language` | `auto` | The spoken language, unless a request names one |
| `--threads` | whisper's own | CPU threads for `whisper-cli`, at least one |
| `--timeout` | `120` | Positive time limit in seconds for requests to `whisper-server` |
| `-h`, `--help` | | Show command help |

`transcribe {audio, language?}` returns `{text, language}`. The text is empty when nothing was said.
Recordings that are not 16 kHz mono are converted first.

## OpenAI-compatible endpoints

A local `llama.cpp` server (`llama-server -m <model file>`, port 8080) needs no key. It serves the
model it was started with, but the provider still wants a name for it.
(`whisper-server` uses port 8080 too; give one of the two `--port` if you run both.)

```yaml title="handos.yaml"
providers:
  llm:
    command: [handos-provider-openai, --base-url, "http://127.0.0.1:8080/v1", --model, local]
```

For a hosted service, set `--base-url` to its HTTPS API URL if it differs from the default. Add the key name to `secrets:` and replace the example model names with the models your service supports.

```yaml title="handos.yaml"
providers:
  llm:
    command: [handos-provider-openai, --model, CHAT_MODEL]
    secrets: [OPENAI_API_KEY]
  stt:
    command: [handos-provider-openai, --stt-model, TRANSCRIPTION_MODEL]
    secrets: [OPENAI_API_KEY]
```

```yaml title="secrets.yaml"
OPENAI_API_KEY: sk-...
```

| Option | Default | Meaning |
| --- | --- | --- |
| `--base-url` | `$OPENAI_BASE_URL`, else `https://api.openai.com/v1` | Where the API is |
| `--model` | `$OPENAI_MODEL` | Model for `complete` |
| `--stt-model` | `$OPENAI_STT_MODEL` | Model for `transcribe` |
| `--timeout` | `120` | Positive time limit in seconds for a request |
| `-h`, `--help` | | Show command help |

`complete {prompt, system?, format?, max_tokens?}` returns `{text}`, or `{json}` with
`format = "json"`. When the system prompt asks for a JSON array and the model wraps it in an
object, you get the array.

Use HTTPS for hosted keys. The provider permits plain HTTP with a key only for loopback hosts. It disables redirects and environment HTTP proxies.

A call from a script gives up after 30 seconds by default. To allow 90 seconds, use
`h.provider("llm"):call("complete", params, { timeout = 90 })`.

Put the value in `secrets.yaml` or set `HANDOS_SECRET_OPENAI_API_KEY` in the daemon's environment. The environment value takes precedence. Keep the YAML file beside your configuration and run `chmod 600 ~/.config/handos/secrets.yaml` for the default configuration path. The provider receives the names listed in `secrets:` as environment variables without the `HANDOS_SECRET_` prefix.

## Check from a script

After editing `handos.yaml`, run `handos check` and `handos apply`. The check validates your configuration and scripts. To exercise your configured endpoint, call it in a handler. This script sends a prompt to the provider named `llm` and logs the answer.

:::example{film="provider-ask"}
```luau
local h = handos

h.on_ready(function()
    local ok, result = pcall(function()
        return h.provider("llm"):call("complete", { prompt = "Say hello." }, { timeout = 60 })
    end)
    if ok then
        h.log.info(result.text)
    else
        h.log.info(tostring(result))
    end
end)
```
:::

For speech recognition, call `transcribe` on `stt` with `{ audio = clip }`, using the clip returned by `rec:stop()`. Both included providers accept an optional `language` code such as `en` and return `{text, language}`. OpenAI-compatible servers need to support `/audio/transcriptions` for this call. A package needs `provider:stt` or `provider:llm` for the matching call, and `audio.record` if it records its own clip.

With a provider named `stt`, hold a thumbs-up pose for half a second and speak. This example records up to three seconds, then logs the transcript.

:::example{film="provider-dictate"}
```luau
local h = handos

h.std.setup()
h.flow("test-transcription", { trigger = h.gesture.pose({ is = "thumb_up" }):hold(0.5) }, function(p)
    local text = h.std.voice.dictate(p, { max = 3, provider = "stt" })
    h.log.info(text)
end)
```
:::

## Common errors

| What you see | What to check |
| --- | --- |
| The provider cannot start | Check the daemon's `PATH` or use the absolute path to the command. |
| The provider needs a secret | Check the name in `secrets:` and the value in the daemon environment or `secrets.yaml`. Check the file mode. |
| Whisper cannot find the model or executable | Set `--model` to the downloaded file and `--binary` to the installed executable. |
| Connection refused | Start the server and check the URL and port. |
| HTTP 401 or 403 | Check the key and its access to the named model. |
| A model or endpoint is unavailable | Check that the server supports the method and that you supplied the right model flag. |
| The call times out | Check that the endpoint responds. For a slow model, raise the script's call timeout and, if needed, the provider's `--timeout`. |
| `capability_denied` | Check the package grant and the `provider` ceiling under `permissions:`. |

## Next

- [Write a provider](/extend/write-a-provider/)
- [Capabilities](/reference/capabilities/)
