//! The path of a stroke: samples at even spacing behind a moving pen, smoothed as they come.

use std::sync::Arc;

use handos_model::P2;

use crate::geometry::{Area, add, distance, mix, sub, times};

/// Pixels between two samples.
const SPACING: f32 = 4.0;
const MAX_SAMPLES: usize = 4000;
/// One movement of the pen adds no more than this many, however far it jumped.
const MAX_STEP: usize = 256;

#[derive(Clone, Debug, Default)]
pub(crate) struct Pen {
    /// Shared with the published snapshots, so it is only copied when a sample is added.
    samples: Arc<Vec<P2>>,
    area: Option<Area>,
    /// The last two positions of the pen itself, newest first.
    raw: [Option<P2>; 2],
    /// Grows when the path is thinned.
    spacing: f32,
    finished: bool,
}

impl Pen {
    pub fn samples(&self) -> &Arc<Vec<P2>> {
        &self.samples
    }

    pub fn area(&self) -> Option<Area> {
        self.area
    }

    pub fn finished(&self) -> bool {
        self.finished
    }

    pub fn finish(&mut self) {
        self.finished = true;
    }

    /// The pen is gone for now; what follows does not continue its old direction.
    pub fn lift(&mut self) {
        self.raw = [None; 2];
    }

    /// The pen is at `at` now. Between two positions the path bends the way the pen was going,
    /// because at 15 frames per second straight pieces would show.
    pub fn follow(&mut self, at: P2, smoothing: f32) {
        if self.finished {
            return;
        }
        self.spacing = self.spacing.max(SPACING);
        let Some(from) = self.samples.last().copied() else {
            self.push(at, 0.0);
            self.raw = [Some(at), None];
            return;
        };
        let gap = distance(from, at);
        if gap < self.spacing {
            return;
        }
        let chord = sub(at, from);
        let heading = self.raw[1].map_or(chord, |before| {
            // The direction through the last position, as long as this piece of the path.
            let through = sub(at, before);
            let length = through[0].hypot(through[1]);
            if length > 1e-3 {
                times(through, gap / length)
            } else {
                chord
            }
        });
        let start = mix(chord, heading, smoothing);
        let steps = ((gap / self.spacing) as usize).clamp(1, MAX_STEP);
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            // A cubic Hermite curve that leaves along `start` and arrives along the chord.
            let bow = t * (1.0 - t) * (1.0 - t);
            let p = add(add(from, times(chord, t)), times(sub(start, chord), bow));
            self.push(p, smoothing);
        }
        self.raw = [Some(at), self.raw[0]];
    }

    /// Moves the whole path.
    pub fn shift(&mut self, by: P2) {
        if by == [0.0; 2] {
            return;
        }
        for p in Arc::make_mut(&mut self.samples) {
            *p = add(*p, by);
        }
        self.area = Area::around(self.samples.iter().copied());
        self.raw = self.raw.map(|p| p.map(|p| add(p, by)));
    }

    fn push(&mut self, at: P2, smoothing: f32) {
        let samples = Arc::make_mut(&mut self.samples);
        samples.push(at);
        // Pull the newest inner samples towards their neighbours; the newest one stays under
        // the pen, so smoothing costs no lag.
        let n = samples.len();
        for i in (n.saturating_sub(4).max(1)..n.saturating_sub(1)).rev() {
            let between = mix(samples[i - 1], samples[i + 1], 0.5);
            samples[i] = mix(samples[i], between, 0.6 * smoothing);
        }
        let dot = Area([at[0], at[1], at[0], at[1]]);
        self.area = Some(self.area.map_or(dot, |area| area.join(dot)));
        if n > MAX_SAMPLES {
            let mut index = 0;
            samples.retain(|_| {
                index += 1;
                index % 2 == 1 || index == n
            });
            self.spacing *= 2.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_evenly_spaced_and_end_under_the_pen() {
        let mut pen = Pen::default();
        pen.follow([0.0, 0.0], 0.5);
        pen.follow([2.0, 0.0], 0.5);
        assert_eq!(pen.samples().len(), 1);
        pen.follow([40.0, 0.0], 0.5);
        assert_eq!(pen.samples().len(), 11);
        assert_eq!(pen.samples().last(), Some(&[40.0, 0.0]));
        assert_eq!(pen.area().unwrap().rect(), [0.0, 0.0, 40.0, 0.0]);
    }

    #[test]
    fn a_corner_becomes_a_curve_with_smoothing_only() {
        let run = |smoothing| {
            let mut pen = Pen::default();
            for at in [[0.0, 0.0], [40.0, 0.0], [40.0, 40.0]] {
                pen.follow(at, smoothing);
            }
            let sharp = pen
                .samples()
                .iter()
                .any(|p| distance(*p, [40.0, 0.0]) < 0.1);
            (sharp, pen.samples().iter().any(|p| p[0] > 40.5))
        };
        assert_eq!(run(0.0), (true, false));
        // It rounds the corner and swings out the way the pen was going.
        assert_eq!(run(1.0), (false, true));
    }

    #[test]
    fn a_standing_pen_leaves_the_shared_path_alone() {
        let mut pen = Pen::default();
        pen.follow([0.0, 0.0], 0.5);
        pen.follow([20.0, 0.0], 0.5);
        let shared = pen.samples().clone();
        pen.follow([21.0, 0.0], 0.5);
        assert!(Arc::ptr_eq(&shared, pen.samples()));
        pen.finish();
        pen.follow([200.0, 0.0], 0.5);
        assert!(Arc::ptr_eq(&shared, pen.samples()));
    }

    #[test]
    fn a_long_path_is_thinned() {
        let mut pen = Pen::default();
        for i in 0..20_000 {
            let angle = i as f32 * 0.05;
            pen.follow([angle.cos() * 500.0, angle.sin() * 500.0], 0.3);
            assert!(pen.samples().len() <= MAX_SAMPLES);
        }
        assert!(pen.samples().len() > MAX_SAMPLES / 4);
        // A jump across the world is bounded too.
        pen.follow([1e6, 1e6], 0.3);
        assert!(pen.samples().len() <= MAX_SAMPLES);
        assert_eq!(pen.samples().last(), Some(&[1e6, 1e6]));
    }
}
