import email.utils
import socket
import time

import pytest
from conftest import KEY, SOON, Answer, chat

from handos_provider_openai.jsonish import MISSING, find_json, unwrap_array


def test_text_is_the_default(start, server):
    server.says("It is Friday.")
    result = start().result(
        "complete", {"prompt": "When?", "system": "Be brief.", "max_tokens": 50}
    )
    assert result == {"text": "It is Friday."}
    [request] = server.requests
    assert request.path == "/v1/chat/completions"
    assert request.headers["Authorization"] == f"Bearer {KEY}"
    assert request.json() == {
        "model": "test-chat",
        "max_tokens": 50,
        "messages": [
            {"role": "system", "content": "Be brief."},
            {"role": "user", "content": "When?"},
        ],
    }


def test_json_is_asked_for_both_ways(start, server):
    server.says('{"day": "Friday"}')
    result = start().result("complete", {"prompt": "When?", "format": "json"})
    assert result == {"json": {"day": "Friday"}}
    body = server.requests[0].json()
    assert body["response_format"] == {"type": "json_object"}
    assert "JSON" in body["messages"][0]["content"]


@pytest.mark.parametrize(
    "answer",
    [
        '```json\n{"a": [1, 2]}\n```',
        'Here you go:\n```\n{"a": [1, 2]}\n```\nAnything else?',
        'Sure [as asked]: {"a": [1, 2]} I hope that helps {not json}.',
        '<think>{"a": 0}</think>\n{"a": [1, 2]}',
    ],
)
def test_json_is_found_in_a_chatty_answer(start, server, answer):
    server.says(answer)
    result = start().result("complete", {"prompt": "x", "format": "json"})
    assert result == {"json": {"a": [1, 2]}}


def test_a_wrapped_array_is_unwrapped_when_an_array_was_asked_for(start, server):
    server.says('{"tasks": ["a", "b"]}', '{"tags": ["c"]}')
    provider = start()
    asked = {"prompt": "x", "format": "json"}
    as_array = provider.result(
        "complete", asked | {"system": "Return a JSON array of objects."}
    )
    assert as_array == {"json": ["a", "b"]}
    as_object = provider.result(
        "complete", asked | {"system": "Return an object with a tags array."}
    )
    assert as_object == {"json": {"tags": ["c"]}}


def test_json_that_is_not_there_is_asked_for_once_more(start, server):
    server.says("No idea.", "[1]")
    result = start().result("complete", {"prompt": "x", "format": "json"})
    assert result == {"json": [1]}
    messages = server.requests[1].json()["messages"]
    assert messages[-2] == {"role": "assistant", "content": "No idea."}
    assert messages[-1]["role"] == "user"


def test_two_answers_without_json_are_an_error(start, server):
    server.says("No.", "Still no.")
    message = start().error("complete", {"prompt": "x", "format": "json"})
    assert "did not answer with JSON" in message
    assert "Still no." in message
    assert len(server.requests) == 2


def test_an_answer_that_was_cut_off_is_not_taken_piece_by_piece(start, server):
    cut = '[{"a": 1}, {"a": '
    server.reply(Answer(chat(cut, "length")), Answer(chat(cut, "length")))
    message = start().error("complete", {"prompt": "x", "format": "json"})
    assert "max_tokens" in message


def test_values_the_daemon_cannot_read_are_not_json():
    for text in ["NaN", '{"a": Infinity}', "[1e999]", "words", "{]", "[1, 2,]"]:
        assert find_json(text) is MISSING, text
    assert find_json("null") is None
    assert find_json('{"a": "}"} trailing') == {"a": "}"}


def test_only_a_lone_array_is_unwrapped():
    wrapped = {"items": [1], "count": 1}
    assert unwrap_array(wrapped, "a JSON array") == wrapped
    assert unwrap_array({"items": [1]}, None) == {"items": [1]}


def test_a_server_that_wants_other_fields_gets_them(start, server):
    server.reply(
        Answer({"error": {"message": "use 'max_completion_tokens' instead"}}, 400),
        Answer({"error": {"message": "response_format is not supported"}}, 400),
        Answer(chat("{}")),
    )
    params = {"prompt": "x", "format": "json", "max_tokens": 5}
    assert start().result("complete", params) == {"json": {}}
    last = server.requests[-1].json()
    assert last["max_completion_tokens"] == 5
    assert "max_tokens" not in last
    assert "response_format" not in last


@pytest.mark.parametrize(
    "params",
    [
        {},
        {"prompt": 3},
        {"prompt": "x", "format": "xml"},
        {"prompt": "x", "system": ["a"]},
        {"prompt": "x", "max_tokens": 0},
        {"prompt": "x", "max_tokens": "many"},
    ],
)
def test_bad_parameters_are_refused_before_anything_is_sent(start, server, params):
    assert start().call("complete", params)["error"]["code"] == -32602
    assert server.requests == []


def test_no_model_says_how_to_name_one(start, server):
    message = start(model=False).error("complete", {"prompt": "x"})
    assert "--model" in message
    assert server.requests == []


def test_a_500_shows_the_servers_message_shortened(start, server):
    server.reply(Answer({"error": {"message": "out of memory " * 100}}, 500))
    message = start().error("complete", {"prompt": "x"})
    assert "500" in message
    assert "out of memory" in message
    assert len(message) < 500


