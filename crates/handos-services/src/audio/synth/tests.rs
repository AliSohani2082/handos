use std::time::Instant;

use super::*;

const RATE: u32 = 48_000;

fn note(voice: Voice, pitch: f32) -> Note {
    Note {
        voice,
        pitch,
        gain: 0.8,
        pan: 0.0,
        decay: 2.0,
        bright: 0.5,
    }
}

fn render(synth: &mut Synth, seconds: f32) -> Vec<f32> {
    let mut out = vec![0.0; (synth.rate * seconds) as usize * 2];
    synth.render(&mut out);
    out
}

fn left(samples: &[f32]) -> Vec<f32> {
    samples.iter().step_by(2).copied().collect()
}

fn play(note: Note, seconds: f32) -> Vec<f32> {
    let mut synth = Synth::new(RATE);
    synth.play(Sound::Note(note), Owner::Host);
    left(&render(&mut synth, seconds))
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|x| x * x).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, x| peak.max(x.abs()))
}

/// Amplitude of the component at `hz`, seen through a Hann window.
fn component(samples: &[f32], hz: f64) -> f64 {
    component_at_rate(samples, hz, RATE)
}

fn component_at_rate(samples: &[f32], hz: f64, rate: u32) -> f64 {
    let step = std::f64::consts::TAU * hz / f64::from(rate);
    let turn = std::f64::consts::TAU / samples.len() as f64;
    let (mut re, mut im) = (0.0, 0.0);
    for (i, sample) in samples.iter().enumerate() {
        let i = i as f64;
        let x = f64::from(*sample) * (1.0 - (turn * i).cos());
        re += x * (step * i).cos();
        im += x * (step * i).sin();
    }
    2.0 * re.hypot(im) / samples.len() as f64
}

/// The frequency near `hz` at which the signal has its spectral peak.
fn pitch_near(samples: &[f32], hz: f64) -> f64 {
    pitch_at_rate(samples, hz, RATE)
}

fn pitch_at_rate(samples: &[f32], hz: f64, rate: u32) -> f64 {
    let (mut low, mut high) = (hz * 0.985, hz * 1.015);
    for _ in 0..40 {
        let third = (high - low) / 3.0;
        if component_at_rate(samples, low + third, rate)
            < component_at_rate(samples, high - third, rate)
        {
            low += third;
        } else {
            high -= third;
        }
    }
    0.5 * (low + high)
}

fn cents(a: f64, b: f64) -> f64 {
    1200.0 * (a / b).log2()
}

#[test]
fn strings_are_in_tune_from_c2_to_c7() {
    for semitone in (0..=60).step_by(4) {
        let hz = 65.406_4 * (f64::from(semitone) / 12.0).exp2();
        for bright in [0.0, 0.5, 1.0] {
            let sound = play(
                Note {
                    bright,
                    decay: 4.0,
                    ..note(Voice::String, hz as f32)
                },
                1.0,
            );
            let error = cents(pitch_near(&sound[4_800..], hz), hz);
            assert!(
                error.abs() < 3.0,
                "{hz:.1} Hz, bright {bright}: {error:.2} cents"
            );
        }
    }
}

#[test]
fn the_ends_of_the_string_range_are_in_tune_at_native_rates() {
    for rate in [8000, 44_100, 96_000] {
        for hz in [65.4064, 2093.0048] {
            let mut synth = Synth::new(rate);
            synth.play(Sound::Note(note(Voice::String, hz as f32)), Owner::Host);
            let rendered = left(&render(&mut synth, 0.6));
            let pitch = pitch_at_rate(&rendered[rate as usize / 20..], hz, rate);
            let error = cents(pitch, hz);
            assert!(
                error.abs() < 3.0,
                "{rate} Hz output, {hz} Hz note: {error:.2} cents"
            );
        }
    }
}

