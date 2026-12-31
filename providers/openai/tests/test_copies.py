"""The two providers carry the same protocol and HTTP code; this catches a one-sided edit."""

from pathlib import Path

import pytest

PROVIDERS = Path(__file__).resolve().parents[2]


@pytest.mark.parametrize("name", ["rpc.py", "transport.py"])
def test_the_copies_are_the_same(name):
    other = PROVIDERS / "whisper" / "src" / "handos_provider_whisper" / name
    if not other.exists():
        pytest.skip("the whisper provider is not here")
    mine = PROVIDERS / "openai" / "src" / "handos_provider_openai" / name
    assert mine.read_text() == other.read_text()