def test_a_server_that_echoes_the_key_does_not_get_it_into_the_message(start, server):
    server.reply(
        Answer({"error": {"message": f"bad key {KEY}"}}, 401),
        Answer(f"{'x' * 290} {KEY}".encode(), 500),
        Answer(chat(f"your key is {KEY}")),
    )
    provider = start()
    assert "bad key ***" in provider.error("complete", {"prompt": "x"})
    assert KEY[:10] not in provider.error("complete", {"prompt": "x"})
    assert provider.result("complete", {"prompt": "x"}) == {"text": "your key is ***"}


@pytest.mark.parametrize(
    "answer",
    [
        Answer(b"<html>proxy error</html>"),
        Answer(b"[1, 2]"),
        Answer({"choices": []}),
        Answer({"choices": [{"message": {"content": None}}]}),
        Answer(raw=b"garbage\r\n\r\n"),
        Answer(raw=b""),
        Answer(raw=b"HTTP/1.1 200 OK\r\nContent-Length: 90\r\n\r\n{"),
    ],
)
def test_garbage_is_an_error_and_not_the_end(start, server, answer):
    server.reply(answer)
    provider = start()
    assert provider.call("complete", {"prompt": "x"})["error"]["code"] == -32000
    server.says("still here")
    assert provider.result("complete", {"prompt": "x"}) == {"text": "still here"}


def test_a_server_that_hangs_times_out(start, server):
    server.reply(Answer(hang=True))
    message = start("--timeout", "0.5").error("complete", {"prompt": "x"})
    assert "in time" in message
    assert server.hung_up.wait(5)


def test_a_server_that_is_not_there_is_an_error(start):
    with socket.socket() as unused:
        unused.bind(("127.0.0.1", 0))
        url = f"http://127.0.0.1:{unused.getsockname()[1]}/v1"
    message = start(base_url=url).error("complete", {"prompt": "x"})
    assert url in message


def test_a_redirect_is_not_followed(start, server):
    elsewhere = {"Location": "http://192.0.2.1/v1"}
    server.reply(Answer(b"", 307, elsewhere))
    message = start().error("complete", {"prompt": "x"})
    assert "192.0.2.1" in message
    assert len(server.requests) == 1


@pytest.mark.parametrize("after", ["1", email.utils.formatdate(0, usegmt=True)])
def test_429_is_tried_once_more_after_the_wait(start, server, after):
    server.reply(Answer({}, 429, {"Retry-After": after}), Answer(chat("ok")))
    assert start().result("complete", {"prompt": "x"}) == {"text": "ok"}


@pytest.mark.parametrize(
    ("headers", "tries"),
    [({"Retry-After": "60"}, 1), ({}, 1), ({"Retry-After": "0"}, 2)],
)
def test_429_is_not_retried_for_long_or_twice(start, server, headers, tries):
    server.reply(*[Answer({"error": "slow down"}, 429, headers)] * 3)
    message = start().error("complete", {"prompt": "x"})
    assert "429" in message
    assert "slow down" in message
    assert len(server.requests) == tries


def test_the_wait_after_429_can_be_cancelled(start, server):
    server.reply(Answer({}, 429, {"Retry-After": "5"}))
    provider = start()
    running = provider.send("complete", {"prompt": "x"})
    assert server.arrived.acquire(timeout=10)
    time.sleep(0.2)
    began = time.monotonic()
    provider.send("$/cancel", {"id": running}, notify=True)
    assert provider.receive()["error"]["code"] == -32800
    assert time.monotonic() - began < SOON


def test_a_local_server_needs_no_key(start, server):
    server.says("ok")
    assert start(env={}).result("complete", {"prompt": "x"}) == {"text": "ok"}
    assert "Authorization" not in server.requests[0].headers


def test_a_missing_key_says_where_to_put_it(start, server):
    provider = start(env={}, base_url="https://api.openai.com/v1")
    message = provider.error("complete", {"prompt": "x"})
    assert "OPENAI_API_KEY" in message
    assert "secrets" in message

    server.reply(Answer({"error": {"message": "who are you?"}}, 401))
    message = start(env={}).error("complete", {"prompt": "x"})
    assert "OPENAI_API_KEY is not set" in message


def test_the_key_is_not_sent_unencrypted_to_another_machine(start):
    provider = start(base_url="http://192.0.2.1:8080/v1")
    message = provider.error("complete", {"prompt": "x"})
    assert "unencrypted" in message


@pytest.mark.parametrize("key", [f"{KEY}\nX-Evil: 1", f"{KEY} é"])
def test_a_key_that_cannot_be_sent_is_not_repeated(start, server, key):
    message = start(env={"OPENAI_API_KEY": key}).error("complete", {"prompt": "x"})
    assert "OPENAI_API_KEY" in message
    assert server.requests == []


@pytest.mark.parametrize(
    "url",
    ["ftp://example.invalid", "nonsense", "http://me:pw@127.0.0.1/v1", "http://["],
)
def test_an_unusable_base_url_is_an_error(start, url):
    message = start(base_url=url).error("complete", {"prompt": "x"})
    assert "--base-url" in message
    assert "pw" not in message


def test_the_settings_can_come_from_the_environment(server):
    from conftest import Provider

    server.says("ok")
    env = {"OPENAI_BASE_URL": server.url, "OPENAI_MODEL": "from-env"}
    provider = Provider([], env)
    try:
        assert provider.result("complete", {"prompt": "x"}) == {"text": "ok"}
        assert server.requests[0].json()["model"] == "from-env"
    finally:
        provider.close()