#[test]
fn high_partials_fade_sooner_and_bright_plucks_have_more_of_them() {
    let share = |sound: &[f32]| {
        let high: f64 = (6..16)
            .map(|n| component(sound, 220.0 * f64::from(n)))
            .sum();
        high / component(sound, 220.0)
    };
    let pluck = |bright| {
        play(
            Note {
                bright,
                ..note(Voice::String, 220.0)
            },
            1.0,
        )
    };
    let (dull, bright) = (pluck(0.1), pluck(0.9));
    assert!(share(&bright[..9600]) > 4.0 * share(&dull[..9600]));
    assert!(share(&bright[..9600]) > 2.0 * share(&bright[33_600..]));
}

#[test]
fn nothing_clicks_at_the_start_or_the_end() {
    for voice in [Voice::String, Voice::Bell, Voice::Sine] {
        let sound = play(
            Note {
                decay: 0.3,
                ..note(voice, 261.6)
            },
            1.0,
        );
        let start = sound.iter().position(|x| *x != 0.0).unwrap();
        assert!(peak(&sound[start..start + 5]) < 0.03, "{voice:?}");
        // The end of the voice's life: 0.3 s × 1.2.
        let end = &sound[(0.355 * RATE as f32) as usize..(0.365 * RATE as f32) as usize];
        let jump = end
            .windows(2)
            .fold(0.0_f32, |j, w| j.max((w[1] - w[0]).abs()));
        assert!(jump < 1e-3, "{voice:?}: {jump}");
    }
}

#[test]
fn thirty_two_loud_voices_never_clip() {
    for voice in [Voice::String, Voice::Bell, Voice::Sine] {
        let mut synth = Synth::new(RATE);
        for i in 0..32 {
            synth.play(
                Sound::Note(Note {
                    gain: 1.0,
                    bright: 1.0,
                    ..note(voice, 110.0 * (i as f32 / 12.0).exp2())
                }),
                Owner::Host,
            );
        }
        let sound = render(&mut synth, 1.0);
        assert!(peak(&sound) <= Limiter::CEILING + 1e-4, "{}", peak(&sound));
        assert!(peak(&sound) > 0.6);
    }
}

#[test]
fn a_single_note_is_not_touched_by_the_limiter() {
    for pitch in [65.4, 261.6, 1046.5] {
        let loudest = Note {
            gain: 1.0,
            bright: 1.0,
            ..note(Voice::String, pitch)
        };
        let peak = peak(&play(loudest, 0.5));
        assert!((0.15..0.7).contains(&peak), "{pitch}: {peak}");
    }
}

#[test]
fn a_stolen_voice_leaves_without_a_click() {
    let mut synth = Synth::new(RATE);
    for i in 0..32 {
        synth.play(
            Sound::Note(Note {
                gain: if i == 0 { 0.2 } else { 0.25 },
                decay: 10.0,
                ..note(Voice::Sine, 100.0 + i as f32)
            }),
            Owner::Host,
        );
    }
    render(&mut synth, 0.5);
    let sounding = |synth: &Synth| {
        let voices = synth.slots.iter().filter(|s| !matches!(s.kind, Kind::Free));
        voices.map(|slot| slot.hz).collect::<Vec<_>>()
    };
    assert!(sounding(&synth).contains(&100.0));
    let before = left(&render(&mut synth, 0.02));
    synth.play(Sound::Note(note(Voice::Sine, 150.0)), Owner::Host);
    let after = left(&render(&mut synth, 0.02));
    let jump = |s: &[f32]| {
        s.windows(2)
            .fold(0.0_f32, |j, w| j.max((w[1] - w[0]).abs()))
    };
    assert!(jump(&after) < 1.5 * jump(&before) + 0.01);
    let left_over = sounding(&synth);
    assert!(!left_over.contains(&100.0), "the quietest one had to go");
    assert_eq!(left_over.len(), 32);
}

#[test]
fn a_burst_of_notes_beyond_every_slot_is_survived() {
    let mut synth = Synth::new(RATE);
    for i in 0..500 {
        synth.play(
            Sound::Note(note(Voice::String, 100.0 + 3.0 * i as f32)),
            Owner::Host,
        );
    }
    let sound = render(&mut synth, 0.5);
    assert!(peak(&sound) <= 1.0);
    let voices = |s: &&Slot| !matches!(s.kind, Kind::Free) && s.fade == 0;
    assert_eq!(synth.slots.iter().filter(voices).count(), VOICES);
}

