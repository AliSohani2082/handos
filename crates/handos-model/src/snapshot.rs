//! What signals and triggers are evaluated against: the hands in world pixels, the pointer, the
//! outputs and where the canvas items are.
//!
//! The host builds one [`Snapshot`] per tracking frame from filtered landmarks and publishes it
//! to the script thread, and one per display frame from predicted landmarks for drawing.

use std::{collections::HashMap, sync::Arc};

use handos_hands::{
    HandState, Landmarks, Quality, Role,
    features::{Finger, PinchModel, extensions, facing, folded, pinch_with, thumb_out},
    identity::index,
};

use crate::{Id, P2};

const PALM: [usize; 5] = [0, 5, 9, 13, 17];

/// One visible hand, measured once per frame so triggers and signals never recompute a feature.
#[derive(Clone, Debug)]
pub struct HandView {
    pub role: Role,
    pub track_id: u32,
    /// `Tracked` or `Coasting`; a lost hand has no view.
    pub quality: Quality,
    /// The 21 landmarks in world pixels.
    pub joints: [P2; 21],
    pub palm: P2,
    /// Where the hand points; the pointer follows it.
    pub aim: P2,
    /// World pixels per hand unit.
    pub hu: f32,
    /// How close each fingertip is to the thumb's, as pinch strength, thumb first (its own is 0).
    /// See [`HandView::strength`].
    pub pinch: [f32; 5],
    /// Straightness per finger, thumb first; `None` without world landmarks.
    pub extension: Option<[f32; 5]>,
    /// Which fingers are folded into the palm, thumb first.
    pub folded: [bool; 5],
    /// 0 with the thumb's tip on the index or middle finger, 1 where it stands clear of them.
    pub thumb_out: f32,
    /// 0 with the palm to the camera, 1 with the back; `None` without world landmarks.
    pub facing: Option<f32>,
    /// Radians, 0 with the fingers up, positive leaning right on screen.
    pub roll: f32,
    /// World pixels per second, from the previous view ([`HandView::track_velocity`]).
    pub velocity: [P2; 21],
    pub palm_velocity: P2,
    /// The landmarks with position, turn and size removed (ADR 13).
    pub align: Option<[P2; 21]>,
    /// The landmarks in the mirrored picture, in picture heights on both axes. The mapping to
    /// the screen spreads the hands further apart than it scales them, so whether two hands
    /// *touch* is measured here.
    pub camera: [P2; 21],
    /// Picture heights per hand unit.
    pub camera_hu: f32,
    /// The palm in the picture as the camera saw it, before the filter. That holds a resting hand
    /// still, but at 15 pictures a second it takes more than half of a quick shake away.
    pub seen_palm: P2,
}

impl HandView {
    /// Measures `hand`, drawing it at `points` (filtered, or predicted for display). `map` takes
    /// mirrored image coordinates to world pixels and `aim` is the mapped aim point.
    pub fn new(
        hand: &HandState,
        points: &Landmarks,
        map: &dyn Fn(P2) -> P2,
        aim: P2,
        model: &PinchModel,
    ) -> Self {
        let joints: [P2; 21] = std::array::from_fn(|i| map([points[i][0], points[i][1]]));
        let picture = |points: &Landmarks| -> [P2; 21] {
            std::array::from_fn(|i| [points[i][0] * hand.aspect, points[i][1]])
        };
        let camera = picture(points);
        let up = sub(joints[9], joints[0]);
        Self {
            role: hand.role,
            track_id: hand.track_id,
            quality: hand.quality,
            palm: palm_of(&joints),
            aim,
            hu: hand_unit(&joints).max(1e-3),
            pinch: Finger::ALL
                .map(|finger| pinch_with(hand, finger, model).map_or(0.0, |pinch| pinch.strength)),
            extension: extensions(hand),
            folded: Finger::ALL.map(|finger| folded(hand, finger)),
            thumb_out: thumb_out(hand),
            facing: facing(hand),
            roll: up[0].atan2(-up[1]),
            velocity: [[0.0; 2]; 21],
            palm_velocity: [0.0; 2],
            align: align(&camera, hand.role),
            camera_hu: hand_unit(&camera).max(1e-6),
            seen_palm: palm_of(&picture(&hand.raw.0)),
            joints,
            camera,
        }
    }

    /// Fills in the velocities from the same hand `seconds` earlier.
    pub fn track_velocity(&mut self, previous: Option<&Self>, seconds: f32) {
        let Some(previous) = previous.filter(|p| p.track_id == self.track_id && seconds > 1e-4)
        else {
            return;
        };
        let rate = |now: P2, before: P2| {
            [
                (now[0] - before[0]) / seconds,
                (now[1] - before[1]) / seconds,
            ]
        };
        self.velocity = std::array::from_fn(|i| rate(self.joints[i], previous.joints[i]));
        self.palm_velocity = rate(self.palm, previous.palm);
    }

