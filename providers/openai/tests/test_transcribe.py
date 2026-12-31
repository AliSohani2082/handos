from conftest import KEY, Answer


def test_the_recording_is_uploaded(start, server, recording):
    server.reply(Answer({"text": " move the meeting \n", "language": "en"}))
    result = start().result("transcribe", {"audio": recording})
    assert result == {"text": "move the meeting", "language": "en"}
    [request] = server.requests
    assert request.path == "/v1/audio/transcriptions"
    assert request.headers["Authorization"] == f"Bearer {KEY}"
    assert request.headers["Content-Type"].startswith("multipart/form-data; boundary=")
    with open(recording["path"], "rb") as file:
        assert file.read() in request.body
    assert b'name="model"\r\n\r\ntest-stt\r\n' in request.body
    assert b'name="language"' not in request.body


def test_an_asked_language_is_sent_and_returned(start, server, recording):
    server.reply(Answer({"text": "hallo"}))
    result = start().result("transcribe", {"audio": recording, "language": "de"})
    assert result == {"text": "hallo", "language": "de"}
    assert b'name="language"\r\n\r\nde\r\n' in server.requests[0].body


def test_bad_requests_are_refused_before_anything_is_sent(start, server, recording):
    provider = start()
    for params in [
        {},
        {"audio": "a.wav"},
        {"audio": {"path": "/nowhere.wav"}},
        {"audio": {"path": "/dev/zero"}},
        {"audio": recording, "language": "de\r\nx"},
    ]:
        assert provider.call("transcribe", params)["error"]["code"] == -32602, params
    assert server.requests == []


def test_no_transcription_model_says_how_to_name_one(start, recording):
    message = start(model=False).error("transcribe", {"audio": recording})
    assert "--stt-model" in message


def test_an_answer_without_text_is_an_error(start, server, recording):
    server.reply(Answer({"words": []}))
    assert "no text" in start().error("transcribe", {"audio": recording})


def test_cancelling_an_upload_closes_the_connection(start, server, recording):
    server.reply(Answer(hang=True))
    provider = start()
    running = provider.send("transcribe", {"audio": recording})
    assert server.arrived.acquire(timeout=10)
    provider.send("$/cancel", {"id": running}, notify=True)
    assert provider.receive()["error"]["code"] == -32800
    assert server.hung_up.wait(5)