#[test]
fn the_same_string_plucked_again_replaces_its_old_vibration() {
    let mut synth = Synth::new(RATE);
    for _ in 0..20 {
        synth.play(Sound::Note(note(Voice::String, 220.0)), Owner::Host);
        render(&mut synth, 0.05);
    }
    let voices = synth.slots.iter().filter(|s| !matches!(s.kind, Kind::Free));
    assert!(voices.count() <= 2);
}

#[test]
fn pan_moves_the_sound_and_keeps_its_power() {
    let power = |pan: f32, seconds| {
        let mut synth = Synth::new(RATE);
        synth.play(
            Sound::Note(Note {
                pan,
                ..note(Voice::Bell, 440.0)
            }),
            Owner::Host,
        );
        let out = render(&mut synth, seconds);
        let right: Vec<f32> = out.iter().skip(1).step_by(2).copied().collect();
        (rms(&left(&out)), rms(&right))
    };
    // Measure dry panning before the shortest echo arrives.
    let (left, leak) = power(-1.0, 0.02);
    let (cl, cr) = power(0.0, 0.02);
    let (right_leak, right) = power(1.0, 0.02);
    assert!(leak < 1e-6 && right_leak < 1e-6);
    assert!((cl - cr).abs() < 1e-6);
    assert!((cl.hypot(cr) - left).abs() < 1e-6);
    assert!((left - right).abs() < 1e-6);

    // Reflections are deliberately different on each side, but the centre should stay centred.
    let (cl, cr) = power(0.0, 0.5);
    assert!(
        (20.0 * (cl / cr).log10()).abs() < 1.0,
        "centre RMS {cl} {cr}"
    );
    let (l, r) = power(-1.0, 0.5);
    assert!(
        l > 4.0 * r,
        "the room answers on both sides, but softly: {l} {r}"
    );
    assert!((cl.hypot(cr) / l.hypot(r) - 1.0).abs() < 0.1);
}

#[test]
fn the_end_is_silence_and_no_slower_than_the_music() {
    let mut synth = Synth::new(RATE);
    assert!(synth.silent());
    for (voice, hz) in [
        (Voice::String, 220.0),
        (Voice::Bell, 440.0),
        (Voice::Sine, 330.0),
    ] {
        synth.play(
            Sound::Note(Note {
                decay: 0.5,
                ..note(voice, hz)
            }),
            Owner::Host,
        );
    }
    assert!(!synth.silent());
    let mut timed = |seconds| {
        let start = Instant::now();
        let out = render(&mut synth, seconds);
        (start.elapsed(), out, synth.silent())
    };
    let (playing, _, _) = timed(0.5);
    let (ending, tail, _) = timed(1.6);
    // Numbers too small for the fast path would make this ten times slower and more.
    assert!(ending < playing * 10, "{playing:?} then {ending:?}");
    assert!(peak(&tail[tail.len() - 2000..]) < 2e-4);
    let (_, rest, silent) = timed(1.0);
    assert!(silent);
    assert!(rest[rest.len() - 2000..].iter().all(|x| *x == 0.0));
}

#[test]
fn a_long_silent_clip_after_a_note_does_not_slow_down() {
    let mut synth = Synth::new(RATE);
    synth.play(
        Sound::Note(Note {
            decay: 0.1,
            ..note(Voice::String, 440.0)
        }),
        Owner::Host,
    );
    synth.play(
        Sound::Clip {
            clip: Arc::new(AudioClip {
                sample_rate: 8000,
                samples: vec![0.0; 8000 * 25],
            }),
            gain: 1.0,
        },
        Owner::Host,
    );
    render(&mut synth, 1.0);
    let mut timed = || {
        let start = Instant::now();
        render(&mut synth, 1.0);
        start.elapsed()
    };
    let early = timed();
    for _ in 0..18 {
        timed();
    }
    assert!(timed() < early * 4);
}

