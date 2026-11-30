use crate::{HandState, Landmarks, Role};

const PALM: [usize; 5] = [0, 5, 9, 13, 17];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finger {
    Thumb,
    Index,
    Middle,
    Ring,
    Pinky,
}

impl Finger {
    const ALL: [Self; 5] = [
        Self::Thumb,
        Self::Index,
        Self::Middle,
        Self::Ring,
        Self::Pinky,
    ];

    fn tip(self) -> usize {
        4 + self as usize * 4
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pose {
    Open,
    Fist,
    Other,
}

#[derive(Clone, Copy)]
pub struct Pinch {
    pub strength: f32,
    pub point: [f32; 2],
}

pub fn palm_center(points: &Landmarks) -> [f32; 2] {
    std::array::from_fn(|axis| {
        PALM.iter().map(|&i| points[i][axis]).sum::<f32>() / PALM.len() as f32
    })
}

pub fn hu_screen(points: &Landmarks) -> f32 {
    let distance =
        |a: usize, b: usize| (points[a][0] - points[b][0]).hypot(points[a][1] - points[b][1]);
    distance(5, 17).max(0.8 * distance(0, 9))
}

fn difference(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}

fn length([x, y, z]: [f32; 3]) -> f32 {
    x.hypot(y).hypot(z)
}

pub fn hu_world(points: &Landmarks) -> f32 {
    length(difference(points[5], points[17]))
}

pub fn facing(hand: &HandState) -> Option<f32> {
    let world = hand.world.as_ref()?;
    let [ax, ay, az] = difference(world[5], world[0]);
    let [bx, by, bz] = difference(world[17], world[0]);
    let normal = [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx];
    let norm = length(normal);
    let sign = if hand.role == Role::Left { -1.0 } else { 1.0 };
    (norm > 1e-9).then(|| (1.0 + sign * normal[2] / norm) * 0.5)
}

/// Which landmarks the thumb-to-fingertip distance is measured on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinchSpace {
    /// MediaPipe's metric world landmarks, in `hu_world`. Robust to hand rotation, but on real
    /// clicks the gap never closes below about 0.4 hu (plan B10 RESULT).
    World,
    /// Image landmarks, in `hu_screen`. Closes to about 0.1 hu on real clicks; shrinks as the
    /// hand turns edge-on.
    Image,
    /// The wrist-fixed frame (`local`): image landmarks with their depth, in 3D hand units, so
    /// turning the hand changes nothing.
    Local,
}

/// How a thumb-to-fingertip distance (in hand units) becomes a pinch strength: 0 at `open_hu`
/// or wider, 1 at `closed_hu` or closer. `handos calibrate` measures both per user (Task D7).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PinchModel {
    pub space: PinchSpace,
    pub open_hu: f32,
    pub closed_hu: f32,
}

impl PinchModel {
    /// The Tracking spec's formula (B5): world distance, open 0.60 hu, closed 0.20 hu.
    pub const SPEC: Self = Self {
        space: PinchSpace::World,
        open_hu: 0.60,
        closed_hu: 0.20,
    };

    /// The M1 default: the spec's anchors in the wrist-fixed frame. On the B10 click recording
    /// the world gap never closed past 0.4 hu, while the image gap closes to about 0.1 hu. The
    /// wrist-fixed frame measures that image gap in 3D, so turning the hand does not change it:
    /// 49 of 50 recorded clicks fire, 2 presses fall outside their windows (4 with the 2D image
    /// distance), and the palm and pluck traces press nothing.
    pub const DEFAULT: Self = Self {
        space: PinchSpace::Local,
        open_hu: 0.60,
        closed_hu: 0.20,
    };

    pub fn strength(&self, distance_hu: f32) -> f32 {
        let span = self.open_hu - self.closed_hu;
        if span <= 1e-6 {
            return 0.0;
        }
        ((self.open_hu - distance_hu) / span).clamp(0.0, 1.0)
    }
}

impl Default for PinchModel {
    fn default() -> Self {
        Self::DEFAULT
    }
}

