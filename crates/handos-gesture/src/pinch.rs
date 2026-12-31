//! Pinch phases that read the fingers' speed as well as their distance.
//!
//! Fixed thresholds alone made pinching stiff: a pinch began only once the strength stayed above
//! `enter` for two frames, and ended only once the fingers had opened past `exit`, a long way
//! apart. People pinch and let go *quickly*, so the rate of change says what they mean:
//!
//! - closing fast (strength rising faster than [`FAST`] per second) begins a pinch as soon as the
//!   strength reaches [`EARLY_ENTER`];
//! - opening fast ends it once the strength has dropped [`FAST_RELEASE_DROP`] below the highest
//!   it reached in this pinch;
//! - opening slowly ends it [`SLOW_RELEASE_DROP`] below that peak, or at `exit`, whichever comes
//!   first.
//!
//! The fixed thresholds still apply, so slow, deliberate pinches behave as before.
//!
//! Now and then the tracker misplaces a fingertip a little in a single frame. So a small gap has to
//! show in two of them before the pinch ends; fingers that are wide apart have let go.
//!
//! In a fist the thumb lies on the folded fingers, its tip as close to theirs as in a pinch. So a
//! folded finger begins none, a pinch whose finger folds within [`FOLDS_US`] was a hand on its way
//! to a fist and is cancelled, and after that the tips must part before they can pinch.

use handos_hands::Quality;

use crate::phase::{Phase, Thresholds};

/// Strength per second that counts as a deliberate close or open (the full range in 1/3 s).
pub const FAST: f32 = 3.0;
/// A fast close begins a pinch from this strength.
pub const EARLY_ENTER: f32 = 0.5;
/// A fast open ends a pinch this far below its peak strength.
pub const FAST_RELEASE_DROP: f32 = 0.2;
/// Any open ends a pinch this far below its peak strength.
pub const SLOW_RELEASE_DROP: f32 = 0.35;
/// From this strength down the fingers are wide apart.
pub const WIDE_OPEN: f32 = 0.25;
/// How soon after it began a pinch can turn out to be a fist, in microseconds. A longer one stays a
/// pinch whatever the finger does.
pub const FOLDS_US: u64 = 500_000;
/// How much of each new rate sample the smoothed rate takes.
const RATE_SMOOTHING: f32 = 0.6;

#[derive(Clone, Copy, Debug, Default)]
pub struct PinchPhase {
    primed: bool,
    active: bool,
    peak: f32,
    last: Option<(f32, u64)>,
    /// Smoothed strength change per second.
    rate: f32,
    /// When it began.
    since_us: u64,
    /// The finger was folded, and its tip has been at the thumb ever since.
    folded: bool,
    /// It looked open in the last frame.
    slipped: bool,
}

