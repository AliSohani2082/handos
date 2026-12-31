use crate::{HandState, Landmarks, Role};

const PALM: [usize; 5] = [0, 5, 9, 13, 17];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Finger {
    Thumb,
    Index,
    Middle,
    Ring,
    Pinky,
}

impl Finger {
    pub const ALL: [Self; 5] = [
        Self::Thumb,
        Self::Index,
        Self::Middle,
        Self::Ring,
        Self::Pinky,
    ];

    /// The landmark number of the fingertip.
    pub const fn tip(self) -> usize {
        4 + self as usize * 4
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Thumb => "thumb",
            Self::Index => "index",
            Self::Middle => "middle",
            Self::Ring => "ring",
            Self::Pinky => "pinky",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|finger| finger.name() == name)
    }
}

/// A hand shape told apart by which fingers are straight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pose {
    Open,
    Fist,
    Point,
    Peace,
    ThumbUp,
    Other,
}

impl Pose {
    pub const NAMED: [Self; 5] = [
        Self::Open,
        Self::Point,
        Self::Peace,
        Self::ThumbUp,
        Self::Fist,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Fist => "fist",
            Self::Point => "point",
            Self::Peace => "peace",
            Self::ThumbUp => "thumb_up",
            Self::Other => "other",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::NAMED.into_iter().find(|pose| pose.name() == name)
    }

