//! A hand drawn from a small kinematic model instead of a camera: for tests, the offline demo
//! and synthetic traces. It has the proportions of the measured palm ([`PALM_TEMPLATE`]) and
//! fingers that bend at their knuckles, so every derived feature reads it like a tracked hand.
//!
//! The hand is posed in its own frame, in hand units: the wrist at the origin, y towards the
//! middle knuckle, x towards the thumb, and the palm side towards negative z.

use handos_proto::Hand;

use crate::{
    HandState, Landmarks, Quality, Role,
    features::Finger,
    local::{PALM, PALM_TEMPLATE},
};

/// Metres per hand unit in the world landmarks.
const METRES: f32 = 0.085;

/// For each finger: the way it leaves its base when straight, and its three bone lengths, as in the
/// recordings of open palms.
const FINGERS: [([f32; 3], [f32; 3]); 5] = [
    ([0.62, 0.62, -0.28], [0.64, 0.53, 0.44]),
    ([0.10, 1.0, -0.04], [0.62, 0.38, 0.32]),
    ([0.0, 1.0, -0.04], [0.68, 0.43, 0.34]),
    ([-0.09, 1.0, -0.04], [0.63, 0.40, 0.33]),
    ([-0.2, 1.0, -0.04], [0.49, 0.29, 0.29]),
];

/// How far each bone of a finger turns towards the palm, in radians.
type Bends = [f32; 3];
const CURLED: Bends = [1.45, 1.75, 1.0];

