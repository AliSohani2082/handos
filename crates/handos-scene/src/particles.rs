//! Bursts: sparkles that fly apart, slow down, fall and fade.

use handos_model::{P2, Rgba, item::Burst};
use handos_render::{DisplayList, Prim};

use crate::{
    geometry::{add, place, times, within},
    value::{blend, drawable, seconds},
};

const MAX_PER_BURST: u16 = 300;
const MAX_ALIVE: usize = 1500;
/// Share of the speed lost per second, as a rate.
const DRAG: f32 = 2.6;
/// A stalled display does not throw them across the screen.
const MAX_STEP_S: f32 = 0.1;

#[derive(Clone, Copy, Debug)]
struct Particle {
    at: P2,
    velocity: P2,
    gravity: f32,
    radius: f32,
    rgba: Rgba,
    /// Seconds.
    age: f32,
    life: f32,
}

#[derive(Debug, Default)]
pub(crate) struct Particles {
    alive: Vec<Particle>,
    /// How many random numbers were drawn, which is all the randomness there is.
    drawn: u64,
    at_us: u64,
}

impl Particles {
    pub fn burst(&mut self, burst: &Burst, now_us: u64) {
        let Some(at) = place(burst.at) else { return };
        if burst.life <= 0.0 {
            return;
        }
        self.advance(now_us);
        let count = burst.count.min(MAX_PER_BURST);
        let speed = within(burst.speed, 0.0, 5000.0);
        let life = within(burst.life, 0.05, 10.0);
        let size = within(burst.size, 0.5, 64.0);
        let gravity = within(burst.gravity, -10_000.0, 10_000.0);
        let color = drawable(burst.color);
        for i in 0..count {
            // Evenly around, each a little off, so that no burst has a hole in it.
            let turn = (f32::from(i) + self.random()) / f32::from(count);
            let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
            let velocity = times([cos, sin], speed * (0.5 + 0.5 * self.random()));
            let particle = Particle {
                at,
                velocity,
                gravity,
                radius: size * (0.4 + 0.6 * self.random()),
                rgba: color,
                age: 0.0,
                life: if i == 0 {
                    life
                } else {
                    life * (0.5 + 0.5 * self.random())
                },
            };
            self.alive.push(particle);
        }
        // The oldest are nearly gone anyway.
        let extra = self.alive.len().saturating_sub(MAX_ALIVE);
        self.alive.drain(..extra);
    }

    pub fn advance(&mut self, now_us: u64) {
        let dt = seconds(self.at_us, now_us);
        self.at_us = now_us;
        if dt <= 0.0 {
            return;
        }
        let step = dt.min(MAX_STEP_S);
        let slowed = (-DRAG * step).exp();
        self.alive.retain_mut(|p| {
            p.velocity = times(p.velocity, slowed);
            p.velocity[1] += p.gravity * step;
            p.at = add(p.at, times(p.velocity, step));
            p.age += dt;
            p.age < p.life
        });
    }

    pub fn is_empty(&self) -> bool {
        self.alive.is_empty()
    }

    pub fn draw(&self, out: &mut DisplayList) {
        for p in &self.alive {
            let left = 1.0 - (p.age / p.life).clamp(0.0, 1.0);
            let radius = p.radius * (0.3 + 0.7 * left);
            let [r, g, b, a] = p.rgba;
            let alpha = a * left.sqrt();
            out.0.push(Prim::Dot {
                at: p.at,
                radius: radius * 2.4,
                rgba: [r, g, b, alpha * 0.22],
            });
            let core = blend([r, g, b, alpha], [1.0, 1.0, 1.0, alpha], 0.55 * left);
            out.0.push(Prim::Dot {
                at: p.at,
                radius,
                rgba: core,
            });
        }
    }

    /// 0..1, the same sequence in every run (SplitMix64 over a counter).
    fn random(&mut self) -> f32 {
        self.drawn = self.drawn.wrapping_add(1);
        let mut z = self.drawn.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sparkle(count: u16) -> Burst {
        Burst {
            at: [100.0, 100.0],
            color: [1.0, 0.8, 0.3, 1.0],
            count,
            speed: 400.0,
            life: 0.8,
            size: 4.0,
            gravity: 600.0,
        }
    }

    fn dots(particles: &Particles) -> Vec<Prim> {
        let mut out = DisplayList::default();
        particles.draw(&mut out);
        out.0
    }

    #[test]
    fn a_burst_spreads_the_same_way_every_time_and_ends() {
        let run = || {
            let mut particles = Particles::default();
            particles.burst(&sparkle(24), 1_000_000);
            particles.advance(1_200_000);
            particles
        };
        let mut particles = run();
        assert_eq!(dots(&particles), dots(&run()));
        let (left, right) = particles.alive.iter().fold((0, 0), |(l, r), p| {
            if p.at[0] < 100.0 {
                (l + 1, r)
            } else {
                (l, r + 1)
            }
        });
        assert_eq!((left, right), (12, 12));
        particles.advance(1_790_000);
        assert!(!particles.is_empty());
        particles.advance(1_810_000);
        assert!(particles.is_empty());
    }

    #[test]
    fn there_is_a_limit_per_burst_and_in_all() {
        let mut particles = Particles::default();
        particles.burst(&sparkle(u16::MAX), 0);
        assert_eq!(particles.alive.len(), 300);
        for _ in 0..10 {
            particles.burst(&sparkle(300), 0);
        }
        assert_eq!(particles.alive.len(), MAX_ALIVE);
    }

    #[test]
    fn odd_bursts_are_harmless() {
        let mut particles = Particles::default();
        let odd = Burst {
            at: [f32::NAN, 0.0],
            ..sparkle(5)
        };
        particles.burst(&odd, 0);
        assert!(particles.is_empty());
        let odd = Burst {
            speed: f32::INFINITY,
            life: f32::NAN,
            size: -4.0,
            gravity: f32::NEG_INFINITY,
            color: [f32::NAN; 4],
            ..sparkle(5)
        };
        particles.burst(&odd, 0);
        particles.burst(&sparkle(0), 0);
        particles.advance(20_000);
        assert_eq!(particles.alive.len(), 5);
        assert!(particles.alive.iter().all(|p| place(p.at) == Some(p.at)));
    }
}
