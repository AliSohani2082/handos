# Providers

A provider is a program that does work for scripts that does not belong in the daemon: speech to
text, a language model, anything with heavy dependencies or an API key. A script calls it with
`h.provider("stt"):call("transcribe", { audio = audio })`, and the daemon starts the program listed
under that name in `handos.yaml`.

Two reference providers live here. Both need Python 3.12 and nothing but the standard library.

| Provider | Methods |
| --- | --- |
| `handos-provider-whisper` | `transcribe` with [whisper.cpp](https://github.com/ggml-org/whisper.cpp), on your machine |
| `handos-provider-openai` | `complete` and `transcribe` on any OpenAI-compatible endpoint, a local `llama.cpp` server included |

## Install

```sh
uv tool install ./providers/whisper
uv tool install ./providers/openai
```

The programs land in `~/.local/bin`, which has to be on the `PATH` of the daemon.

## Speech to text with whisper.cpp

Build whisper.cpp, put `whisper-cli` on the `PATH`, and download a model. The provider never
downloads anything by itself.

```sh
mkdir -p ~/.local/share/handos/models
curl -L -o ~/.local/share/handos/models/ggml-base.bin \
  https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin
```

```yaml
# handos.yaml
providers:
  stt: { command: [handos-provider-whisper, --model, base] }
```

`whisper-cli` loads the model again for every request. `whisper-server` keeps it loaded and answers
much faster; start it yourself (`whisper-server -m <model file>`) and point the provider at it:

```yaml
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
| `--threads` | whisper's own | CPU threads |
| `--timeout` | `120` | Seconds `whisper-server` may take |

`transcribe {audio, language?}` returns `{text, language}`. The text is empty when nothing was said.
Recordings that are not 16 kHz mono are converted first.

## OpenAI-compatible endpoints

A local `llama.cpp` server (`llama-server -m <model file>`, port 8080) needs no key. It serves the
model it was started with, but the provider still wants a name for it.
(`whisper-server` uses port 8080 too; give one of the two `--port` if you run both.)

```yaml
providers:
  llm:
    command: [handos-provider-openai, --base-url, "http://127.0.0.1:8080/v1", --model, local]
```

A hosted service needs a key. `secrets:` names what the daemon passes to the program, taken from
`~/.config/handos/secrets.yaml` (mode 0600) or `HANDOS_SECRET_OPENAI_API_KEY`:

```yaml
providers:
  llm:
    command: [handos-provider-openai, --model, CHAT_MODEL]
    secrets: [OPENAI_API_KEY]
  stt:
    command: [handos-provider-openai, --stt-model, TRANSCRIPTION_MODEL]
    secrets: [OPENAI_API_KEY]
```

```yaml
# secrets.yaml
OPENAI_API_KEY: sk-...
```

| Option | Default | Meaning |
| --- | --- | --- |
| `--base-url` | `$OPENAI_BASE_URL`, else `https://api.openai.com/v1` | Where the API is |
| `--model` | `$OPENAI_MODEL` | Model for `complete` |
| `--stt-model` | `$OPENAI_STT_MODEL` | Model for `transcribe` |
| `--timeout` | `120` | Seconds one call may take |

`complete {prompt, system?, format?, max_tokens?}` returns `{text}`, or `{json}` with
`format = "json"`. When the system prompt asks for a JSON array and the model wraps it in an
object, you get the array.

The key is sent to `--base-url` and nowhere else: redirects are not followed, and it does not
travel over plain `http://` except to this machine. HTTP proxies from the environment are not used.

A call from a script gives up after 30 seconds unless it says otherwise:
`h.provider("llm"):call("complete", params, { timeout = 90 })`.

## Trying one by hand

A provider reads one JSON-RPC 2.0 request per line and writes one answer per line. Its log goes to
stderr.

```sh
echo '{"jsonrpc":"2.0","id":1,"method":"initialize"}' | handos-provider-openai
```

A provider stops half a second after its input ends, so keep the input open for a call that takes
longer:

```sh
(echo '{"jsonrpc":"2.0","id":2,"method":"complete","params":{"prompt":"Say hello."}}'; sleep 30) |
  handos-provider-openai --base-url http://127.0.0.1:8080/v1 --model local

(echo '{"jsonrpc":"2.0","id":3,"method":"transcribe","params":{"audio":{"path":"'"$PWD"'/note.wav"}}}'
 sleep 60) | handos-provider-whisper
```

## Writing your own

Any language works. This is a complete provider:

```python
"""A handOs provider with one method: shout {text} returns the text in capitals."""

import json
import sys


def shout(params):
    return {"text": str(params.get("text", "")).upper()}


METHODS = {"shout": shout}

for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue  # A notification such as $/cancel gets no answer.
    method, params = request["method"], request.get("params") or {}
    reply = {"jsonrpc": "2.0", "id": request["id"]}
    try:
        if method == "initialize":
            reply["result"] = {"name": "shout", "version": "1", "methods": list(METHODS)}
        elif method == "shutdown":
            break
        else:
            reply["result"] = METHODS[method](params)
    except Exception as error:
        reply["error"] = {"code": -32000, "message": f"{method} failed: {error!r}"}
    print(json.dumps(reply), flush=True)
```

```yaml
providers:
  shout: { command: [python3, /home/you/shout.py] }   # there is no shell, so no ~
```

What the daemon expects:

- **Only protocol lines on stdout.** Everything else goes to stderr, which ends up in the daemon log.
- **`initialize` first**, answered within 10 seconds with `{name, version, methods}`.
- **Audio and pictures arrive as files**: `{path, sample_rate}` for a 16-bit mono WAV,
  `{path, width, height}` for a PNG. The daemon deletes them when the call ends.
- **`$/cancel {id}`** says that nobody waits for that answer any more. The loop above reads it only
  after finishing the call; run requests on a thread if they are slow.
- **Secrets** listed under `secrets:` arrive as environment variables.
- **Ending:** after 60 seconds without calls you get `shutdown`, then SIGTERM. Exit when stdin ends.

`rpc.py` in either reference provider does all of this, with threads and cancellation. The two
copies of `rpc.py` and `transport.py` are identical on purpose, so that each provider installs on its
own: change both.

## Development

In `providers/whisper` or `providers/openai`:

```sh
uv run ruff check
uv run ruff format --check
uv run pytest
```

The tests need no network, no model and no whisper.cpp.