impl PinchPhase {
    /// The strength's smoothed rate of change per second (positive: closing).
    pub fn rate(&self) -> f32 {
        self.rate
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn update(
        &mut self,
        score: Option<f32>,
        folded: bool,
        quality: Quality,
        now_us: u64,
        limits: Thresholds,
    ) -> Option<Phase> {
        if quality == Quality::Lost || (quality == Quality::Tracked && score.is_none()) {
            return self.cancel();
        }
        if quality == Quality::Coasting {
            self.primed = false;
            return None;
        }
        let Some(score) = score.filter(|x| x.is_finite()) else {
            return self.cancel();
        };
        if folded && !(self.active && now_us.saturating_sub(self.since_us) > FOLDS_US) {
            let phase = self.cancel();
            self.folded = true;
            return phase;
        }
        if let Some((last, t)) = self.last
            && now_us > t
        {
            let instant = (score - last) / ((now_us - t) as f32 * 1e-6);
            self.rate += RATE_SMOOTHING * (instant - self.rate);
        }
        self.last = Some((score, now_us));
        self.folded &= score > limits.exit;
        if self.folded {
            return None;
        }

        if self.active {
            self.peak = self.peak.max(score);
            let opening_fast = self.rate <= -FAST && score <= self.peak - FAST_RELEASE_DROP;
            let open =
                score <= limits.exit || opening_fast || score <= self.peak - SLOW_RELEASE_DROP;
            if open && (self.slipped || score <= WIDE_OPEN) {
                self.active = false;
                self.primed = false;
                return Some(Phase::Ended);
            }
            self.slipped = open;
            return Some(Phase::Changed);
        }
        let closing_fast = self.rate >= FAST && score >= EARLY_ENTER;
        if closing_fast || (score >= limits.enter && self.primed) {
            self.primed = false;
            self.active = true;
            self.slipped = false;
            self.since_us = now_us;
            self.peak = score;
            return Some(Phase::Began);
        }
        self.primed = score >= limits.enter;
        None
    }

    pub fn cancel(&mut self) -> Option<Phase> {
        let active = self.active;
        *self = Self::default();
        active.then_some(Phase::Cancelled)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests fail loudly on unexpected None")]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const LIMITS: Thresholds = Thresholds {
        enter: 0.75,
        exit: 0.45,
    };

    /// Feeds `scores` one frame apart (`dt` µs) and returns the phases.
    fn run(scores: &[f32], dt: u64) -> Vec<Option<Phase>> {
        let mut p = PinchPhase::default();
        scores
            .iter()
            .enumerate()
            .map(|(i, &s)| p.update(Some(s), false, Quality::Tracked, i as u64 * dt, LIMITS))
            .collect()
    }

    #[test]
    fn a_fast_close_begins_before_the_fixed_threshold() {
        // At 30 fps, 0 → 0.3 → 0.6: closing at 9 per second.
        let phases = run(&[0.0, 0.3, 0.6], 33_333);
        assert_eq!(phases[2], Some(Phase::Began));
    }

    #[test]
    fn a_slow_close_waits_for_the_threshold_twice() {
        // 0.05 per frame at 30 fps is 1.5 per second: not fast.
        let scores: Vec<f32> = (0..=17).map(|i| i as f32 * 0.05).collect();
        let phases = run(&scores, 33_333);
        let began = phases
            .iter()
            .position(|p| *p == Some(Phase::Began))
            .unwrap();
        assert!(
            scores[began] >= 0.75 && scores[began - 1] >= 0.75,
            "{began}"
        );
    }

    #[test]
    fn a_fast_open_releases_near_the_top() {
        // Closed at 1.0, then opening fast: released at 0.55, above the fixed 0.45.
        let phases = run(&[0.0, 0.5, 1.0, 1.0, 1.0, 0.75, 0.55], 33_333);
        assert_eq!(phases[5..], [Some(Phase::Changed), Some(Phase::Ended)]);
        // Wide open: at once.
        let phases = run(&[0.0, 0.5, 1.0, 0.2], 33_333);
        assert_eq!(phases[3], Some(Phase::Ended));
    }

    #[test]
    fn a_fingertip_that_is_misplaced_for_a_frame_ends_nothing() {
        let scores = [0.0, 0.5, 1.0, 0.4, 1.0, 1.0, 0.6, 0.95, 1.0];
        let phases = run(&scores, 33_333);
        assert_eq!(phases[1], Some(Phase::Began));
        assert!(phases[2..].iter().all(|p| *p == Some(Phase::Changed)));
    }

    #[test]
    fn a_slow_open_releases_below_the_peak() {
        // Opening by 0.03 per frame (0.9 per second): ends 0.35 below the peak of 1.0.
        let mut scores = vec![0.0, 0.5, 1.0, 1.0];
        scores.extend((1..=15).map(|i| 1.0 - i as f32 * 0.03));
        let phases = run(&scores, 33_333);
        let ended = phases
            .iter()
            .position(|p| *p == Some(Phase::Ended))
            .unwrap();
        assert!((scores[ended] - 0.61).abs() < 0.02, "{}", scores[ended]);
    }

    #[test]
    fn jitter_while_held_does_not_release() {
        let mut scores = vec![0.0, 0.5, 1.0];
        scores.extend([0.92, 1.0, 0.9, 0.97, 0.88, 1.0, 0.93]);
        let phases = run(&scores, 33_333);
        assert!(!phases.contains(&Some(Phase::Ended)), "{phases:?}");
    }

    #[test]
    fn losing_the_hand_cancels() {
        let mut p = PinchPhase::default();
        p.update(Some(0.0), false, Quality::Tracked, 0, LIMITS);
        p.update(Some(0.9), false, Quality::Tracked, 33_333, LIMITS);
        assert!(p.is_active());
        assert_eq!(
            p.update(None, false, Quality::Lost, 66_666, LIMITS),
            Some(Phase::Cancelled)
        );
    }

    #[test]
    fn a_fist_is_no_pinch_on_its_way_there_or_back() {
        let mut p = PinchPhase::default();
        let mut now = 0;
        let mut frame = |p: &mut PinchPhase, score, folded| {
            now += 33_333;
            p.update(Some(score), folded, Quality::Tracked, now, LIMITS)
        };
        frame(&mut p, 0.0, false);
        frame(&mut p, 0.3, false);
        assert_eq!(frame(&mut p, 0.7, false), Some(Phase::Began));
        assert_eq!(frame(&mut p, 0.8, true), Some(Phase::Cancelled));
        for (score, folded) in [(0.8, true), (0.8, true), (0.9, false), (0.8, false)] {
            assert_eq!(frame(&mut p, score, folded), None);
        }
        // It opened, and closes again.
        frame(&mut p, 0.2, false);
        frame(&mut p, 0.6, false);
        assert_eq!(frame(&mut p, 1.0, false), Some(Phase::Began));
        for _ in 0..16 {
            assert_eq!(frame(&mut p, 1.0, false), Some(Phase::Changed));
        }
        assert_eq!(frame(&mut p, 1.0, true), Some(Phase::Changed));
        assert_eq!(frame(&mut p, 0.2, true), Some(Phase::Ended));
    }

    proptest! {
        #[test]
        fn ended_or_cancelled_only_after_began(
            scores in proptest::collection::vec(0.0f32..=1.0, 1..60),
            dt in prop_oneof![Just(33_333u64), Just(66_667u64)],
        ) {
            let mut active = false;
            for phase in run(&scores, dt).into_iter().flatten() {
                match phase {
                    Phase::Began => { prop_assert!(!active); active = true; }
                    Phase::Changed => prop_assert!(active),
                    Phase::Ended | Phase::Cancelled => { prop_assert!(active); active = false; }
                    Phase::Fired => {}
                }
            }
        }
    }
}
