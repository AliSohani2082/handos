//! The instrument: turns notes and clips into a stereo signal.
//!
//! It is pure: no device, no clock, no threads, and nothing is allocated after [`Synth::new`], so
//! it can run inside an audio callback and can render the soundtrack of a video just as well.

use std::{
    collections::VecDeque,
    f32::consts::{FRAC_PI_4, TAU},
    sync::Arc,
};

use handos_model::{
    Owner,
    service::{AudioClip, Note, Sound, Voice},
};

use super::{
    resample::Kernel,
    reverb::Reverb,
    string::{Pluck, PluckedString, Random},
};

/// Voices that sound at the same time.
const VOICES: usize = 32;
/// More slots than voices: a stolen voice fades out while its successor already plays.
const SLOTS: usize = VOICES + 8;
const WAITING: usize = 64;
/// Frames that are computed together.
const BLOCK: usize = 32;

const LOWEST_HZ: f32 = 20.0;
const HIGHEST_HZ: f32 = 8000.0;
/// A note ends for good after this many times its decay: 72 dB down.
const LIFE: f32 = 1.2;
/// Frames over which a voice disappears at the end of its life.
const LAST_FADE: usize = 128;
const STEAL_SECONDS: f32 = 0.005;
/// Over which a sound ends whose owner is gone.
const SILENCE_SECONDS: f32 = 0.06;
/// The same string plucked again stops its old vibration.
const DAMP_SECONDS: f32 = 0.04;
/// Quieter notes and clips cannot be heard.
const INAUDIBLE: f32 = 1e-4;

const REVERB_LEVEL: f32 = 0.16;
const TONE_LEVEL: f32 = 0.35;
/// Frequencies, resonances and levels of the instrument's body.
const BODY: [(f32, f32, f32); 4] = [
    (104.0, 9.0, 0.16),
    (212.0, 8.0, 0.14),
    (418.0, 7.0, 0.10),
    (760.0, 6.0, 0.06),
];

/// Partials of a struck bar, the friendliest of the bells: frequency ratio, level, share of the
/// decay. The two lowest beat slowly against each other.
const BELL: [(f32, f32, f32); 7] = [
    (1.0, 1.0, 1.0),
    (1.0021, 0.35, 0.8),
    (2.0, 0.16, 0.6),
    (2.756, 0.48, 0.5),
    (5.404, 0.26, 0.28),
    (8.933, 0.13, 0.15),
    (13.34, 0.06, 0.08),
];

pub struct Synth {
    rate: f32,
    slots: Vec<Slot>,
    waiting: VecDeque<(Sound, Owner)>,
    kernel: Kernel,
    random: Random,
    /// Two channels of each body resonance.
    body: [[Resonance; 2]; BODY.len()],
    reverb: Reverb,
    limiter: Limiter,
    /// The finished block and how many of its samples were handed out.
    block: [f32; 2 * BLOCK],
    given: usize,
    /// Frames without a voice or an audible echo.
    quiet: usize,
    resting: bool,
    started: u64,
}

struct Slot {
    kind: Kind,
    owner: Owner,
    string: PluckedString,
    partials: [Partial; BELL.len()],
    /// Tells which voice is the oldest.
    order: u64,
    hz: f32,
    /// Channel gains, for the string's two planes or for everything else in the first.
    pan: [[f32; 2]; 2],
    gain: f32,
    /// Roughly how loud the voice still is; it falls by `fall` every frame.
    level: f32,
    fall: f32,
    rise: Ramp,
    /// Frames left.
    life: usize,
    fade: usize,
}

enum Kind {
    Free,
    String,
    /// Uses the first so many partials.
    Tone(usize),
    Clip {
        clip: Arc<AudioClip>,
        position: f64,
        step: f64,
    },
}

/// Goes from 0 to 1 at the start of a sound.
#[derive(Clone, Copy, Default)]
struct Ramp {
    at: f32,
    step: f32,
}

impl Ramp {
    fn new(frames: f32) -> Self {
        Self {
            at: 0.0,
            step: 1.0 / frames.max(1.0),
        }
    }

    fn next(&mut self) -> f32 {
        let x = self.at;
        self.at = (x + self.step).min(1.0);
        x * x * (3.0 - 2.0 * x)
    }
}

