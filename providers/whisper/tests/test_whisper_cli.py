import time

import pytest
from conftest import SOON, gone, output


def test_initialize_names_the_method(start):
    about = start().result("initialize", {"client": {"name": "handos"}})
    assert about["name"] == "whisper"
    assert about["methods"] == ["transcribe"]


def test_a_recording_becomes_text(start, cli, model, record, runtime):
    audio = record()
    result = start("--threads", "3").result("transcribe", {"audio": audio})
    assert result == {"text": "Hello there.", "language": "en"}
    [call] = cli.calls()
    args = call["args"]
    assert args[args.index("-m") + 1] == str(model)
    assert args[args.index("-f") + 1] == audio["path"], "16 kHz goes in as it is"
    assert args[args.index("-l") + 1] == "auto"
    assert args[args.index("-t") + 1] == "3"
    assert "-oj" in args
    assert list(runtime.iterdir()) == []


def test_the_language_of_a_request_wins(start, cli, record):
    provider = start("--language", "de")
    cli.plan(output=output("salut", language="fr"))
    audio = record()
    assert provider.result("transcribe", {"audio": audio})["language"] == "fr"
    provider.result("transcribe", {"audio": audio, "language": "fr"})
    used = [call["args"][call["args"].index("-l") + 1] for call in cli.calls()]
    assert used == ["de", "fr"]


@pytest.mark.parametrize(
    ("rate", "channels", "frames"),
    [(48_000, 1, 4800), (44_100, 2, 4410), (8_000, 1, 800)],
)
def test_other_formats_are_converted(start, cli, record, rate, channels, frames):
    start().result("transcribe", {"audio": record(rate, channels, frames)})
    [call] = cli.calls()
    assert call["wav"] == [1, 2, 16_000, 1600]


@pytest.mark.parametrize(
    ("segments", "text"),
    [
        ([" [BLANK_AUDIO]"], ""),
        ([" (silence)"], ""),
        ([" [ Silence ]"], ""),
        ([" (wind blowing)"], ""),
        ([" ♪"], ""),
        ([], ""),
        ([" One.", " [BLANK_AUDIO]", "  Two (or three)."], "One. Two (or three)."),
        (["会议", "改到周五"], "会议改到周五"),
    ],
)
def test_the_text_is_tidied(start, cli, record, segments, text):
    cli.plan(output=output(*segments))
    assert start().result("transcribe", {"audio": record()})["text"] == text


def test_a_character_cut_in_half_does_not_fail_the_call(start, cli, record):
    cli.plan(output=output("caf?").replace("?", "\udcc3"))
    result = start().result("transcribe", {"audio": record()})
    assert result["text"].startswith("caf")


def test_an_empty_recording_is_no_text(start, cli, record):
    result = start().result("transcribe", {"audio": record(frames=0)})
    assert result == {"text": "", "language": ""}
    assert cli.calls() == []


def test_cancel_kills_the_child(start, cli, record, runtime):
    cli.plan(sleep=60)
    provider = start()
    running = provider.send("transcribe", {"audio": record()})
    pid = cli.started()["pid"]
    provider.send("$/cancel", {"id": running}, notify=True)
    answer = provider.receive()
    assert answer["id"] == running
    assert answer["error"]["code"] == -32800
    assert gone(pid)
    assert list(runtime.iterdir()) == []
    assert provider.result("initialize")["name"] == "whisper"


@pytest.mark.parametrize("how", ["shutdown", "stdin", "sigterm"])
def test_ending_kills_the_child_soon(start, cli, record, runtime, how):
    cli.plan(sleep=60)
    provider = start()
    provider.send("transcribe", {"audio": record()})
    pid = cli.started()["pid"]
    began = time.monotonic()
    if how == "shutdown":
        provider.send("shutdown", {})
    elif how == "stdin":
        provider.process.stdin.close()
    else:
        provider.process.terminate()
    assert provider.end() == 0
    assert time.monotonic() - began < SOON
    assert gone(pid)
    assert list(runtime.iterdir()) == []


