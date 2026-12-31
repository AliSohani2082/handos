import array
import math

from handos_provider_whisper.audio import resample


def tone(frequency, rate, seconds=0.1):
    return array.array(
        "h",
        (
            round(10_000 * math.sin(math.tau * frequency * i / rate))
            for i in range(int(rate * seconds))
        ),
    )


def loudness(samples):
    return math.sqrt(sum(value * value for value in samples) / len(samples))


def test_speech_survives_downsampling():
    for rate in (44_100, 48_000):
        out = resample(tone(440, rate), rate, 16_000)
        assert len(out) == 1600
        assert abs(loudness(out) - loudness(tone(440, 16_000))) < 100


def test_what_is_too_high_for_the_new_rate_is_damped():
    out = resample(tone(15_000, 48_000), 48_000, 16_000)
    assert loudness(out) < 0.3 * loudness(tone(15_000, 48_000))


def test_upsampling_and_tiny_clips():
    assert list(resample(array.array("h", [0, 100]), 8_000, 16_000)) == [
        0,
        50,
        100,
        100,
    ]
    assert len(resample(array.array("h", [7]), 48_000, 16_000)) == 1
    loud = array.array("h", [32767, -32768] * 100)
    assert len(resample(loud, 22_050, 16_000)) == 145
