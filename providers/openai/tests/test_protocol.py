import signal
import time

from conftest import SOON, Answer


def test_initialize_names_the_methods(start):
    provider = start()
    about = provider.result("initialize", {"client": {"name": "handos"}})
    assert about["name"] == "openai"
    assert about["version"]
    assert about["methods"] == ["complete", "transcribe"]


def test_initialize_succeeds_without_a_key_or_a_model(start):
    provider = start(env={}, model=False, base_url="https://api.openai.com/v1")
    assert provider.result("initialize")["name"] == "openai"


def test_an_unknown_method_is_an_error(start):
    answer = start().call("sing")
    assert answer["error"]["code"] == -32601
    assert "complete" in answer["error"]["message"]


def test_bad_input_is_answered_and_does_not_end_the_process(start):
    provider = start()
    for line, code in [
        (b"not json", -32700),
        (b"\xff\xfe\x00", -32700),
        (b"[" * 100_000, -32700),
        (b"[1, 2]", -32600),
        (b'{"id": 1}', -32600),
        (b'{"id": [1], "method": "complete"}', -32600),
    ]:
        provider.write(line)
        answer = provider.receive()
        assert answer["error"]["code"] == code, line[:40]
    provider.write(b"")
    provider.send("$/cancel", {"id": [1]}, notify=True)
    provider.send("$/cancel", None, notify=True)
    provider.send("complete", {"prompt": "x"}, notify=True)
    provider.send("something/new", notify=True)
    assert provider.result("initialize")["name"] == "openai"
    assert provider.call("complete", [1])["error"]["code"] == -32602


def test_shutdown_is_answered_and_ends_the_process(start, server):
    provider = start()
    server.reply(Answer(hang=True))
    running = provider.send("complete", {"prompt": "x"})
    assert server.arrived.acquire(timeout=10)
    last = provider.send("shutdown", {})
    began = time.monotonic()
    first, second = provider.receive(), provider.receive()
    answers = {first["id"]: first, second["id"]: second}
    assert answers[running]["error"]["code"] == -32800
    assert answers[last]["result"] is None
    assert provider.end() == 0
    assert time.monotonic() - began < SOON
    assert server.hung_up.wait(5)


def test_the_end_of_stdin_ends_the_process_soon(start, server):
    provider = start()
    server.reply(Answer(hang=True))
    provider.send("complete", {"prompt": "x"})
    assert server.arrived.acquire(timeout=10)
    began = time.monotonic()
    provider.process.stdin.close()
    assert provider.end() == 0
    assert time.monotonic() - began < SOON
    assert server.hung_up.wait(5)


def test_a_quick_answer_still_gets_out_after_the_end_of_stdin(start, server):
    server.says("hello")
    provider = start()
    provider.send("complete", {"prompt": "x"})
    provider.process.stdin.close()
    assert provider.receive()["result"] == {"text": "hello"}


def test_sigterm_closes_the_connection(start, server):
    provider = start()
    server.reply(Answer(hang=True))
    provider.send("complete", {"prompt": "x"})
    assert server.arrived.acquire(timeout=10)
    provider.process.send_signal(signal.SIGTERM)
    assert provider.end() == 0
    assert server.hung_up.wait(5)


def test_cancel_closes_the_connection_and_leaves_other_calls_alone(start, server):
    provider = start()
    server.reply(Answer(hang=True))
    running = provider.send("complete", {"prompt": "slow"})
    assert server.arrived.acquire(timeout=10)
    server.says("quick")
    assert provider.result("complete", {"prompt": "quick"}) == {"text": "quick"}
    provider.send("$/cancel", {"id": running}, notify=True)
    answer = provider.receive()
    assert answer["id"] == running
    assert answer["error"]["code"] == -32800
    assert server.hung_up.wait(5)
    assert provider.process.poll() is None
