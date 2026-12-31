//! Band-limited resampling with a windowed sinc.

/// Zero crossings of the sinc on each side.
const ZEROS: usize = 24;
/// Table entries between two zero crossings.
const STEPS: usize = 256;
/// The cut-off as a fraction of the lower sample rate. A little below one half, so the
/// transition band ends where aliasing would begin.
const CUTOFF: f64 = 0.448;
const KAISER_BETA: f64 = 8.0;

/// One side of the symmetric low-pass kernel.
pub struct Kernel(Box<[f32]>);

impl Kernel {
    pub fn new() -> Self {
        let table = (0..=ZEROS * STEPS + 1)
            .map(|i| {
                let t = i as f64 / STEPS as f64;
                let edge = t / ZEROS as f64;
                if edge >= 1.0 {
                    return 0.0;
                }
                let x = std::f64::consts::TAU * CUTOFF * t;
                let sinc = if x == 0.0 { 1.0 } else { x.sin() / x };
                let window =
                    bessel_i0(KAISER_BETA * (1.0 - edge * edge).sqrt()) / bessel_i0(KAISER_BETA);
                (2.0 * CUTOFF * sinc * window) as f32
            })
            .collect();
        Self(table)
    }

    /// Samples on each side that contribute to one output value.
    pub fn reach(scale: f64) -> usize {
        (ZEROS as f64 / scale).ceil() as usize + 1
    }

    /// The signal at `position` (in samples, fractions allowed). `scale` is the output rate over
    /// the input rate, at most 1: when the rate goes down, the filter widens with it. Outside
    /// `samples` there is silence.
    pub fn at(&self, samples: &[f32], position: f64, scale: f64) -> f32 {
        let reach = ZEROS as f64 / scale;
        let first = (position - reach).ceil().max(0.0) as usize;
        let end = ((position + reach).floor() + 1.0).clamp(0.0, samples.len() as f64) as usize;
        let Some(near) = samples.get(first..end) else {
            return 0.0;
        };
        let scale = scale as f32 * STEPS as f32;
        let mut distance = (first as f64 - position) as f32;
        let mut sum = 0.0;
        for sample in near {
            let at = (distance * scale).abs();
            let index = at as usize;
            if let Some([a, b]) = self.0.get(index..index + 2) {
                sum += sample * (a + (b - a) * (at - index as f32));
            }
            distance += 1.0;
        }
        sum * scale / STEPS as f32
    }
}

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    for k in 1..40 {
        let factor = x / (2.0 * f64::from(k));
        term *= factor * factor;
        sum += term;
    }
    sum
}

/// Converts a stream that arrives in pieces.
pub struct Resampler {
    kernel: Kernel,
    /// Input samples per output sample.
    step: f64,
    scale: f64,
    /// Input that later output still needs, and the index of its first sample.
    input: Vec<f32>,
    first: usize,
    received: usize,
    produced: usize,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let (from, to) = (f64::from(from.max(1)), f64::from(to.max(1)));
        Self {
            kernel: Kernel::new(),
            step: from / to,
            scale: (to / from).min(1.0),
            input: Vec::new(),
            first: 0,
            received: 0,
            produced: 0,
        }
    }

    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        self.received += samples.len();
        if self.step == 1.0 {
            out.extend_from_slice(samples);
            return;
        }
        self.input.extend_from_slice(samples);
        let ready = self.received.saturating_sub(Kernel::reach(self.scale));
        self.produce(ready as f64, out);
    }

    /// The rest, as if silence followed.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        if self.step != 1.0 {
            self.produce(self.received as f64, out);
        }
    }

    fn produce(&mut self, until: f64, out: &mut Vec<f32>) {
        loop {
            let position = self.produced as f64 * self.step;
            if position >= until {
                break;
            }
            let local = position - self.first as f64;
            out.push(self.kernel.at(&self.input, local, self.scale));
            self.produced += 1;
        }
        let needed = (self.produced as f64 * self.step) as usize;
        let done = needed
            .saturating_sub(Kernel::reach(self.scale))
            .saturating_sub(self.first)
            .min(self.input.len());
        // Moving the rest costs time, so not for every sample.
        if done > 4096 {
            self.input.drain(..done);
            self.first += done;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f32, seconds: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .map(|i| (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin() * 0.5)
            .collect()
    }

    fn convert(samples: &[f32], from: u32, to: u32, piece: usize) -> Vec<f32> {
        let mut resampler = Resampler::new(from, to);
        let mut out = Vec::new();
        for piece in samples.chunks(piece) {
            resampler.push(piece, &mut out);
        }
        resampler.finish(&mut out);
        out
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn a_tone_keeps_its_shape_and_its_place_in_time() {
        for (from, to) in [
            (48_000, 16_000),
            (44_100, 16_000),
            (16_000, 48_000),
            (44_100, 48_000),
        ] {
            let out = convert(&tone(from, 440.0, 1.0), from, to, 256);
            assert!(out.len().abs_diff(to as usize) <= 1, "{from} → {to}");
            let error: Vec<f32> = out
                .iter()
                .zip(tone(to, 440.0, 1.0))
                .map(|(a, b)| a - b)
                .collect();
            let middle = to as usize / 10..to as usize * 9 / 10;
            assert!(rms(&error[middle]) < 1e-3, "{from} → {to}");
        }
    }

    #[test]
    fn what_the_lower_rate_cannot_hold_is_removed_instead_of_folded_back() {
        let out = convert(&tone(48_000, 11_000.0, 1.0), 48_000, 16_000, 480);
        assert!(rms(&out[1000..15_000]) < 1e-3);
        let kept = convert(&tone(48_000, 6_000.0, 1.0), 48_000, 16_000, 480);
        assert!(rms(&kept[1000..15_000]) > 0.33);
    }

    #[test]
    fn the_pieces_do_not_matter() {
        let input = tone(44_100, 1234.0, 0.5);
        let whole = convert(&input, 44_100, 16_000, input.len());
        assert_eq!(convert(&input, 44_100, 16_000, 7), whole);
    }

    #[test]
    fn the_same_rate_and_no_input_are_fine() {
        assert_eq!(convert(&[0.1, 0.2], 16_000, 16_000, 1), [0.1, 0.2]);
        assert!(convert(&[], 48_000, 16_000, 1).is_empty());
        assert_eq!(Kernel::new().at(&[], 3.0, 1.0), 0.0);
        assert_eq!(Kernel::new().at(&[1.0], 1e9, 1.0), 0.0);
        assert_eq!(Kernel::new().at(&[1.0], f64::NAN, 1.0), 0.0);
    }
}
