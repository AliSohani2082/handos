//! A small room: a feedback delay network of eight lines.

use std::f32::consts::{LN_10, TAU};

const LINES: usize = 8;
/// Mutually prime once they are samples, so the echoes do not pile up.
const LENGTHS_MS: [f32; LINES] = [23.9, 27.1, 31.3, 34.9, 39.7, 43.1, 47.3, 53.9];
/// Smear the attack before it enters the network.
const DIFFUSERS_MS: [[f32; 2]; 2] = [[4.7, 1.9], [5.3, 2.3]];
const DIFFUSION: f32 = 0.6;
/// Seconds until the tail has fallen by 60 dB.
const DECAY: f32 = 1.1;
/// Highs fade sooner, as in a furnished room.
const DAMPING_HZ: f32 = 4500.0;
/// Lows stay dry, or chords turn to mud.
const LOW_CUT_HZ: f32 = 180.0;
/// Far below hearing. Keeps the loops away from numbers so small that the processor slows down.
const FLOOR: f32 = 1e-18;

struct Delay {
    line: Box<[f32]>,
    at: usize,
}

impl Delay {
    fn new(rate: f32, ms: f32) -> Self {
        let len = (rate * ms / 1000.0) as usize | 1;
        Self {
            line: vec![0.0; len.max(3)].into(),
            at: 0,
        }
    }

    fn read(&self) -> f32 {
        self.line[self.at]
    }

    fn write(&mut self, value: f32) {
        self.line[self.at] = value;
        self.at += 1;
        if self.at == self.line.len() {
            self.at = 0;
        }
    }

    /// As an all-pass filter.
    fn diffuse(&mut self, input: f32) -> f32 {
        let delayed = self.read();
        let stored = input + delayed * DIFFUSION;
        self.write(stored);
        delayed - stored * DIFFUSION
    }

    fn clear(&mut self) {
        self.line.fill(0.0);
    }
}

pub struct Reverb {
    lines: [Delay; LINES],
    gains: [f32; LINES],
    diffusers: [[Delay; 2]; 2],
    damping: f32,
    damped: [f32; LINES],
    low_cut: f32,
    lows: [f32; 2],
}

impl Reverb {
    pub fn new(rate: f32) -> Self {
        Self {
            lines: LENGTHS_MS.map(|ms| Delay::new(rate, ms)),
            gains: LENGTHS_MS.map(|ms| (-3.0 * LN_10 * ms / 1000.0 / DECAY).exp()),
            diffusers: DIFFUSERS_MS.map(|pair| pair.map(|ms| Delay::new(rate, ms))),
            damping: (-TAU * DAMPING_HZ / rate).exp(),
            damped: [0.0; LINES],
            low_cut: 1.0 - (-TAU * LOW_CUT_HZ / rate).exp(),
            lows: [0.0; 2],
        }
    }

    /// The time the longest echo path needs: silence for this long means the room is empty.
    pub fn longest(rate: f32) -> usize {
        (rate * 0.07) as usize
    }

    pub fn next(&mut self, input: [f32; 2]) -> [f32; 2] {
        let mut sent = [0.0; 2];
        for (side, input) in input.into_iter().enumerate() {
            let input = input + FLOOR;
            self.lows[side] += (input - self.lows[side]) * self.low_cut;
            let [first, second] = &mut self.diffusers[side];
            sent[side] = second.diffuse(first.diffuse(input - self.lows[side] + FLOOR));
        }

        let mut echoes = [0.0; LINES];
        for (i, echo) in echoes.iter_mut().enumerate() {
            let read = self.lines[i].read() * self.gains[i];
            self.damped[i] = read + (self.damped[i] - read) * self.damping;
            *echo = self.damped[i];
        }
        // A reflection in the plane across all lines: loses nothing and mixes everything.
        let shared = echoes.iter().sum::<f32>() * (2.0 / LINES as f32);
        for (i, echo) in echoes.iter().enumerate() {
            self.lines[i].write(0.5 * sent[i % 2] - (shared - echo));
        }
        let left = echoes[0] - echoes[2] + echoes[4] - echoes[6];
        let right = echoes[1] - echoes[3] + echoes[5] - echoes[7];
        // Blend a little of the diffuse field across channels to keep the centre stable.
        [0.825 * left + 0.175 * right, 0.825 * right + 0.175 * left]
    }

    pub fn clear(&mut self) {
        self.lines.iter_mut().for_each(Delay::clear);
        self.diffusers.iter_mut().flatten().for_each(Delay::clear);
        self.damped = [0.0; LINES];
        self.lows = [0.0; 2];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tail_is_short_and_stays_small() {
        const RATE: usize = 48_000;
        let mut reverb = Reverb::new(RATE as f32);
        let mut power = |on: bool, samples: usize| {
            (0..samples)
                .map(|i| {
                    let input = if on && i % 97 == 0 { 1.0 } else { 0.0 };
                    let [l, r] = reverb.next([input, input]);
                    l * l + r * r
                })
                .sum::<f32>()
                / samples as f32
        };
        let playing = power(true, RATE);
        power(false, RATE * 3 / 2 - RATE / 20);
        let after = power(false, RATE / 10);
        assert!(after < playing * 1e-6, "{playing} then {after}");
    }
}