    pub fn tip(&self, finger: Finger) -> P2 {
        self.joints[finger.tip()]
    }

    /// How much `finger` pinches the thumb, 0..=1. One that is folded does not, however close.
    pub fn strength(&self, finger: Finger) -> f32 {
        if self.folded[finger as usize] {
            0.0
        } else {
            self.pinch[finger as usize]
        }
    }

    /// Halfway between the thumb tip and `finger`'s tip.
    pub fn pinch_point(&self, finger: Finger) -> P2 {
        let (a, b) = (self.joints[4], self.joints[finger.tip()]);
        [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]
    }

    pub fn camera_palm(&self) -> P2 {
        palm_of(&self.camera)
    }
}

fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn palm_of(joints: &[P2; 21]) -> P2 {
    std::array::from_fn(|axis| {
        PALM.iter().map(|&i| joints[i][axis]).sum::<f32>() / PALM.len() as f32
    })
}

/// The larger of the knuckle width and 0.8 × the palm length, which holds as the hand turns.
fn hand_unit(joints: &[P2; 21]) -> f32 {
    let distance = |a: usize, b: usize| {
        let d = sub(joints[a], joints[b]);
        d[0].hypot(d[1])
    };
    distance(5, 17).max(0.8 * distance(0, 9))
}

/// Sung et al.'s virtual keypoints: centre on landmarks 5, 9 and 17, scale by the farthest of
/// them, and turn so that (p0 − p9) + (p17 − p5) points along +x. Left hands are mirrored onto
/// right ones. The same transform as `research/learned-poses` (`normalize.py`), which works in
/// unmirrored coordinates, so a right hand is flipped back here.
fn align(camera: &[P2; 21], role: Role) -> Option<[P2; 21]> {
    let side = if role == Role::Right { -1.0 } else { 1.0 };
    let p = camera.map(|[x, y]| [x * side, y]);
    let centre: P2 = std::array::from_fn(|axis| (p[5][axis] + p[9][axis] + p[17][axis]) / 3.0);
    let q = p.map(|point| sub(point, centre));
    let scale = [5, 9, 17]
        .into_iter()
        .map(|i| q[i][0].hypot(q[i][1]))
        .fold(0.0, f32::max);
    let turn = [
        (q[0][0] - q[9][0]) + (q[17][0] - q[5][0]),
        (q[0][1] - q[9][1]) + (q[17][1] - q[5][1]),
    ];
    let length = turn[0].hypot(turn[1]);
    if scale <= 1e-6 || length <= 1e-6 {
        return None;
    }
    let (cos, sin) = (turn[0] / length, turn[1] / length);
    Some(q.map(|[x, y]| [(x * cos + y * sin) / scale, (y * cos - x * sin) / scale]))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputView {
    /// Connector name such as `eDP-1`.
    pub name: String,
    /// `[x, y, width, height]` in world pixels.
    pub rect: [f32; 4],
    /// The output the hands map onto (with all outputs, the one the pointer hand is over).
    pub primary: bool,
}

/// What the scene knows about an item, as of the last frame.
#[derive(Clone, Debug, Default)]
pub struct ItemView {
    /// The item's centre.
    pub at: P2,
    /// `[x, y, width, height]`, axis-aligned.
    pub bounds: [f32; 4],
    /// Drawn this frame (not hidden, its anchor visible).
    pub visible: bool,
    /// The hand holding it, tethered or carried.
    pub held: Option<Role>,
    /// The samples of a stroke, oldest first.
    pub path: Option<Arc<Vec<P2>>>,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Counts published frames; `sig:watch` and custom recognisers run once per value.
    pub seq: u64,
    /// Capture time of the frame the hands came from.
    pub t_us: u64,
    /// Left, right.
    pub hands: [Option<HandView>; 2],
    /// The system pointer, while handOs moves it or once it has.
    pub pointer: Option<P2>,
    pub outputs: Vec<OutputView>,
    pub items: HashMap<Id, ItemView>,
    /// The topmost mode.
    pub mode: String,
}

impl Snapshot {
    pub fn hand(&self, role: Role) -> Option<&HandView> {
        self.hands[index(role)].as_ref()
    }

    /// An output by connector name; `None` means the primary one, or the first.
    pub fn output(&self, name: Option<&str>) -> Option<&OutputView> {
        match name {
            Some(name) => self.outputs.iter().find(|output| output.name == name),
            None => self
                .outputs
                .iter()
                .find(|output| output.primary)
                .or_else(|| self.outputs.first()),
        }
    }

    /// The item `role` holds, if any.
    pub fn held(&self, role: Role) -> Option<Id> {
        self.items
            .iter()
            .find(|(_, item)| item.held == Some(role))
            .map(|(id, _)| *id)
    }
}

/// A view of a synthetic hand on a 1600×1200 world, where one picture height is 1200 px.
#[cfg(any(test, feature = "testing"))]
pub fn synth_view(hand: &handos_hands::synth::SynthHand, track_id: u32, t_us: u64) -> HandView {
    let state = hand.state(track_id, t_us);
    let map = |p: P2| [p[0] * 1600.0, p[1] * 1200.0];
    let tips = [4, 8, 12].map(|i| map([state.image[i][0], state.image[i][1]]));
    let aim = std::array::from_fn(|axis| tips.iter().map(|tip| tip[axis]).sum::<f32>() / 3.0);
    HandView::new(&state, &state.image, &map, aim, &PinchModel::DEFAULT)
}

/// An open hand with its palm centre at `palm` (world pixels).
#[cfg(any(test, feature = "testing"))]
pub fn test_hand(role: Role, palm: P2) -> HandView {
    let at = [palm[0] / 1600.0, palm[1] / 1200.0];
    let mut view = synth_view(&handos_hands::synth::SynthHand::open(role, at), 1, 0);
    view.palm = palm;
    view
}

#[cfg(test)]
mod tests {
    use handos_hands::synth::SynthHand;

    use super::*;

    #[test]
    fn a_view_measures_the_hand_in_world_pixels() {
        let view = synth_view(&SynthHand::open(Role::Right, [0.5, 0.5]), 7, 0);
        assert!((view.palm[0] - 800.0).abs() < 0.1 && (view.palm[1] - 600.0).abs() < 0.1);
        // One hand unit is 0.12 picture heights; the palm's length may exceed its width.
        assert!(view.hu > 130.0 && view.hu < 190.0, "{}", view.hu);
        assert!(view.facing.unwrap() < 0.1);
        assert!(view.extension.unwrap().iter().all(|e| *e > 0.9));
        assert!(view.pinch[1] < 0.1);
        assert_eq!(view.pinch[0], 0.0);
    }

    #[test]
    fn roll_is_zero_upright_and_positive_leaning_right() {
        let roll = |roll| {
            let hand = SynthHand {
                roll,
                ..SynthHand::open(Role::Right, [0.5, 0.5])
            };
            synth_view(&hand, 1, 0).roll
        };
        assert!(roll(0.0).abs() < 0.05, "{}", roll(0.0));
        assert!((roll(0.5) - roll(0.0) - 0.5).abs() < 0.02, "{}", roll(0.5));
    }

    #[test]
    fn align_ignores_where_the_hand_is_and_how_it_is_turned() {
        let base = synth_view(&SynthHand::open(Role::Right, [0.5, 0.5]), 1, 0);
        for (role, at, roll, size) in [
            (Role::Right, [0.2, 0.7], 0.6, 0.09),
            (Role::Right, [0.7, 0.4], -1.2, 0.2),
            (Role::Left, [0.4, 0.4], 0.3, 0.12),
        ] {
            let hand = SynthHand {
                roll,
                size,
                ..SynthHand::open(role, at)
            };
            let view = synth_view(&hand, 1, 0);
            for (a, b) in base.align.unwrap().iter().zip(view.align.unwrap()) {
                assert!(
                    (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3,
                    "{role:?} {a:?} {b:?}"
                );
            }
        }
    }

    #[test]
    fn velocity_needs_the_same_hand() {
        let before = synth_view(&SynthHand::open(Role::Right, [0.5, 0.5]), 1, 0);
        let mut after = synth_view(&SynthHand::open(Role::Right, [0.51, 0.5]), 1, 0);
        after.track_velocity(Some(&before), 0.1);
        assert!((after.palm_velocity[0] - 160.0).abs() < 0.5, "{after:?}");
        let mut other = synth_view(&SynthHand::open(Role::Right, [0.51, 0.5]), 2, 0);
        other.track_velocity(Some(&before), 0.1);
        assert_eq!(other.palm_velocity, [0.0; 2]);
    }

    #[test]
    fn the_unnamed_output_is_the_primary_one() {
        let output = |name: &str, primary| OutputView {
            name: name.into(),
            rect: [0.0; 4],
            primary,
        };
        let mut world = Snapshot {
            outputs: vec![output("a", false), output("b", true)],
            ..Snapshot::default()
        };
        assert_eq!(world.output(None).unwrap().name, "b");
        world.outputs[1].primary = false;
        assert_eq!(world.output(None).unwrap().name, "a");
        assert!(world.output(Some("c")).is_none());
    }
}