def test_bad_input_does_not_end_the_process(start):
    provider = start()
    provider.write(b"{not json")
    assert provider.receive()["error"]["code"] == -32700
    assert provider.call("dance")["error"]["code"] == -32601
    assert provider.call("transcribe")["error"]["code"] == -32602


@pytest.mark.parametrize(
    "params",
    [
        {"audio": {"path": "/nowhere.wav"}},
        {"audio": {"path": "/dev/zero"}},
        {"audio": {"path": 7}},
        {"language": "en"},
    ],
)
def test_a_request_without_a_recording_is_refused(start, cli, params):
    assert start().call("transcribe", params)["error"]["code"] == -32602
    assert cli.calls() == []


@pytest.mark.parametrize("language", [5, "en; rm", "-of"])
def test_a_strange_language_is_refused(start, record, language):
    params = {"audio": record(), "language": language}
    assert start().call("transcribe", params)["error"]["code"] == -32602


def test_a_file_that_is_not_16_bit_wav_is_an_error(start, record, tmp_path):
    provider = start()
    assert "16-bit" in provider.error("transcribe", {"audio": record(width=1, value=1)})
    other = tmp_path / "text.wav"
    other.write_text("hello")
    assert "WAV" in provider.error("transcribe", {"audio": {"path": str(other)}})


def test_a_missing_model_says_what_to_download_and_where(start, record, tmp_path):
    empty = tmp_path / "nothing"
    provider = start("--model", "small.en", "--models-dir", str(empty))
    assert provider.result("initialize")["name"] == "whisper"
    message = provider.error("transcribe", {"audio": record()})
    assert str(empty / "ggml-small.en.bin") in message
    assert "huggingface.co" in message
    assert not empty.exists(), "nothing is downloaded or created"


def test_a_model_appearing_later_is_used(start, record, model):
    model.unlink()
    provider = start()
    audio = record()
    assert "missing" in provider.error("transcribe", {"audio": audio})
    model.write_bytes(b"now it is there")
    provider.result("transcribe", {"audio": audio})


def test_named_models_come_from_the_data_directory(cli, record, tmp_path):
    from conftest import Provider

    env = {"XDG_DATA_HOME": str(tmp_path / "data")}
    provider = Provider(["--binary", str(cli.path)], env)
    try:
        message = provider.error("transcribe", {"audio": record()})
        assert str(tmp_path / "data/handos/models/ggml-base.bin") in message
    finally:
        provider.close()


def test_a_model_path_is_used_as_it_is(start, cli, record, tmp_path):
    mine = tmp_path / "mine.bin"
    mine.write_bytes(b"model")
    start("--model", str(mine)).result("transcribe", {"audio": record()})
    args = cli.calls()[0]["args"]
    assert args[args.index("-m") + 1] == str(mine)


def test_a_missing_program_says_what_to_install(start, record):
    provider = start("--binary", "no-such-whisper")
    assert provider.result("initialize")["name"] == "whisper"
    message = provider.error("transcribe", {"audio": record()})
    assert "no-such-whisper" in message
    assert "whisper.cpp" in message
    assert "--server" in message


@pytest.mark.parametrize(
    ("plan", "said"),
    [
        ({"code": 3, "stderr": "out of memory"}, "exit code 3: out of memory"),
        ({"code": 0}, "no usable result"),
        ({"output": "garbage"}, "no usable result"),
        ({"output": '{"transcription": 5}'}, "no usable result"),
    ],
)
def test_a_failing_program_is_an_error(start, cli, record, plan, said):
    cli.plan(**plan)
    provider = start()
    assert said in provider.error("transcribe", {"audio": record()})
    cli.plan(output=output("fine"))
    assert provider.result("transcribe", {"audio": record()})["text"] == "fine"


def test_two_requests_run_at_once(start, cli, record):
    cli.plan(sleep=5, output=output("ok"))
    provider = start()
    audio = record()
    ids = {provider.send("transcribe", {"audio": audio}) for _ in range(2)}
    deadline = time.monotonic() + 4
    while len(cli.calls()) < 2:
        assert time.monotonic() < deadline, "the second call waits for the first"
        time.sleep(0.01)
    assert {provider.receive()["id"] for _ in range(2)} == ids