    /// How well the fingers fit the pose, 0..=1: the smallest margin by which its rule holds.
    /// `extension` is 0 for a curled finger and 1 for a straight one, thumb first; `thumb_out` is
    /// [`thumb_out`].
    pub fn score(self, extension: &[f32; 5], thumb_out: f32) -> f32 {
        let [thumb, index, middle, ring, pinky] = *extension;
        let curled = |fingers: &[f32]| fingers.iter().map(|e| 1.0 - e).fold(1.0, f32::min);
        // In a fist the thumb's own joints are nearly straight, too.
        let thumb_up = thumb.min(thumb_out);
        match self {
            Self::Open => extension.iter().copied().fold(1.0, f32::min),
            Self::Fist => (1.0 - thumb_up).min(curled(&[index, middle, ring, pinky])),
            Self::Point => index.min(curled(&[middle, ring, pinky])),
            Self::Peace => index.min(middle).min(curled(&[ring, pinky])),
            Self::ThumbUp => thumb_up.min(curled(&[index, middle, ring, pinky])),
            Self::Other => {
                let named = Self::NAMED.map(|pose| pose.score(extension, thumb_out));
                1.0 - named.into_iter().fold(0.0, f32::max)
            }
        }
    }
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
            let l = crate::local::local(&hand.raw.0, hand.aspect, hand.role)?;
            Some(crate::local::distance(&l, 4, tip))
        }
        PinchSpace::World => {
            let world = hand.raw.1.as_ref()?;
            let unit = hu_world(world);
            (unit > 1e-6).then(|| length(difference(world[4], world[tip])) / unit)
        }
        PinchSpace::Image => {
            let p = &hand.raw.0;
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

/// The angle at joint `i` in degrees: 180 between two bones in line.
fn angle(points: &Landmarks, i: usize) -> Option<f32> {
    let a = difference(points[i - 1], points[i]);
    let b = difference(points[i + 1], points[i]);
    let scale = length(a) * length(b);
    let dot = a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
    (scale > 1e-9).then(|| (dot / scale).clamp(-1.0, 1.0).acos().to_degrees())
}

/// How straight a finger is, from 0 curled up to 1.
///
/// Its middle joint alone hardly tells: in the recordings it is seen at 84° to 132° in a curled
/// finger, but at 141° in many a straight one. The way from its knuckle to its tip is 0.3 to 0.73 of
/// the finger's length in the first and 0.9 or more in the second. The thumb lies across the palm
/// when it is bent, and what tells there is the joint in the middle.
pub fn extension(points: &Landmarks, finger: Finger) -> Option<f32> {
    let tip = finger.tip();
    let part = |value: f32, from: f32, to: f32| ((value - from) / (to - from)).clamp(0.0, 1.0);
    if finger == Finger::Thumb {
        return angle(points, tip - 2).map(|angle| part(angle, 90.0, 160.0));
    }
    let way = |from: usize, to: usize| length(difference(points[to], points[from]));
    let long: f32 = (tip - 3..tip).map(|i| way(i, i + 1)).sum();
    (long > 1e-9).then(|| part(way(tip - 3, tip) / long, 0.65, 0.95))
}

/// The five fingers' extensions from the world landmarks, thumb first.
pub fn extensions(hand: &HandState) -> Option<[f32; 5]> {
    let world = hand.world.as_ref()?;
    let mut out = [0.0; 5];
    for (slot, finger) in out.iter_mut().zip(Finger::ALL) {
        *slot = extension(world, finger)?;
    }
    Some(out)
}

/// Whether the finger is curled up together with one beside it, as in a fist. When a hand closes, or
/// points, the thumb comes to lie on a finger with the two tips as close as in a pinch, which it is
/// not. In 1,261 recorded frames of pinches the finger never reached less than 0.86 of its length,
/// an extension of 0.7.
pub fn folded(hand: &HandState, finger: Finger) -> bool {
    let Some(world) = hand.world.as_ref() else {
        return false;
    };
    let curled = |i: usize| extension(world, Finger::ALL[i]).is_some_and(|e| e <= 0.3);
    let i = finger as usize;
    finger != Finger::Thumb
        && curled(i)
        && (1..5_usize).any(|beside| beside.abs_diff(i) == 1 && curled(beside))
}

/// 0 with the tip of the thumb on the index or middle finger, as in a fist, and 1 where it stands
/// clear of them. 0 without world landmarks.
pub fn thumb_out(hand: &HandState) -> f32 {
    let Some(world) = hand.world.as_ref() else {
        return 0.0;
    };
    let gap = [5, 6, 7, 9, 10, 11]
        .into_iter()
        .map(|i| to_bone(world[4], world[i], world[i + 1]))
        .fold(f32::INFINITY, f32::min);
    // Measured: 0.05 in a fist, 0.9 with the thumb up.
    ((gap / hu_world(world).max(1e-6) - 0.3) / 0.4).clamp(0.0, 1.0)
}

/// The distance from `p` to the line between `a` and `b`.
fn to_bone(p: [f32; 3], a: [f32; 3], b: [f32; 3]) -> f32 {
    let (bone, from) = (difference(b, a), difference(p, a));
    let dot = |u: [f32; 3], v: [f32; 3]| u.iter().zip(v).map(|(u, v)| u * v).sum::<f32>();
    let along = (dot(from, bone) / dot(bone, bone).max(1e-12)).clamp(0.0, 1.0);
    length(difference(from, bone.map(|x| x * along)))
}

pub fn pose_score(hand: &HandState, pose: Pose) -> Option<f32> {
    Some(pose.score(&extensions(hand)?, thumb_out(hand)))
}

/// The pose the fingers make, with its score; `Other` when no rule holds well enough. For the
/// arguments see [`Pose::score`].
pub fn pose_of(extension: &[f32; 5], thumb_out: f32) -> (Pose, f32) {
    let score = |pose: Pose| (pose, pose.score(extension, thumb_out));
    let named = Pose::NAMED.into_iter().map(score);
    named
        .into_iter()
        .find(|(_, score)| *score >= 0.7)
        .unwrap_or_else(|| score(Pose::Other))
}

pub fn pose(hand: &HandState) -> Pose {
    extensions(hand).map_or(Pose::Other, |extension| {
        pose_of(&extension, thumb_out(hand)).0
    })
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
    fn poses_are_told_apart_by_their_straight_fingers() {
        let label = |extension| pose_of(&extension, 1.0).0;
        assert_eq!(label([1.0; 5]), Pose::Open);
        assert_eq!(pose_of(&[1.0; 5], 0.0).0, Pose::Open);
        assert_eq!(label([0.2, 0.0, 0.0, 0.0, 0.0]), Pose::Fist);
        assert_eq!(pose_of(&[0.8, 0.0, 0.0, 0.0, 0.0], 0.1).0, Pose::Fist);
        assert_eq!(label([1.0, 0.0, 0.0, 0.0, 0.0]), Pose::ThumbUp);
        assert_eq!(label([0.3, 1.0, 0.1, 0.0, 0.0]), Pose::Point);
        assert_eq!(label([0.3, 1.0, 0.9, 0.0, 0.1]), Pose::Peace);
        assert_eq!(label([0.5; 5]), Pose::Other);
        assert_eq!(Pose::parse("thumb_up"), Some(Pose::ThumbUp));
        assert_eq!(Pose::parse("other"), None);
        // The score is the weakest finger's margin.
        assert!((Pose::Point.score(&[0.0, 0.9, 0.2, 0.0, 0.0], 0.0) - 0.8).abs() < 1e-6);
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