/// A decaying sine wave, turned on by one step per frame.
#[derive(Clone, Copy, Default)]
struct Partial {
    x: f32,
    y: f32,
    cos: f32,
    sin: f32,
}

impl Partial {
    fn new(rate: f32, hz: f32, level: f32, decay: f32) -> Self {
        let (sin, cos) = (f64::from(TAU * hz / rate)).sin_cos();
        let shrink = f64::from(fall(rate, decay));
        Self {
            x: level,
            y: 0.0,
            cos: (cos * shrink) as f32,
            sin: (sin * shrink) as f32,
        }
    }

    /// Stops a partial that has faded away, before its numbers become so small that they slow
    /// the processor down.
    fn rest(&mut self) {
        if self.x.abs() + self.y.abs() < 1e-9 {
            (self.x, self.y) = (0.0, 0.0);
        }
    }

    fn next(&mut self) -> f32 {
        let out = self.y;
        (self.x, self.y) = (
            self.x * self.cos - self.y * self.sin,
            self.x * self.sin + self.y * self.cos,
        );
        out
    }
}

/// The factor per frame that takes 60 dB in `decay` seconds.
fn fall(rate: f32, decay: f32) -> f32 {
    (-3.0 * std::f32::consts::LN_10 / (rate * decay)).exp()
}

/// `value` within its limits; the default when it is not a number.
fn sane(value: f32, least: f32, most: f32, default: f32) -> f32 {
    if value.is_nan() {
        default
    } else {
        value.clamp(least, most)
    }
}

fn equal_power(pan: f32) -> [f32; 2] {
    let angle = (pan.clamp(-1.0, 1.0) + 1.0) * FRAC_PI_4;
    [angle.cos(), angle.sin()]
}