pub fn pinch_strength(distance_hu: f32) -> f32 {
    PinchModel::SPEC.strength(distance_hu)
}

/// The thumb-to-fingertip distance in hand units of `space`.
pub fn pinch_distance(hand: &HandState, finger: Finger, space: PinchSpace) -> Option<f32> {
    if finger == Finger::Thumb {
        return None;
    }
    let tip = finger.tip();
    match space {
        PinchSpace::Local => {
            let l = crate::local::local(&hand.image, hand.aspect, hand.role)?;
            Some(crate::local::distance(&l, 4, tip))
        }
        PinchSpace::World => {
            let world = hand.world.as_ref()?;
            let unit = hu_world(world);
            (unit > 1e-6).then(|| length(difference(world[4], world[tip])) / unit)
        }
        PinchSpace::Image => {
            let p = &hand.image;
            let unit = hu_screen(p);
            (unit > 1e-6).then(|| (p[4][0] - p[tip][0]).hypot(p[4][1] - p[tip][1]) / unit)
        }
    }
}

pub fn pinch_with(hand: &HandState, finger: Finger, model: &PinchModel) -> Option<Pinch> {
    let distance = pinch_distance(hand, finger, model.space)?;
    let tip = finger.tip();
    Some(Pinch {
        strength: model.strength(distance),
        point: std::array::from_fn(|axis| (hand.image[4][axis] + hand.image[tip][axis]) * 0.5),
    })
}

pub fn pinch(hand: &HandState, finger: Finger) -> Option<Pinch> {
    pinch_with(hand, finger, &PinchModel::DEFAULT)
}

pub fn extension(points: &Landmarks, finger: Finger) -> Option<f32> {
    let joint = finger.tip() - 2;
    let a = difference(points[joint - 1], points[joint]);
    let b = difference(points[joint + 1], points[joint]);
    let scale = length(a) * length(b);
    if scale <= 1e-9 {
        return None;
    }
    let dot = a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
    let angle = (dot / scale).clamp(-1.0, 1.0).acos().to_degrees();
    Some(((angle - 90.0) / 70.0).clamp(0.0, 1.0))
}

pub fn pose_score(hand: &HandState, pose: Pose) -> Option<f32> {
    let world = hand.world.as_ref()?;
    match pose {
        Pose::Open => Finger::ALL.iter().try_fold(1.0_f32, |score, &finger| {
            Some(score.min(extension(world, finger)?))
        }),
        Pose::Fist => Finger::ALL[1..].iter().try_fold(1.0_f32, |score, &finger| {
            Some(score.min(1.0 - extension(world, finger)?))
        }),
        Pose::Other => Some(1.0 - pose_score(hand, Pose::Open)?.max(pose_score(hand, Pose::Fist)?)),
    }
}

pub fn pose(hand: &HandState) -> Pose {
    for pose in [Pose::Open, Pose::Fist] {
        if pose_score(hand, pose).is_some_and(|score| score >= 0.7) {
            return pose;
        }
    }
    Pose::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinch_strength_endpoints() {
        assert!((pinch_strength(0.2) - 1.0).abs() < 1e-6);
        assert_eq!(pinch_strength(0.6), 0.0);
    }

    #[test]
    fn a_model_maps_its_anchors_to_zero_and_one() {
        let model = PinchModel {
            space: PinchSpace::Image,
            open_hu: 0.8,
            closed_hu: 0.3,
        };
        assert_eq!(model.strength(0.8), 0.0);
        assert_eq!(model.strength(0.3), 1.0);
        assert!((model.strength(0.55) - 0.5).abs() < 1e-6);
        assert_eq!(model.strength(2.0), 0.0);
        assert_eq!(model.strength(0.0), 1.0);
    }

    #[test]
    fn a_degenerate_model_never_pinches() {
        let model = PinchModel {
            space: PinchSpace::World,
            open_hu: 0.3,
            closed_hu: 0.3,
        };
        assert_eq!(model.strength(0.0), 0.0);
    }
}
