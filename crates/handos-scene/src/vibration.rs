//! How a plucked string moves: three standing waves that ring at their own pace and die away.

use std::f32::consts::{PI, TAU};

use crate::{geometry::within, value::seconds};

const MODES: usize = 3;
/// Swings per second of a string of [`USUAL_LENGTH`]: slow enough to see, unlike a real one.
const PITCH_HZ: f32 = 9.0;
const USUAL_LENGTH: f32 = 450.0;
/// Faster than this a 60 Hz display shows noise instead of a wave.
const FASTEST_HZ: f32 = 24.0;
/// The fundamental is down to a third after this long and invisible after a second or so.
const DECAY_S: f32 = 0.33;
/// The largest swing, as a share of the length and in pixels.
const SWING: f32 = 0.04;
const MAX_SWING: f32 = 28.0;
/// Pixels; a smaller swing is over.
const STILL: f32 = 0.15;
const FLASH_DECAY_S: f32 = 0.22;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Vibration {
    /// Each mode's swing as a rotating arrow (pixels); its first component is what shows.
    modes: [[f32; 2]; MODES],
    /// How much of the colour is white, 0..=1.
    flash: f32,
    at_us: u64,
}

fn limit(length: f32) -> f32 {
    (within(length, 0.0, 1e6) * SWING).min(MAX_SWING)
}

impl Vibration {
    /// `at` is where along the string (0..=1), `strength` 0..=1.
    pub fn pluck(&mut self, at: f32, strength: f32, length: f32, now_us: u64) {
        self.advance(length, now_us);
        let strength = within(strength, 0.0, 1.0);
        // Right at an end nothing would move.
        let at = if at.is_nan() {
            0.5
        } else {
            at.clamp(0.05, 0.95)
        };
        let swing = strength * limit(length);
        for (k, mode) in self.modes.iter_mut().enumerate() {
            let n = (k + 1) as f32;
            let push = swing * (n * PI * at).sin() / (n * n);
            let before = mode[0].hypot(mode[1]);
            *mode = if before < STILL {
                [push, 0.0]
            } else {
                // Energies add, whatever the phase, so a second pluck never calms the string.
                mode.map(|v| v / before * before.hypot(push))
            };
        }
        self.keep_within(length);
        self.flash = (self.flash + strength).min(1.0);
        self.at_us = now_us;
    }

    pub fn advance(&mut self, length: f32, now_us: u64) {
        let dt = seconds(self.at_us, now_us);
        self.at_us = now_us;
        if !self.moving() {
            return;
        }
        if dt <= 0.0 {
            // The first layout may give a just-plucked string its actual length.
            self.keep_within(length);
            return;
        }
        let pitch = PITCH_HZ * (USUAL_LENGTH / length.max(1.0)).sqrt().clamp(0.8, 1.6);
        for (k, mode) in self.modes.iter_mut().enumerate() {
            let n = (k + 1) as f32;
            let (sin, cos) = ((pitch * n).min(FASTEST_HZ) * TAU * dt % TAU).sin_cos();
            let left = (-dt * n / DECAY_S).exp();
            let [x, y] = *mode;
            *mode = [(x * cos - y * sin) * left, (x * sin + y * cos) * left];
        }
        self.flash *= (-dt / FLASH_DECAY_S).exp();
        self.keep_within(length);
        if self.swing() < STILL && self.flash < 0.01 {
            self.modes = Default::default();
            self.flash = 0.0;
        }
    }

    pub fn moving(&self) -> bool {
        self.flash > 0.0 || self.swing() > 0.0
    }

    pub fn flash(&self) -> f32 {
        self.flash
    }

    /// The displacement of each mode now, as [`handos_render::Prim::Glow`] wants it.
    pub fn bend(&self) -> [f32; MODES] {
        self.modes.map(|mode| mode[0])
    }

    /// How far it can swing at most.
    pub fn swing(&self) -> f32 {
        self.modes.iter().map(|m| m[0].hypot(m[1])).sum()
    }

    fn keep_within(&mut self, length: f32) {
        let (swing, limit) = (self.swing(), limit(length));
        if swing > limit {
            let k = limit / swing;
            self.modes = self.modes.map(|mode| mode.map(|v| v * k));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: u64 = 16_667;

    #[test]
    fn a_pluck_swings_and_dies_away_in_about_a_second() {
        let mut string = Vibration::default();
        assert!(!string.moving());
        string.pluck(0.5, 1.0, 400.0, 0);
        assert!(string.bend()[0] > 8.0, "{:?}", string.bend());
        assert_eq!(string.flash(), 1.0);
        let mut signs = 0;
        let mut before = string.bend()[0];
        for frame in 1..=60 {
            string.advance(400.0, frame * FRAME);
            signs += usize::from(string.bend()[0] * before < 0.0);
            before = string.bend()[0];
        }
        // Two zero crossings per swing.
        assert!((16..=21).contains(&signs), "{signs}");
        assert!(string.swing() < 1.0, "{}", string.swing());
        string.advance(400.0, 200 * FRAME);
        assert!(!string.moving());
        assert_eq!(string.bend(), [0.0; 3]);
    }

    #[test]
    fn plucking_again_adds_energy_up_to_the_limit() {
        let mut string = Vibration::default();
        string.pluck(0.3, 0.3, 500.0, 0);
        let once = string.swing();
        for i in 1..=50 {
            string.pluck(0.3, 0.3, 500.0, i * 1000);
            assert!(string.swing() <= 20.0 + 1e-3);
        }
        assert!(string.swing() > once * 1.5);
        string.pluck(0.5, 1.0, 5000.0, 60_000);
        assert!(string.swing() <= 28.0 + 1e-3);
    }

    #[test]
    fn where_it_is_plucked_decides_which_waves_ring() {
        let mut middle = Vibration::default();
        middle.pluck(0.5, 0.5, 400.0, 0);
        assert!(middle.bend()[1].abs() < 1e-3, "{:?}", middle.bend());
        let mut end = Vibration::default();
        end.pluck(0.0, 0.5, 400.0, 0);
        assert!(end.bend()[1] > 0.1 && end.bend()[0] > end.bend()[1]);
    }

    #[test]
    fn odd_input_does_no_harm() {
        let mut string = Vibration::default();
        string.pluck(f32::NAN, f32::NAN, f32::NAN, 5);
        string.pluck(9.0, 9.0, 0.0, 3);
        string.advance(f32::INFINITY, 1);
        string.advance(f32::NAN, u64::MAX);
        assert!(string.bend().iter().all(|v| v.is_finite()));
        assert!(!string.moving());
    }
}
