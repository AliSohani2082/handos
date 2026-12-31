//! One plucked string: an extended Karplus–Strong loop.
//!
//! A string moves in two planes at once, and slightly differently in each. Two loops with almost
//! the same pitch and different decays give the slow shimmer that a single one lacks.

use std::f64::consts::{PI, TAU};

/// What a pluck sounds like, already within sane limits.
#[derive(Clone, Copy, Debug)]
pub struct Pluck {
    pub hz: f64,
    /// Seconds until the fundamental has fallen by 60 dB.
    pub decay: f64,
    /// 0..=1.
    pub bright: f64,
}

/// The second plane: louder means more shimmer, but a less certain pitch.
const SECOND_LEVEL: f32 = 0.3;
const SECOND_DETUNE: f64 = 1.0006;
const SECOND_DECAY: f64 = 0.55;

/// The loudness every pluck starts with, before its gain.
const LEVEL: f32 = 0.15;
const PEAK: f32 = 0.55;

pub struct PluckedString {
    planes: [Loop; 2],
}

impl PluckedString {
    /// Reserves memory for the lowest pitch, so that plucking allocates nothing.
    pub fn new(longest: usize) -> Self {
        Self {
            planes: [Loop::new(longest), Loop::new(longest)],
        }
    }

    pub fn pluck(&mut self, rate: f64, pluck: Pluck, random: &mut Random) {
        let [first, second] = &mut self.planes;
        first.tune(rate, pluck);
        second.tune(
            rate,
            Pluck {
                hz: pluck.hz * SECOND_DETUNE,
                decay: pluck.decay * SECOND_DECAY,
                ..pluck
            },
        );
        excite(first.active(), rate, pluck, random);
        let source = first.active();
        let last = source.len() - 1;
        for (i, sample) in second.active().iter_mut().enumerate() {
            *sample = source[i.min(last)] * SECOND_LEVEL;
        }
    }

    /// The next sample of both planes.
    pub fn next(&mut self) -> [f32; 2] {
        [self.planes[0].next(), self.planes[1].next()]
    }
}

/// Fills one period with the shape a finger leaves on the string.
fn excite(period: &mut [f32], rate: f64, pluck: Pluck, random: &mut Random) {
    let len = period.len();
    // A plectrum's corner, roughened by the skin.
    for sample in period.iter_mut() {
        *sample = random.next() * 0.22;
    }
    period[0] += (len as f32).sqrt() * 0.5;

    // Plucked at a fraction of its length, a string lacks the partials with a node there. Bright
    // plucks are closer to the end. Every pluck lands a little elsewhere.
    let place = 0.27 - 0.15 * pluck.bright + 0.012 * f64::from(random.next());
    let offset = ((len as f64 * place).round() as usize).clamp(1, len - 1);
    // Taking the difference around the circle also removes any constant part. It is done in place
    // by following each cycle of the rotation.
    subtract_rotated(period, offset);

    // A soft fingertip has no sharp corner. Twice around the circle settles the filter.
    let cutoff = (700.0 * (pluck.bright * 4.2).exp2()).clamp(pluck.hz * 1.5, rate * 0.45);
    let keep = (-TAU * cutoff / rate).exp() as f32;
    for _ in 0..2 {
        let mut state = 0.0;
        for round in 0..3 {
            for sample in period.iter_mut() {
                state = *sample + (state - *sample) * keep;
                if round == 2 {
                    *sample = state;
                }
            }
        }
    }

    let sum: f32 = period.iter().sum();
    let mean = sum / len as f32;
    let (mut power, mut peak) = (0.0_f32, 0.0_f32);
    for sample in period.iter_mut() {
        *sample -= mean;
        power += *sample * *sample;
        peak = peak.max(sample.abs());
    }
    let rms = (power / len as f32).sqrt();
    let scale = (LEVEL / rms.max(1e-9)).min(PEAK / peak.max(1e-9));
    for sample in period {
        *sample *= scale;
    }
}

/// `x[i] -= x[i - offset]`, with indices taken around the circle.
fn subtract_rotated(x: &mut [f32], offset: usize) {
    let len = x.len();
    let (mut a, mut b) = (len, offset);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    for start in 0..a {
        let first = x[start];
        let mut i = start;
        loop {
            let from = (i + len - offset) % len;
            let value = if from == start { first } else { x[from] };
            x[i] -= value;
            i = from;
            if i == start {
                break;
            }
        }
    }
}

/// A delay line one period long, fed back through a low-pass (high partials die first) and an
/// all-pass (the fraction of a sample that is missing to the right pitch).
struct Loop {
    line: Box<[f32]>,
    len: usize,
    at: usize,
    gain: f32,
    damping: f32,
    low: f32,
    tuning: f32,
    all_in: f32,
    all_out: f32,
}

impl Loop {
    fn new(longest: usize) -> Self {
        Self {
            line: vec![0.0; longest.max(4)].into(),
            len: 4,
            at: 0,
            gain: 0.0,
            damping: 0.0,
            low: 0.0,
            tuning: 0.0,
            all_in: 0.0,
            all_out: 0.0,
        }
    }

    fn active(&mut self) -> &mut [f32] {
        &mut self.line[..self.len]
    }