impl Synth {
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.clamp(8000, 384_000) as f32;
        let longest = (rate / LOWEST_HZ) as usize + 2;
        let slots = (0..SLOTS)
            .map(|_| Slot {
                kind: Kind::Free,
                owner: Owner::Host,
                string: PluckedString::new(longest),
                partials: Default::default(),
                order: 0,
                hz: 0.0,
                pan: [[0.0; 2]; 2],
                gain: 0.0,
                level: 0.0,
                fall: 1.0,
                rise: Ramp::default(),
                life: 0,
                fade: 0,
            })
            .collect();
        Self {
            rate,
            slots,
            waiting: VecDeque::with_capacity(WAITING),
            kernel: Kernel::new(),
            random: Random::new(),
            body: BODY.map(|(hz, q, _)| [Resonance::new(rate, hz, q); 2]),
            reverb: Reverb::new(rate),
            limiter: Limiter::new(rate),
            block: [0.0; 2 * BLOCK],
            given: 2 * BLOCK,
            quiet: 0,
            resting: true,
            started: 0,
        }
    }

    /// Starts a sound with the next rendered block. Odd values are brought into range; a sound
    /// that nobody could hear is ignored.
    pub fn play(&mut self, sound: Sound, owner: Owner) {
        let audible = match &sound {
            Sound::Note(note) => note.gain > INAUDIBLE && !note.pitch.is_nan(),
            Sound::Clip { clip, gain } => {
                *gain > INAUDIBLE && !clip.samples.is_empty() && clip.sample_rate > 0
            }
        };
        if audible && self.waiting.len() < WAITING {
            self.waiting.push_back((sound, owner));
        }
    }

    /// Fades out what `owner` plays: the clips of a process, whose notes ring out, or everything
    /// of a generation.
    pub fn silence(&mut self, owner: Owner) {
        let ends = |clip: bool, of: Owner| match owner {
            Owner::Process { .. } => clip && of == owner,
            Owner::Host | Owner::Generation(_) => of.generation() == owner.generation(),
        };
        self.waiting
            .retain(|(sound, of)| !ends(matches!(sound, Sound::Clip { .. }), *of));
        let frames = (self.rate * SILENCE_SECONDS) as usize;
        for slot in &mut self.slots {
            let clip = match slot.kind {
                Kind::Free => continue,
                Kind::Clip { .. } => true,
                Kind::String | Kind::Tone(_) => false,
            };
            if slot.fade == 0 && ends(clip, slot.owner) {
                slot.fade_out(frames);
            }
        }
    }

    /// Nothing is playing and the last echo is gone.
    pub fn silent(&self) -> bool {
        self.resting && self.waiting.is_empty() && self.given == self.block.len()
    }

    /// Fills `out` with interleaved left and right samples in -1..=1.
    pub fn render(&mut self, out: &mut [f32]) {
        let mut out = out;
        while !out.is_empty() {
            if self.given == self.block.len() {
                self.render_block();
                self.given = 0;
            }
            let ready = &self.block[self.given..];
            let len = ready.len().min(out.len());
            let (now, later) = out.split_at_mut(len);
            now.copy_from_slice(&ready[..len]);
            self.given += len;
            out = later;
        }
    }

    fn render_block(&mut self) {
        self.start_waiting();
        if self.resting {
            self.block.fill(0.0);
            return;
        }
        let mut strings = [[0.0_f32; 2]; BLOCK];
        let mut tones = [[0.0_f32; 2]; BLOCK];
        let mut clips = [[0.0_f32; 2]; BLOCK];
        let mut playing = false;
        for i in 0..self.slots.len() {
            let slot = &mut self.slots[i];
            let bus = match slot.kind {
                Kind::Free => continue,
                Kind::String => &mut strings,
                Kind::Tone(_) => &mut tones,
                Kind::Clip { .. } => &mut clips,
            };
            playing = true;
            if slot.render(bus, &self.kernel) {
                self.free(i);
            }
        }

        let mut mixed = [[0.0_f32; 2]; BLOCK];
        let mut room = 0.0_f32;
        for frame in 0..BLOCK {
            let mut dry = strings[frame];
            for (modes, (_, _, level)) in self.body.iter_mut().zip(BODY) {
                for side in 0..2 {
                    dry[side] += modes[side].next(strings[frame][side]) * level;
                }
            }
            dry[0] += tones[frame][0];
            dry[1] += tones[frame][1];
            let wet = self.reverb.next(dry);
            for side in 0..2 {
                room = room.max(wet[side].abs());
                mixed[frame][side] = dry[side] + wet[side] * REVERB_LEVEL + clips[frame][side];
            }
        }
        self.limiter.run(&mixed, &mut self.block);

        self.quiet = if playing || room > INAUDIBLE {
            0
        } else {
            self.quiet + BLOCK
        };
        if self.quiet > Reverb::longest(self.rate) {
            self.resting = true;
            self.quiet = 0;
            self.reverb.clear();
            self.limiter = Limiter::new(self.rate);
            self.body.iter_mut().flatten().for_each(Resonance::clear);
        }
    }

    fn start_waiting(&mut self) {
        while !self.waiting.is_empty() {
            let Some(free) = self.make_room() else {
                return;
            };
            if let Some((sound, owner)) = self.waiting.pop_front() {
                self.slots[free].owner = owner;
                self.start(free, sound);
                self.resting = false;
            }
        }
    }

    /// A free slot. When all voices are in use, the quietest one (of equally quiet ones the
    /// oldest) begins to fade out. `None`: wait for a fade to end.
    fn make_room(&mut self) -> Option<usize> {
        let free = self
            .slots
            .iter()
            .position(|slot| matches!(slot.kind, Kind::Free))?;
        let sounding = |slot: &&mut Slot| !matches!(slot.kind, Kind::Free) && slot.fade == 0;
        if self.slots.iter_mut().filter(sounding).count() >= VOICES
            && let Some(victim) = self
                .slots
                .iter_mut()
                .filter(sounding)
                .min_by(|a, b| a.level.total_cmp(&b.level).then(a.order.cmp(&b.order)))
        {
            victim.fade_out((self.rate * STEAL_SECONDS) as usize);
        }
        Some(free)
    }

    fn start(&mut self, at: usize, sound: Sound) {
        let rate = self.rate;
        self.started += 1;
        let order = self.started;
        match sound {
            Sound::Note(note) => {
                let hz = sane(note.pitch, LOWEST_HZ, HIGHEST_HZ.min(rate * 0.28), 440.0);
                if note.voice == Voice::String {
                    let damp = (rate * DAMP_SECONDS) as usize;
                    for slot in &mut self.slots {
                        if matches!(slot.kind, Kind::String)
                            && slot.fade == 0
                            && (slot.hz / hz - 1.0).abs() < 0.01
                        {
                            slot.fade_out(damp);
                        }
                    }
                }
                let slot = &mut self.slots[at];
                slot.order = order;
                slot.note(rate, hz, note, &mut self.random);
            }
            Sound::Clip { clip, gain } => {
                let step = f64::from(clip.sample_rate) / f64::from(rate);
                let frames = clip.samples.len() as f64 / step;
                let slot = &mut self.slots[at];
                slot.order = order;
                slot.hz = 0.0;
                slot.gain = sane(gain, 0.0, 4.0, 0.0);
                slot.level = slot.gain;
                slot.fall = 1.0;
                slot.pan[0] = [1.0, 1.0];
                slot.rise = Ramp::new(rate * 0.002);
                slot.life = frames as usize + 1;
                slot.fade = 0;
                slot.kind = Kind::Clip {
                    clip,
                    position: 0.0,
                    step,
                };
            }
        }
    }

    fn free(&mut self, at: usize) {
        self.slots[at].kind = Kind::Free;
    }
}

