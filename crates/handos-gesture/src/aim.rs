//! The point a hand points with: between the thumb, index and middle fingertips.
//!
//! Those fingertips move when they pinch, so a cursor glued to them would slide off its target
//! on every click. The aim point is therefore the wrist plus an offset to the fingertips: the
//! offset follows the fingers while the hand is relaxed and is held while a pinch closes, so
//! during a click the aim point moves only with the wrist.

use handos_hands::{
    HandState,
    features::{Finger, PinchModel, pinch_with},
};

/// Pinch strength above which the fingers count as closing and the offset is held.
pub const CLOSING: f32 = 0.2;
/// How fast the offset follows the fingers while relaxed, per frame.
const FOLLOW: f32 = 0.5;
const TIPS: [usize; 3] = [4, 8, 12];
const WRIST: usize = 0;

/// The middle of the thumb, index and middle fingertips.
pub fn fingertips(points: &[[f32; 3]; 21]) -> [f32; 2] {
    std::array::from_fn(|axis| TIPS.iter().map(|&i| points[i][axis]).sum::<f32>() / 3.0)
}

#[derive(Clone, Debug, Default)]
pub struct Aim {
    track_id: Option<u32>,
    offset: Option<[f32; 2]>,
    last: Option<[f32; 2]>,
}

impl Aim {
    /// This frame's aim point (mirrored image coordinates).
    pub fn update(&mut self, hand: &HandState, model: &PinchModel) -> [f32; 2] {
        if self.track_id != Some(hand.track_id) {
            *self = Self {
                track_id: Some(hand.track_id),
                ..Self::default()
            };
        }
        let wrist = [hand.image[WRIST][0], hand.image[WRIST][1]];
        let tips = fingertips(&hand.image);
        let target = [tips[0] - wrist[0], tips[1] - wrist[1]];
        let closing = [Finger::Index, Finger::Middle]
            .into_iter()
            .filter_map(|f| pinch_with(hand, f, model))
            .any(|p| p.strength > CLOSING);
        let offset = match self.offset {
            None => target,
            Some(o) if !closing => [
                o[0] + FOLLOW * (target[0] - o[0]),
                o[1] + FOLLOW * (target[1] - o[1]),
            ],
            Some(o) => o,
        };
        self.offset = Some(offset);
        let aim = [wrist[0] + offset[0], wrist[1] + offset[1]];
        self.last = Some(aim);
        aim
    }

    /// The last aim point, if this hand was seen.
    pub fn last(&self) -> Option<[f32; 2]> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use handos_hands::{Quality, Role};

    use super::*;

    /// The stub hand below is flat (no middle knuckle), so pinch is measured in the image.
    const MODEL: PinchModel = PinchModel {
        space: handos_hands::features::PinchSpace::Image,
        ..PinchModel::DEFAULT
    };

    /// A hand with the wrist at `wrist`, the three fingertips 0.2 above it, and the index tip
    /// `gap` from the thumb tip (image units; one hand unit is 0.1).
    fn hand(wrist: [f32; 2], gap: f32) -> HandState {
        let mut image = [[wrist[0], wrist[1], 0.0]; 21];
        image[5][0] += 0.05;
        image[17][0] -= 0.05;
        for tip in [4, 8, 12] {
            image[tip][1] -= 0.2;
        }
        image[8][0] += gap;
        image[12][0] += 0.12;
        HandState {
            role: Role::Right,
            track_id: 1,
            quality: Quality::Tracked,
            image,
            world: None,
            raw: (image, None),
            velocity: [[0.0; 2]; 21],
            t_capture_us: 0,
            aspect: 4.0 / 3.0,
        }
    }

    #[test]
    fn a_relaxed_hand_aims_between_its_fingertips() {
        let mut aim = Aim::default();
        let open = hand([0.5, 0.6], 0.12);
        let a = aim.update(&open, &MODEL);
        let tips = fingertips(&open.image);
        assert!((a[0] - tips[0]).abs() < 1e-6 && (a[1] - tips[1]).abs() < 1e-6);
    }

    #[test]
    fn a_pinch_moves_the_fingertips_but_not_the_aim() {
        let mut aim = Aim::default();
        let model = MODEL;
        let open = aim.update(&hand([0.5, 0.6], 0.12), &model);
        // The index tip swings onto the thumb: the fingertips' middle moves 0.04 left.
        let closed = aim.update(&hand([0.5, 0.6], 0.0), &model);
        assert_eq!(open, closed);
        // The wrist still moves it.
        let moved = aim.update(&hand([0.6, 0.6], 0.0), &model);
        assert!((moved[0] - open[0] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn a_new_track_starts_fresh() {
        let mut aim = Aim::default();
        aim.update(&hand([0.5, 0.6], 0.0), &MODEL);
        let mut other = hand([0.2, 0.6], 0.12);
        other.track_id = 2;
        let a = aim.update(&other, &MODEL);
        let tips = fingertips(&other.image);
        assert!((a[0] - tips[0]).abs() < 1e-6);
    }
}