    fn tune(&mut self, rate: f64, pluck: Pluck) {
        let omega = TAU * pluck.hz / rate;
        // Partials around 5 kHz fade this much sooner than the fundamental.
        let high = 5000.0_f64.max(3.0 * pluck.hz).min(0.4 * rate);
        let high_decay = pluck.decay * 0.05 * 10.0_f64.powf(pluck.bright);
        let per_round = |decay: f64| (-3.0 * std::f64::consts::LN_10 / (pluck.hz * decay)).exp();
        let wanted = per_round(high_decay) / per_round(pluck.decay);
        let omega_high = (TAU * high / rate).min(PI);
        let ratio = |a: f64| magnitude(a, omega_high) / magnitude(a, omega);
        let fundamental = per_round(pluck.decay);
        let (mut least, mut most) = (0.0, 0.95);
        for _ in 0..24 {
            let middle = 0.5 * (least + most);
            // Leave enough gain at the fundamental to reach its decay without amplifying DC.
            if ratio(middle) > wanted && magnitude(middle, omega) * 0.99999 > fundamental {
                least = middle;
            } else {
                most = middle;
            }
        }
        let damping = 0.5 * (least + most);
        // Below 1 at every frequency, or the string would never stop.
        let gain = (fundamental / magnitude(damping, omega)).min(0.99999);

        // The delay of the low-pass at the fundamental, in samples.
        let low_delay = (damping * omega.sin()).atan2(1.0 - damping * omega.cos()) / omega;
        let wanted = rate / pluck.hz - low_delay;
        let len = ((wanted - 0.3).floor() as usize).clamp(3, self.line.len());
        let fraction = (wanted - len as f64).clamp(0.05, 1.95);
        self.tuning = (((1.0 - fraction) * omega / 2.0).sin()
            / ((1.0 + fraction) * omega / 2.0).sin()) as f32;
        self.len = len;
        self.at = 0;
        self.gain = (gain * (1.0 - damping)) as f32;
        self.damping = damping as f32;
        (self.low, self.all_in, self.all_out) = (0.0, 0.0, 0.0);
    }

    #[inline]
    fn next(&mut self) -> f32 {
        let out = self.line[self.at];
        self.low = out * self.gain + self.low * self.damping;
        let fed_back = self.tuning * (self.low - self.all_out) + self.all_in;
        self.all_in = self.low;
        self.all_out = fed_back;
        self.line[self.at] = fed_back;
        self.at += 1;
        if self.at == self.len {
            self.at = 0;
        }
        out
    }
}

/// The gain of the one-pole low-pass `(1 - a) / (1 - a z⁻¹)`.
fn magnitude(a: f64, omega: f64) -> f64 {
    (1.0 - a) / (1.0 - 2.0 * a * omega.cos() + a * a).sqrt()
}

/// A small noise source (xorshift): the same notes always render the same sound.
pub struct Random(u32);

impl Random {
    pub fn new() -> Self {
        Self(0x9E37_79B9)
    }

    /// In -1..1.
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as i32 as f32 / 2_147_483_648.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rotated_difference_matches_its_definition() {
        for (len, offset) in [(7, 3), (8, 2), (12, 8), (5, 4), (2, 1)] {
            let x: Vec<f32> = (0..len).map(|i| (i * i) as f32).collect();
            let mut y = x.clone();
            subtract_rotated(&mut y, offset);
            for i in 0..len {
                assert_eq!(
                    y[i],
                    x[i] - x[(i + len - offset) % len],
                    "{len} {offset} {i}"
                );
            }
        }
    }

    #[test]
    fn the_fundamental_falls_by_60_db_in_the_decay_time() {
        const RATE: f64 = 48_000.0;
        let mut string = PluckedString::new(4000);
        for (hz, decay) in [
            (65.4, 3.0),
            (110.0, 1.0),
            (440.0, 2.0),
            (1760.0, 0.6),
            (2093.0, 6.0),
        ] {
            for bright in [0.1, 0.5, 1.0] {
                let pluck = Pluck { hz, decay, bright };
                string.pluck(RATE, pluck, &mut Random::new());
                let sound: Vec<f64> = (0..(RATE * decay) as usize)
                    .map(|_| f64::from(string.next()[0]))
                    .collect();
                let window = (RATE * decay / 10.0) as usize;
                let at = |seconds: f64| {
                    let start = (seconds * RATE) as usize;
                    let (mut re, mut im) = (0.0, 0.0);
                    for (i, x) in sound[start..start + window].iter().enumerate() {
                        let hann = 1.0 - (TAU * i as f64 / window as f64).cos();
                        let angle = TAU * hz * i as f64 / RATE;
                        re += x * hann * angle.cos();
                        im += x * hann * angle.sin();
                    }
                    20.0 * re.hypot(im).log10()
                };
                let measured = -60.0 * 0.7 / (at(0.8 * decay) - at(0.1 * decay));
                assert!(
                    (0.95..1.05).contains(&measured),
                    "{pluck:?}: × {measured:.3}"
                );
            }
        }
    }

    #[test]
    fn no_pluck_grows_louder() {
        let mut string = PluckedString::new(4000);
        let mut random = Random::new();
        for hz in [20.0, 65.0, 440.0, 2093.0, 6000.0] {
            for decay in [0.05, 1.0, 20.0] {
                for bright in [0.0, 0.5, 1.0] {
                    string.pluck(48_000.0, Pluck { hz, decay, bright }, &mut random);
                    let mut peak = [0.0_f32; 2];
                    for half in &mut peak {
                        for _ in 0..12_000 {
                            let [a, b] = string.next();
                            *half = half.max((a + b).abs());
                        }
                    }
                    assert!(peak[0] <= 0.8, "{hz} {decay} {bright}: {peak:?}");
                    assert!(peak[1] <= peak[0] * 1.05, "{hz} {decay} {bright}: {peak:?}");
                }
            }
        }
    }
}