/// Where a finger meets the thumb. In the recordings it bends at the knuckle for that and hardly at
/// the next joint.
const fn pinching(finger: Finger) -> Bends {
    match finger {
        Finger::Index => [1.08, 0.55, 0.4],
        _ => [1.2, 0.75, 0.5],
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SynthHand {
    pub role: Role,
    /// The palm centre in mirrored image coordinates (0..=1 across and down the picture).
    pub at: [f32; 2],
    /// One hand unit (index to pinky knuckle) in picture heights. 0.12 is a hand at arm's
    /// length from a laptop webcam.
    pub size: f32,
    /// Radians; 0 with the fingers up, positive leaning right on screen.
    pub roll: f32,
    /// Radians about the hand's long axis: 0 with the palm to the camera, π with the back to it.
    pub turn: f32,
    /// Per finger, thumb first: 0 straight, 1 curled into the palm.
    pub curl: [f32; 5],
    /// Brings the thumb tip and this finger's tip to within this many hand units.
    pub pinch: Option<(Finger, f32)>,
    /// The curled finger the thumb rests on, as in a fist.
    pub thumb_on: Option<Finger>,
}

impl SynthHand {
    /// An open hand, palm to the camera, fingers up.
    pub fn open(role: Role, at: [f32; 2]) -> Self {
        Self {
            role,
            at,
            size: 0.12,
            roll: 0.0,
            turn: 0.0,
            curl: [0.0; 5],
            pinch: None,
            thumb_on: None,
        }
    }

    pub fn fist(role: Role, at: [f32; 2]) -> Self {
        Self {
            curl: [0.0, 1.0, 1.0, 1.0, 1.0],
            thumb_on: Some(Finger::Middle),
            ..Self::open(role, at)
        }
    }

    /// Thumb and index tips `gap` hand units apart, the other fingers relaxed. About 0.1 reads
    /// as a closed pinch and 0.8 as an open one.
    pub fn pinching(role: Role, at: [f32; 2], gap: f32) -> Self {
        Self {
            curl: [0.0, 0.0, 0.25, 0.35, 0.4],
            pinch: Some((Finger::Index, gap)),
            ..Self::open(role, at)
        }
    }

    /// The 21 landmarks in the hand's own frame, in hand units.
    pub fn shape(&self) -> [[f32; 3]; 21] {
        let mut p = [[0.0; 3]; 21];
        for (i, &joint) in PALM.iter().enumerate() {
            p[joint] = PALM_TEMPLATE[i];
        }
        for finger in Finger::ALL {
            let curl = self.curl[finger as usize].clamp(0.0, 1.0);
            if finger == Finger::Thumb {
                let base = p[1];
                let (direction, bones) = FINGERS[0];
                let (mut direction, mut at) = (unit(direction), base);
                for (i, (bone, bend)) in bones.into_iter().zip([0.25, 0.7, 0.9]).enumerate() {
                    // It folds across the palm, towards the little finger.
                    direction = unit([
                        direction[0] - bend * curl,
                        direction[1] + 0.2 * bend * curl,
                        direction[2] - 0.1 * bend * curl,
                    ]);
                    at = std::array::from_fn(|k| at[k] + direction[k] * bone);
                    p[2 + i] = at;
                }
            } else {
                bend(&mut p, finger, CURLED.map(|bend| bend * curl));
            }
        }
        if let Some(finger) = self.thumb_on.filter(|finger| *finger != Finger::Thumb) {
            let [a, b] = [p[finger.tip() - 2], p[finger.tip() - 1]];
            let mut on: [f32; 3] = std::array::from_fn(|k| (a[k] + b[k]) / 2.0);
            on[2] -= 0.1; // as thick as a finger is
            reach(&mut p, [1, 2, 3, 4], on);
        }
        if let Some((finger, gap)) = self.pinch
            && finger != Finger::Thumb
        {
            let tip = finger.tip();
            bend(&mut p, finger, pinching(finger));
            let meet = p[tip];
            let half = gap.max(0.0) / 2.0;
            // The tips part along the line between the thumb's base and the finger's.
            let apart = unit(std::array::from_fn(|k| p[tip - 3][k] - p[1][k]));
            reach(
                &mut p,
                [1, 2, 3, 4],
                std::array::from_fn(|k| meet[k] - apart[k] * half),
            );
            reach(
                &mut p,
                [tip - 3, tip - 2, tip - 1, tip],
                std::array::from_fn(|k| meet[k] + apart[k] * half),
            );
        }
        p
    }

    /// The shape turned to the camera, still in hand units, in mirrored picture axes (x right,
    /// y down, z away from the camera), relative to the palm centre.
    fn posed(&self) -> [[f32; 3]; 21] {
        let (turn_sin, turn_cos) = self.turn.sin_cos();
        let (roll_sin, roll_cos) = self.roll.sin_cos();
        let side = if self.role == Role::Left { -1.0 } else { 1.0 };
        let turned = self.shape().map(|[x, y, z]| {
            // About the long axis first, then into picture axes (thumb left for a right hand
            // showing its palm, fingers up), then the lean.
            let (x, z) = (x * turn_cos + z * turn_sin, z * turn_cos - x * turn_sin);
            let (x, y) = (-x * side, -y);
            [x * roll_cos - y * roll_sin, x * roll_sin + y * roll_cos, z]
        });
        let centre: [f32; 3] = std::array::from_fn(|k| {
            [0, 5, 9, 13, 17].iter().map(|&i| turned[i][k]).sum::<f32>() / 5.0
        });
        turned.map(|p| std::array::from_fn(|k| p[k] - centre[k]))
    }

    /// Mirrored image landmarks, as [`crate::HandState::image`] holds them.
    pub fn image(&self, aspect: f32) -> Landmarks {
        self.posed().map(|[x, y, z]| {
            [
                self.at[0] + x * self.size / aspect,
                self.at[1] + y * self.size,
                z * self.size / aspect,
            ]
        })
    }

    /// World landmarks in metres and original camera axes.
    pub fn world(&self) -> Landmarks {
        self.posed()
            .map(|[x, y, z]| [-x * METRES, y * METRES, z * METRES])
    }

    /// The hand as a tracker would send it: not mirrored.
    pub fn packet(&self, track_id: u32, aspect: f32) -> Hand {
        Hand {
            track_id,
            handedness: self.role,
            handedness_score: 0.98,
            presence: 0.99,
            landmarks: self.image(aspect).map(|[x, y, z]| [1.0 - x, y, z]),
            world: Some(self.world()),
        }
    }

    /// The hand as conditioning would leave it, standing still.
    pub fn state(&self, track_id: u32, t_capture_us: u64) -> HandState {
        let aspect = 4.0 / 3.0;
        let (image, world) = (self.image(aspect), Some(self.world()));
        HandState {
            role: self.role,
            track_id,
            quality: Quality::Tracked,
            image,
            world,
            raw: (image, world),
            velocity: [[0.0; 2]; 21],
            t_capture_us,
            aspect,
        }
    }
}

fn unit([x, y, z]: [f32; 3]) -> [f32; 3] {
    let n = x.hypot(y).hypot(z).max(1e-6);
    [x / n, y / n, z / n]
}

/// Bends a finger other than the thumb, starting from its knuckle.
fn bend(p: &mut [[f32; 3]; 21], finger: Finger, bends: Bends) {
    let ([x, y, z], bones) = FINGERS[finger as usize];
    let along = x.hypot(y);
    let mut angle = (-z).atan2(along);
    for (i, (bone, bend)) in bones.into_iter().zip(bends).enumerate() {
        angle += bend;
        // Past a quarter turn it points back towards the wrist.
        let flat = angle.cos() / along;
        let direction = [x * flat, y * flat, -angle.sin()];
        let joint = finger.tip() - 3 + i;
        p[joint + 1] = std::array::from_fn(|k| p[joint][k] + direction[k] * bone);
    }
}

/// Moves a finger's tip to `target`, keeping its bone lengths (FABRIK).
fn reach(p: &mut [[f32; 3]; 21], chain: [usize; 4], target: [f32; 3]) {
    let bones: [f32; 3] = std::array::from_fn(|i| length(p[chain[i]], p[chain[i + 1]]));
    let root = p[chain[0]];
    let mut q = chain.map(|i| p[i]);
    for _ in 0..40 {
        q[3] = target;
        for i in (0..3).rev() {
            q[i] = towards(q[i + 1], q[i], bones[i]);
        }
        q[0] = root;
        for i in 0..3 {
            q[i + 1] = towards(q[i], q[i + 1], bones[i]);
        }
    }
    for (i, joint) in chain.into_iter().enumerate() {
        p[joint] = q[i];
    }
}

fn length(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

/// The point `distance` from `from` in the direction of `to`.
fn towards(from: [f32; 3], to: [f32; 3], distance: f32) -> [f32; 3] {
    let d = unit(std::array::from_fn(|k| to[k] - from[k]));
    std::array::from_fn(|k| from[k] + d[k] * distance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::{Pose, extensions, facing, folded, palm_center, pinch, pose_score};

    #[test]
    fn an_open_hand_reads_as_open_and_facing() {
        for role in [Role::Left, Role::Right] {
            let hand = SynthHand::open(role, [0.4, 0.6]).state(1, 0);
            assert!(pose_score(&hand, Pose::Open).unwrap() > 0.9, "{role:?}");
            assert!(facing(&hand).unwrap() < 0.1, "{role:?}");
            let palm = palm_center(&hand.image);
            assert!((palm[0] - 0.4).abs() < 1e-4 && (palm[1] - 0.6).abs() < 1e-4);
            assert!(pinch(&hand, Finger::Index).unwrap().strength < 0.1);
        }
    }

    #[test]
    fn a_turned_hand_shows_its_back() {
        for role in [Role::Left, Role::Right] {
            let hand = SynthHand {
                turn: std::f32::consts::PI,
                ..SynthHand::open(role, [0.5, 0.5])
            };
            assert!(facing(&hand.state(1, 0)).unwrap() > 0.9, "{role:?}");
        }
    }

    #[test]
    fn a_fist_reads_as_a_fist() {
        let hand = SynthHand::fist(Role::Right, [0.5, 0.5]).state(1, 0);
        for pose in Pose::NAMED {
            let score = pose_score(&hand, pose).unwrap();
            assert_eq!(score > 0.5, pose == Pose::Fist, "{pose:?}: {score}");
        }
        assert!(folded(&hand, Finger::Index) && folded(&hand, Finger::Middle));

        // A finger that comes to the thumb alone is on its way to a pinch, however bent it is.
        let mut alone = SynthHand::open(Role::Right, [0.5, 0.5]);
        alone.curl[Finger::Ring as usize] = 1.0;
        assert!(!folded(&alone.state(1, 0), Finger::Ring));
    }

    /// In the recordings its joint is at about 150° when clicking and at 158° when plucking.
    #[test]
    fn a_pinching_finger_is_hardly_bent() {
        for finger in [Finger::Index, Finger::Middle, Finger::Ring, Finger::Pinky] {
            for gap in [0.05, 0.3, 0.9] {
                let hand = SynthHand {
                    pinch: Some((finger, gap)),
                    ..SynthHand::open(Role::Right, [0.5; 2])
                };
                let straight = extensions(&hand.state(1, 0)).unwrap()[finger as usize];
                assert!(straight > 0.4, "{finger:?} at {gap}: {straight}");
                let [thumb, tip] = [4, finger.tip()].map(|i| hand.shape()[i]);
                assert!(
                    (length(thumb, tip) - gap).abs() < 0.1,
                    "{finger:?} at {gap}"
                );
            }
        }
    }

    #[test]
    fn the_pinch_gap_sets_the_pinch_strength() {
        for role in [Role::Left, Role::Right] {
            let strength = |gap| {
                let hand = SynthHand::pinching(role, [0.5, 0.5], gap).state(1, 0);
                pinch(&hand, Finger::Index).unwrap().strength
            };
            assert!(strength(0.1) > 0.95, "{role:?}: {}", strength(0.1));
            assert!(strength(0.8) < 0.05, "{role:?}: {}", strength(0.8));
            assert!(
                strength(0.4) > 0.2 && strength(0.4) < 0.8,
                "{}",
                strength(0.4)
            );
        }
    }

    #[test]
    fn bones_keep_their_length_while_the_hand_moves() {
        let open = SynthHand::open(Role::Right, [0.5, 0.5]).shape();
        let pinch = SynthHand::pinching(Role::Right, [0.5, 0.5], 0.1).shape();
        for (a, b) in [(5, 6), (6, 7), (7, 8), (1, 2), (2, 3), (3, 4)] {
            assert!((length(open[a], open[b]) - length(pinch[a], pinch[b])).abs() < 1e-3);
        }
    }
}