impl Slot {
    fn note(&mut self, rate: f32, hz: f32, note: Note, random: &mut Random) {
        let decay = sane(note.decay, 0.05, 20.0, 1.0);
        let bright = sane(note.bright, 0.0, 1.0, 0.5);
        let pan = sane(note.pan, -1.0, 1.0, 0.0);
        self.hz = hz;
        self.gain = sane(note.gain, 0.0, 1.0, 0.0);
        self.level = self.gain;
        self.life = (rate * decay * LIFE) as usize;
        self.fade = 0;
        self.fall = fall(rate, decay);
        match note.voice {
            Voice::String => {
                let pluck = Pluck {
                    hz: hz.into(),
                    decay: decay.into(),
                    bright: bright.into(),
                };
                self.string.pluck(rate.into(), pluck, random);
                self.rise = Ramp::new(rate * 0.0012);
                // The two planes stand a little apart.
                let apart = if pan > 0.0 { -0.35 } else { 0.35 };
                self.pan = [equal_power(pan), equal_power(pan + apart)];
                self.kind = Kind::String;
            }
            Voice::Bell => {
                let mut used = 0;
                for (index, (ratio, level, share)) in BELL.into_iter().enumerate() {
                    if hz * ratio > rate * 0.45 {
                        break;
                    }
                    // Bright mallets are hard: they wake the high partials.
                    let level = if index < 2 {
                        level
                    } else {
                        level * (0.3 + 1.4 * bright)
                    };
                    self.partials[index] =
                        Partial::new(rate, hz * ratio, level * TONE_LEVEL, decay * share);
                    used += 1;
                }
                self.rise = Ramp::new(rate * 0.0015);
                self.pan[0] = equal_power(pan);
                self.kind = Kind::Tone(used);
            }
            Voice::Sine => {
                self.partials[0] = Partial::new(rate, hz, TONE_LEVEL, decay);
                self.rise = Ramp::new(rate * 0.012);
                self.pan[0] = equal_power(pan);
                self.kind = Kind::Tone(1);
            }
        }
    }

    fn fade_out(&mut self, frames: usize) {
        if self.life > LAST_FADE {
            self.life = self.life.min(frames.max(1));
            self.fade = self.life;
        } else {
            self.fade = LAST_FADE;
        }
    }