#[test]
fn a_clip_is_played_at_its_own_speed_and_released() {
    let samples = (0..8000)
        .map(|i| (TAU * 500.0 * i as f32 / 16_000.0).sin() * 0.4)
        .collect();
    let clip = Arc::new(AudioClip {
        sample_rate: 16_000,
        samples,
    });
    let mut synth = Synth::new(RATE);
    synth.play(
        Sound::Clip {
            clip: clip.clone(),
            gain: 1.0,
        },
        Owner::Host,
    );
    let out = left(&render(&mut synth, 1.0));
    let sound = &out[2400..21_600];
    assert!((component(sound, 500.0) - 0.4).abs() < 0.01);
    assert!((pitch_near(sound, 500.0) - 500.0).abs() < 0.5);
    assert!(peak(&out[24_200..]) < 1e-3, "half a second is over");
    assert_eq!(Arc::strong_count(&clip), 1);
    assert!(synth.silent());
}

#[test]
fn odd_values_give_ordinary_sound() {
    let odd = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -1.0,
        0.0,
        1e30,
        1e-30,
    ];
    for rate in [0, 8000, 44_100, 192_000] {
        let mut synth = Synth::new(rate);
        for voice in [Voice::String, Voice::Bell, Voice::Sine] {
            for x in odd {
                for note in [
                    Note {
                        pitch: x,
                        ..note(voice, 1.0)
                    },
                    Note {
                        gain: x,
                        ..note(voice, 440.0)
                    },
                    Note {
                        pan: x,
                        ..note(voice, 440.0)
                    },
                    Note {
                        decay: x,
                        ..note(voice, 440.0)
                    },
                    Note {
                        bright: x,
                        ..note(voice, 440.0)
                    },
                ] {
                    synth.play(Sound::Note(note), Owner::Host);
                }
                let mut out = [0.0; 77];
                synth.render(&mut out);
                assert!(out.iter().all(|x| x.abs() <= 1.0), "{voice:?} {x}");
            }
        }
        for (sample_rate, samples) in [
            (0, vec![1.0]),
            (44_100, vec![]),
            (1, vec![0.5]),
            (u32::MAX, vec![0.5; 100]),
            (44_100, vec![f32::NAN, f32::INFINITY, 1e38]),
        ] {
            let clip = Arc::new(AudioClip {
                sample_rate,
                samples,
            });
            synth.play(Sound::Clip { clip, gain: 1.0 }, Owner::Host);
            let mut out = [0.0; 999];
            synth.render(&mut out);
            assert!(out.iter().all(|x| x.abs() <= 1.0), "{sample_rate}");
        }
    }
}

#[test]
fn the_size_of_the_pieces_does_not_change_the_sound() {
    let whole = play(note(Voice::String, 330.0), 0.1);
    let mut synth = Synth::new(RATE);
    synth.play(Sound::Note(note(Voice::String, 330.0)), Owner::Host);
    let mut pieces = Vec::new();
    while pieces.len() < whole.len() * 2 {
        let mut piece = [0.0; 14];
        synth.render(&mut piece);
        pieces.extend_from_slice(&piece);
    }
    assert_eq!(left(&pieces)[..whole.len()], whole);
}

