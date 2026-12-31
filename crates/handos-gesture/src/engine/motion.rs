//! One-shot recognisers. Palm motion uses the picture as the camera saw it. A crossing uses the
//! line's frame.

use std::collections::VecDeque;

use handos_model::{Finger, HandView, P2, event::Detail, trigger::Direction};

use super::{distance, finite, seconds};

/// How long a hand must be seen lying still before it can swipe again.
const SWIPE_REST_US: u64 = 200_000;

/// The palm's recent way, for one shake or swipe. A short gap in tracking keeps it: fast hands blur,
/// and forgetting the swipe that caused the gap would let the way back fire.
#[derive(Default)]
pub(super) struct Motion {
    samples: VecDeque<(u64, P2)>,
    /// It has fired, and that movement is not over yet.
    spent: bool,
}

impl Motion {
    pub fn reset(&mut self) {
        self.samples.clear();
        self.spent = false;
    }

    fn observe(&mut self, hand: &HandView, now: u64, window: u64) -> Option<(P2, f32)> {
        let p = hand.seen_palm;
        let unit = hand.camera_hu;
        if !finite(p) || !unit.is_finite() || unit <= 0.0 {
            self.reset();
            return None;
        }
        match self.samples.back() {
            Some(&(t, _)) if now == t => return None,
            Some(&(t, _)) if now < t => self.reset(),
            _ => {}
        }
        while self.samples.front().is_some_and(|&(t, _)| now - t > window) {
            self.samples.pop_front();
        }
        self.samples.push_back((now, p));
        Some((p, unit))
    }

    pub fn shake(&mut self, hand: &HandView, axis: Option<usize>, now: u64) -> bool {
        let Some((_, unit)) = self.observe(hand, now, 600_000) else {
            return false;
        };
        let turns = (0..2)
            .filter(|i| axis.is_none_or(|a| a == *i))
            .map(|i| reversals(self.samples.iter().map(|(_, p)| p[i]), 0.4 * unit))
            .max()
            .unwrap_or(0);
        // However long somebody goes on, it is one shake.
        let shook = turns >= 3 && !self.spent;
        self.spent = shook || (self.spent && turns > 0);
        shook
    }

    pub fn swipe(&mut self, hand: &HandView, now: u64) -> Option<Direction> {
        let (p, unit) = self.observe(hand, now, 300_000)?;
        if self.spent {
            // Coming back is part of the same swipe: the hand must rest before the next one. A few
            // samples after a gap in tracking do not show that it rests.
            let rested = self
                .samples
                .front()
                .is_some_and(|&(t, _)| now - t >= SWIPE_REST_US);
            self.spent = !rested
                || self
                    .samples
                    .iter()
                    .any(|&(_, q)| distance(p, q) > 0.25 * unit);
            return None;
        }
        for &(_, q) in &self.samples {
            let [x, y] = [p[0] - q[0], p[1] - q[1]];
            let direction = if x.abs() >= 2.0 * unit && x.abs() >= 1.5 * y.abs() {
                if x > 0.0 {
                    Direction::Right
                } else {
                    Direction::Left
                }
            } else if y.abs() >= 2.0 * unit && y.abs() >= 1.5 * x.abs() {
                if y > 0.0 {
                    Direction::Down
                } else {
                    Direction::Up
                }
            } else {
                continue;
            };
            self.spent = true;
            return Some(direction);
        }
        None
    }
}

/// A reversal counts only after travelling the full distance away from a turning point.
fn reversals(mut samples: impl Iterator<Item = f32>, threshold: f32) -> usize {
    let Some(start) = samples.next() else {
        return 0;
    };
    let (mut low, mut high) = (start, start);
    let mut rising = None;
    let mut count = 0;
    for x in samples {
        low = low.min(x);
        high = high.max(x);
        if rising != Some(true) && x - low >= threshold {
            count += usize::from(rising.is_some());
            rising = Some(true);
            high = x;
        } else if rising != Some(false) && high - x >= threshold {
            count += usize::from(rising.is_some());
            rising = Some(false);
            low = x;
        }
    }
    count
}

#[derive(Clone, Copy)]
struct Sample {
    time: u64,
    tip: P2,
    along: f32,
    signed: f32,
}

#[derive(Default, Clone, Copy)]
struct Track {
    previous: Option<Sample>,
    /// The side it may cross from: +1, -1, or 0 for neither.
    armed: f32,
}

/// Where each fingertip is relative to a line that may itself move.
#[derive(Default)]
pub(super) struct Cross([Track; 5]);

impl Cross {
    pub fn update(
        &mut self,
        hand: &HandView,
        fingers: [bool; 5],
        ends: Option<(P2, P2)>,
        min_speed: f32,
        now: u64,
    ) -> Option<(P2, Detail)> {
        let Some((a, b)) = ends else {
            *self = Self::default();
            return None;
        };
        let length = distance(a, b);
        if !length.is_finite() || length < 1e-6 || hand.hu <= 0.0 || !hand.hu.is_finite() {
            *self = Self::default();
            return None;
        }
        let dx = (b[0] - a[0]) / length;
        let dy = (b[1] - a[1]) / length;
        let mut fastest = None;
        let mut best = 0.0;
        for finger in Finger::ALL {
            let i = finger as usize;
            if !fingers[i] {
                continue;
            }
            let track = &mut self.0[i];
            let tip = hand.tip(finger);
            let x = tip[0] - a[0];
            let y = tip[1] - a[1];
            let signed = (dx * y - dy * x) / hand.hu;
            let along = (dx * x + dy * y) / length;
            if !signed.is_finite() || !along.is_finite() {
                *track = Track::default();
                continue;
            }
            let previous = track.previous.replace(Sample {
                time: now,
                tip,
                along,
                signed,
            });
            let crossed = signed * track.armed < 0.0;
            if crossed {
                track.armed = 0.0;
            }
            if signed.abs() >= 0.06 {
                track.armed = signed.signum();
            }
            let Some(prev) = previous.filter(|s| crossed && now > s.time) else {
                continue;
            };
            let delta = signed - prev.signed;
            let speed = delta.abs() / seconds(now, prev.time);
            let t = -prev.signed / delta;
            let along = prev.along + t * (along - prev.along);
            if speed >= min_speed
                && speed > best
                && speed.is_finite()
                && (0.0..=1.0).contains(&along)
            {
                let point = std::array::from_fn(|i| prev.tip[i] + t * (tip[i] - prev.tip[i]));
                best = speed;
                fastest = Some((
                    point,
                    Detail::Cross {
                        finger,
                        along,
                        speed,
                        side: signed.signum(),
                    },
                ));
            }
        }
        fastest
    }
}