    /// Adds one block to `bus`. `true`: the voice has ended.
    fn render(&mut self, bus: &mut [[f32; 2]; BLOCK], kernel: &Kernel) -> bool {
        // Every end is a fade: over the last frames of the life a voice has left.
        let fade = if self.fade > 0 { self.fade } else { LAST_FADE } as f32;
        for frame in bus {
            if self.life == 0 {
                return true;
            }
            let shape = self.gain * self.rise.next() * (self.life as f32 / fade).min(1.0);
            self.life -= 1;
            match &mut self.kind {
                Kind::Free => return true,
                Kind::String => {
                    let planes = self.string.next();
                    for (plane, pan) in planes.into_iter().zip(self.pan) {
                        frame[0] += plane * shape * pan[0];
                        frame[1] += plane * shape * pan[1];
                    }
                }
                Kind::Tone(used) => {
                    let sum: f32 = self.partials[..*used].iter_mut().map(Partial::next).sum();
                    frame[0] += sum * shape * self.pan[0][0];
                    frame[1] += sum * shape * self.pan[0][1];
                }
                Kind::Clip {
                    clip,
                    position,
                    step,
                } => {
                    let value = kernel.at(&clip.samples, *position, (1.0 / *step).min(1.0));
                    *position += *step;
                    // A clip may hold anything; the room must never hear NaN.
                    let value = if value.is_finite() { value } else { 0.0 };
                    frame[0] += value * shape * self.pan[0][0];
                    frame[1] += value * shape * self.pan[0][1];
                }
            }
        }
        self.level *= self.fall.powi(BLOCK as i32);
        self.partials.iter_mut().for_each(Partial::rest);
        self.life == 0
    }
}

/// A band-pass filter with a peak gain of 1.
#[derive(Clone, Copy)]
struct Resonance {
    b0: f32,
    a1: f32,
    a2: f32,
    s1: f32,
    s2: f32,
}

impl Resonance {
    fn new(rate: f32, hz: f32, q: f32) -> Self {
        let (sin, cos) = (TAU * hz / rate).sin_cos();
        let alpha = sin / (2.0 * q);
        let scale = 1.0 / (1.0 + alpha);
        Self {
            b0: alpha * scale,
            a1: -2.0 * cos * scale,
            a2: (1.0 - alpha) * scale,
            s1: 0.0,
            s2: 0.0,
        }
    }

    fn next(&mut self, input: f32) -> f32 {
        // The offset keeps the state away from numbers that slow the processor down.
        let input = input + 1e-18;
        let out = self.b0 * input + self.s1;
        self.s1 = self.s2 - self.a1 * out;
        self.s2 = -self.b0 * input - self.a2 * out;
        out
    }

    fn clear(&mut self) {
        (self.s1, self.s2) = (0.0, 0.0);
    }
}

/// Turns loud passages down before they clip. It looks one block ahead, so the gain is already
/// low enough when a peak arrives and never has to jump.
struct Limiter {
    held: [[f32; 2]; BLOCK],
    /// The gain the held block needs.
    needed: f32,
    gain: f32,
    /// How much of the reduction is given back per block.
    release: f32,
}

impl Limiter {
    /// Up to here nothing is changed.
    const KNEE: f32 = 0.6;
    const CEILING: f32 = 0.97;
    const RELEASE_SECONDS: f32 = 0.12;

    fn new(rate: f32) -> Self {
        Self {
            held: [[0.0; 2]; BLOCK],
            needed: 1.0,
            gain: 1.0,
            release: (BLOCK as f32 / (rate * Self::RELEASE_SECONDS)).min(1.0),
        }
    }

    fn needed(block: &[[f32; 2]; BLOCK]) -> f32 {
        let peak = block.iter().flatten().fold(0.0_f32, |p, x| p.max(x.abs()));
        if peak <= Self::KNEE {
            return 1.0;
        }
        let room = Self::CEILING - Self::KNEE;
        (Self::KNEE + room * ((peak - Self::KNEE) / room).tanh()) / peak
    }

    fn run(&mut self, block: &[[f32; 2]; BLOCK], out: &mut [f32; 2 * BLOCK]) {
        let next = Self::needed(block);
        let target = (self.gain + (1.0 - self.gain) * self.release)
            .min(self.needed)
            .min(next);
        let slope = (target - self.gain) / BLOCK as f32;
        for (i, (frame, out)) in self.held.iter().zip(out.as_chunks_mut::<2>().0).enumerate() {
            let gain = self.gain + slope * i as f32;
            for (sample, out) in frame.iter().zip(out) {
                let value = sample * gain;
                *out = if value.is_finite() {
                    value.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
            }
        }
        self.gain = target;
        self.needed = next;
        self.held = *block;
    }
}

#[cfg(test)]
mod tests;