#[test]
#[ignore = "writes the instrument demo to HANDOS_INSTRUMENT_WAV"]
fn render_the_instrument_demo() {
    let path = std::env::var_os("HANDOS_INSTRUMENT_WAV").unwrap();
    let mut synth = Synth::new(RATE);
    let mut phrase = Vec::new();
    let mut at = 0;
    let mut play_at = |ms: usize, note| {
        let next = ms * RATE as usize / 1000;
        phrase.resize(next * 2, 0.0);
        synth.render(&mut phrase[at * 2..]);
        at = next;
        synth.play(Sound::Note(note), Owner::Host);
    };
    let pitch = |midi: i32| 440.0 * ((midi - 69) as f32 / 12.0).exp2();

    for (i, midi) in [60, 63, 65, 67, 70, 72, 75].into_iter().enumerate() {
        let i_pan = [-0.75, 0.45, -0.5, 0.65, -0.35, 0.3, 0.75][i];
        play_at(
            100 + i * 320,
            Note {
                gain: 0.69 + i as f32 * 0.025,
                pan: i_pan,
                decay: 1.6,
                bright: 0.43 + i as f32 * 0.045,
                ..note(Voice::String, pitch(midi))
            },
        );
    }
    for (midi, pan) in [(48, -0.7), (55, -0.35), (63, 0.1), (70, 0.65)] {
        play_at(
            2460,
            Note {
                gain: 0.78,
                pan,
                decay: 2.4,
                bright: 0.54,
                ..note(Voice::String, pitch(midi))
            },
        );
    }
    for (ms, midi, pan) in [(3620, 79, -0.55), (4040, 75, 0.55), (4480, 72, 0.0)] {
        play_at(
            ms,
            Note {
                gain: 0.65,
                pan,
                decay: 1.7,
                bright: 0.4,
                ..note(Voice::Bell, pitch(midi))
            },
        );
    }
    phrase.resize(RATE as usize * 8 * 2, 0.0);
    synth.render(&mut phrase[at * 2..]);
    assert!(synth.silent());
    std::fs::write(path, crate::wav::encode(RATE, 2, &phrase)).unwrap();
}

#[test]
fn a_silenced_owner_fades_out_and_the_others_play_on() {
    let process = |process| Owner::Process {
        generation: 1,
        process,
    };
    let clip = |hz: f32| {
        let wave = |i| 0.3 * (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin();
        Sound::Clip {
            clip: Arc::new(AudioClip {
                sample_rate: RATE,
                samples: (0..10 * RATE).map(wave).collect(),
            }),
            gain: 1.0,
        }
    };
    let steady = |hz| {
        Sound::Note(Note {
            decay: 20.0,
            ..note(Voice::Sine, hz)
        })
    };
    let mut synth = Synth::new(RATE);
    synth.play(clip(500.0), process(1));
    synth.play(clip(900.0), process(2));
    synth.play(steady(1300.0), process(1));
    synth.play(steady(1700.0), Owner::Generation(2));
    let heard = |synth: &mut Synth| {
        render(synth, 0.3); // fades, and the room's answer
        let samples = left(&render(synth, 0.3));
        [500.0, 900.0, 1300.0, 1700.0].map(|hz| component(&samples, hz) > 0.02)
    };
    assert_eq!(heard(&mut synth), [true; 4]);

    // A process takes its clip along, and its note rings out.
    synth.silence(process(1));
    assert_eq!(heard(&mut synth), [false, true, true, true]);
    // What has not begun yet never does.
    synth.play(clip(500.0), process(1));
    synth.silence(process(1));
    assert_eq!(heard(&mut synth), [false, true, true, true]);

    // Scripts that are replaced take everything along, their processes' sounds included.
    synth.silence(Owner::Generation(1));
    assert_eq!(heard(&mut synth), [false, false, false, true]);
}

#[test]
fn silence_comes_without_a_click() {
    let mut synth = Synth::new(RATE);
    synth.play(
        Sound::Clip {
            clip: Arc::new(AudioClip {
                sample_rate: RATE,
                samples: vec![0.4; RATE as usize],
            }),
            gain: 1.0,
        },
        Owner::Generation(1),
    );
    let before = left(&render(&mut synth, 0.1));
    synth.silence(Owner::Generation(1));
    let after = left(&render(&mut synth, 0.1));
    let level = *before.last().unwrap();
    assert!(level > 0.2, "{level}");
    let steps = after.windows(2).map(|pair| (pair[1] - pair[0]).abs());
    let steepest = steps.fold((after[0] - level).abs(), f32::max);
    assert!(steepest < 0.01, "{steepest}");
    assert!(peak(&after[4000..]) < 0.01, "{}", peak(&after[4000..]));
}
