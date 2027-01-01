//! Choreographies: what a pair of hands does, written down as key poses in a JSON file. They
//! stand in for a person in front of the camera in tests and offline renderings.

use std::{collections::BTreeMap, path::PathBuf};

use handos_gesture::aim::fingertips;
use handos_hands::{Landmarks, Role, identity::index, synth::SynthHand};
use handos_model::Finger;
use handos_proto::{Hand, HandFrame};
use serde::Deserialize;
use serde_json::Value;

use crate::{Config, DEFAULT_BOX};

/// Width over height of the camera picture.
const ASPECT: f32 = 4.0 / 3.0;
/// How long after its picture a frame leaves the tracker.
const TRACKER_US: u64 = 20_000;
/// Between two keys that are less than this apart, in seconds, a hand does something that has to be
/// quick: it pinches, shakes or swipes.
const QUICK_S: f32 = 0.21;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub title: String,
    /// What happens, in a sentence or two.
    pub about: String,
    /// The script it is for, from the folder this file is in. The starter script without one.
    pub script: Option<PathBuf>,
    /// What to say to the person, and when.
    #[serde(default)]
    pub steps: Vec<Step>,
    /// What handOs does about it, one after the other, as `tools/testbench` names it.
    #[serde(default)]
    pub expect: Vec<String>,
    /// Both in the order of time.
    #[serde(default)]
    pub left: Vec<Key>,
    #[serde(default)]
    pub right: Vec<Key>,
    /// What providers answer, by `provider.method`, and web addresses, by `GET https://…`, one
    /// after the other.
    #[serde(default)]
    pub answers: BTreeMap<String, Vec<Value>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Seconds.
    pub t: f32,
    pub say: String,
}

/// How a hand is at one moment. What a key leaves out stays as it was, and so does the palm where
/// neither `at` nor `tip` moves it. In between, the hand moves smoothly through all keys.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    /// Seconds.
    t: f32,
    /// The palm centre as in a mirror: 0 to 1 across and down the picture.
    at: Option<[f32; 2]>,
    /// Instead of `at`: where the two fingers of a pinch meet, or else the tip of the index finger
    /// is.
    tip: Option<Tip>,
    pose: Option<Pose>,
    /// Degrees; positive leans right.
    roll: Option<f32>,
    /// Degrees: 0 shows the palm, 180 the back.
    turn: Option<f32>,
    /// One hand unit in picture heights.
    size: Option<f32>,
    /// The hand leaves the picture, or comes back.
    gone: Option<bool>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(untagged)]
enum Tip {
    /// 0 to 1 across and down a 16:9 screen that handOs runs on with its first settings.
    Screen([f32; 2]),
    On(Spot),
}

/// A place on the other hand.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Spot {
    /// The middle of its palm.
    Palm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pose {
    Open,
    Fist,
    Point,
    /// Pointing, with the index finger bent as after plucking something.
    Flick,
    Peace,
    ThumbUp,
    /// Thumb and index finger a little apart, about to pinch.
    Ready,
    Pinch,
    ReadyMiddle,
    PinchMiddle,
    ReadyRing,
    PinchRing,
}

impl Pose {
    fn of(self, mut hand: SynthHand) -> SynthHand {
        let pinch = |finger, gap| Some((finger, gap));
        hand.thumb_on = match self {
            Self::Fist | Self::Point | Self::Flick => Some(Finger::Middle),
            Self::Peace => Some(Finger::Ring),
            _ => None,
        };
        (hand.curl, hand.pinch) = match self {
            Self::Open => ([0.0; 5], None),
            Self::Fist | Self::ThumbUp => ([0.0, 1.0, 1.0, 1.0, 1.0], None),
            Self::Point => ([0.0, 0.0, 1.0, 1.0, 1.0], None),
            Self::Flick => ([0.0, 0.45, 1.0, 1.0, 1.0], None),
            Self::Peace => ([0.0, 0.0, 0.0, 1.0, 1.0], None),
            Self::Ready => ([0.0, 0.0, 0.25, 0.35, 0.4], pinch(Finger::Index, 0.9)),
            Self::Pinch => ([0.0, 0.0, 0.25, 0.35, 0.4], pinch(Finger::Index, 0.08)),
            Self::ReadyMiddle => ([0.0, 0.1, 0.0, 0.3, 0.4], pinch(Finger::Middle, 0.9)),
            Self::PinchMiddle => ([0.0, 0.1, 0.0, 0.3, 0.4], pinch(Finger::Middle, 0.08)),
            Self::ReadyRing => ([0.0, 0.0, 0.1, 0.0, 0.3], pinch(Finger::Ring, 0.9)),
            Self::PinchRing => ([0.0, 0.0, 0.1, 0.0, 0.3], pinch(Finger::Ring, 0.08)),
        };
        hand
    }

    /// The other finger of a pinch, or the index finger.
    fn finger(self) -> Finger {
        match self {
            Self::ReadyMiddle | Self::PinchMiddle => Finger::Middle,
            Self::ReadyRing | Self::PinchRing => Finger::Ring,
            _ => Finger::Index,
        }
    }

    /// The pose that tells where the hand aims: a pinch does not move that, except with the ring
    /// finger.
    fn relaxed(self) -> Self {
        match self {
            Self::Pinch => Self::Ready,
            Self::PinchMiddle => Self::ReadyMiddle,
            pose => pose,
        }
    }

    /// The palm centre that brings this pose's fingertip or pinch to `tip`; `other` is the centre
    /// of the other palm.
    fn reaching(self, tip: Tip, hand: SynthHand, other: [f32; 2]) -> [f32; 2] {
        let hand = SynthHand {
            at: [0.5; 2],
            ..hand
        };
        let points = self.of(hand).image(ASPECT);
        let point: [f32; 2] = if self.of(hand).pinch.is_some() {
            let finger = points[self.finger().tip()];
            std::array::from_fn(|k| (points[4][k] + finger[k]) / 2.0)
        } else {
            [points[8][0], points[8][1]]
        };
        let tip = match tip {
            Tip::Screen(tip) => tip,
            Tip::On(Spot::Palm) => return std::array::from_fn(|k| 0.5 + other[k] - point[k]),
        };
        // The hand box spans the screen with the point the hand aims with, which stays where the
        // relaxed fingers had it. Around that, the hand is drawn in its own size.
        let aim = fingertips(&self.relaxed().of(hand).image(ASPECT));
        let height = Config::default().hand_scale;
        let size = [height * ASPECT * 9.0 / 16.0, height];
        let [low, high] = DEFAULT_BOX;
        std::array::from_fn(|k| {
            let aimed = tip[k] - (point[k] - aim[k]) * size[k];
            0.5 + low[k] + aimed * (high[k] - low[k]) - aim[k]
        })
    }
}

/// A key with everything filled in.
#[derive(Clone, Copy)]
struct State {
    t: f32,
    at: [f32; 2],
    pose: Pose,
    roll: f32,
    turn: f32,
    size: f32,
    gone: bool,
}

/// `other` is what the other hand does.
fn states(keys: &[Key], role: Role, other: &[Key]) -> impl Iterator<Item = State> {
    let first = State {
        t: 0.0,
        at: [0.5, 0.5],
        pose: Pose::Open,
        roll: 0.0,
        turn: 0.0,
        size: 0.12,
        gone: false,
    };
    keys.iter().scan(first, move |last, key| {
        *last = State {
            t: key.t,
            at: key.at.unwrap_or(last.at),
            pose: key.pose.unwrap_or(last.pose),
            roll: key.roll.unwrap_or(last.roll),
            turn: key.turn.unwrap_or(last.turn),
            size: key.size.unwrap_or(last.size),
            gone: key.gone.unwrap_or(last.gone),
        };
        if let Some(tip) = key.tip {
            let other = match tip {
                Tip::On(Spot::Palm) => {
                    let role = [Role::Right, Role::Left][index(role)];
                    moment(other, role, &[], key.t).map_or(last.at, |other| other.hand.at)
                }
                Tip::Screen(_) => last.at,
            };
            last.at = last.pose.reaching(tip, last.hand(role), other);
        }
        Some(*last)
    })
}

impl State {
    fn hand(&self, role: Role) -> SynthHand {
        SynthHand {
            size: self.size,
            roll: self.roll.to_radians(),
            turn: self.turn.to_radians(),
            ..SynthHand::open(role, self.at)
        }
    }
}

/// A hand between two keys.
struct Moment {
    hand: SynthHand,
    /// From this pose to that one, 0 to 1.
    poses: [Pose; 2],
    blend: f32,
}

/// The hand at `t`, if it is there. `other` is what the other one does.
fn moment(keys: &[Key], role: Role, other: &[Key], t: f32) -> Option<Moment> {
    let states: Vec<State> = states(keys, role, other).collect();
    // The last key it has reached.
    let i = states.iter().rposition(|state| state.t <= t)?;
    let (a, b) = (states[i], states[(i + 1).min(states.len() - 1)]);
    if a.gone {
        return None;
    }
    let s = if b.t > a.t {
        (t - a.t) / (b.t - a.t)
    } else {
        0.0
    };
    let glide = |value: fn(&State) -> f32| {
        let value = |k: usize| value(&states[k]);
        glide(|k| states[k].t, value, states.len(), i, s)
    };
    let hand = State {
        at: [glide(|state| state.at[0]), glide(|state| state.at[1])],
        roll: glide(|state| state.roll),
        turn: glide(|state| state.turn),
        size: glide(|state| state.size),
        ..a
    };
    Some(Moment {
        hand: hand.hand(role),
        poses: [a.pose, b.pose],
        blend: s * s * (3.0 - 2.0 * s),
    })
}

/// A value on its way from key `i` to the next one, `s` of the way there: a smooth curve through
/// all keys that never swings past one (Fritsch and Carlson's monotone cubic).
fn glide(
    time: impl Fn(usize) -> f32,
    value: impl Fn(usize) -> f32,
    count: usize,
    i: usize,
    s: f32,
) -> f32 {
    if i + 1 >= count {
        return value(i);
    }
    let span = |k: usize| time(k + 1) - time(k);
    let slope = |k: usize| {
        let span = span(k);
        if span > 0.0 {
            (value(k + 1) - value(k)) / span
        } else {
            0.0
        }
    };
    // How fast it passes a key; it rests at the first, the last and every turning point.
    let speed = |k: usize| {
        if k == 0 || k + 1 == count {
            return 0.0;
        }
        let (before, after) = (slope(k - 1), slope(k));
        if before * after <= 0.0 {
            return 0.0;
        }
        let (a, b) = (span(k - 1) + 2.0 * span(k), 2.0 * span(k - 1) + span(k));
        (a + b) / (a / before + b / after)
    };
    let (r, h) = (1.0 - s, span(i));
    (1.0 + 2.0 * s) * r * r * value(i)
        + s * r * r * h * speed(i)
        + s * s * (3.0 - 2.0 * s) * value(i + 1)
        - s * s * r * h * speed(i + 1)
}

/// The hand at `t` as the tracker reports it.
fn hand(keys: &[Key], role: Role, other: &[Key], t: f32) -> Option<Hand> {
    let Moment { hand, poses, blend } = moment(keys, role, other, t)?;
    // Between two poses every joint takes the straight way.
    let [from, to] = poses.map(|pose| pose.of(hand).packet(role as u32 + 1, ASPECT));
    let mix = |a: &Landmarks, b: &Landmarks| {
        std::array::from_fn(|i| std::array::from_fn(|k| a[i][k] + (b[i][k] - a[i][k]) * blend))
    };
    let world = from.world.zip(to.world);
    Some(Hand {
        landmarks: mix(&from.landmarks, &to.landmarks),
        world: world.map(|(from, to)| mix(&from, &to)),
        ..from
    })
}

impl Scenario {
    pub fn parse(json: &str) -> Result<Self, serde_json::Error> {
        let scenario: Self = serde_json::from_str(json)?;
        for keys in [&scenario.left, &scenario.right] {
            if let Some(pair) = keys.windows(2).find(|pair| pair[1].t < pair[0].t) {
                let text = format!("the key at {} s comes after a later one", pair[1].t);
                return Err(serde::de::Error::custom(text));
            }
            if let Some(key) = keys.iter().find(|k| k.at.is_some() && k.tip.is_some()) {
                let text = format!("the key at {} s has both `at` and `tip`", key.t);
                return Err(serde::de::Error::custom(text));
            }
        }
        Ok(scenario)
    }

    /// The same for somebody who follows it at a `speed` of, say, 0.5. Only what is quick keeps its
    /// speed: a slow shake is none.
    pub fn slowed(&self, speed: f32) -> Self {
        let pairs = [&self.left, &self.right].map(|keys| keys.windows(2));
        let mut quick: Vec<[f32; 2]> = pairs
            .into_iter()
            .flatten()
            .map(|pair| [pair[0].t, pair[1].t])
            .filter(|[from, to]| to - from < QUICK_S)
            .collect();
        quick.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let later = |t: f32| {
            let (mut kept, mut end) = (0.0, 0.0_f32);
            for [from, to] in &quick {
                kept += (to.min(t) - from.max(end)).max(0.0);
                end = end.max(*to);
            }
            t + (t - kept) * (1.0 / speed - 1.0)
        };
        let mut slowed = self.clone();
        for key in slowed.left.iter_mut().chain(&mut slowed.right) {
            key.t = later(key.t);
        }
        for step in &mut slowed.steps {
            step.t = later(step.t);
        }
        slowed
    }

    /// Until the last key or word, in seconds.
    pub fn seconds(&self) -> f32 {
        let keys = self.left.iter().chain(&self.right).map(|key| key.t);
        let steps = self.steps.iter().map(|step| step.t);
        keys.chain(steps).fold(0.0, f32::max)
    }

    /// What the tracker sends for the picture taken `seconds` into the choreography, at `t_us`.
    pub fn frame(&self, seconds: f32, t_us: u64, seq: u32) -> HandFrame {
        let left = hand(&self.left, Role::Left, &self.right, seconds);
        let right = hand(&self.right, Role::Right, &self.left, seconds);
        HandFrame {
            flags: handos_proto::FLAG_WORLD,
            seq,
            t_capture_us: t_us,
            t_emit_us: t_us + TRACKER_US,
            hands: left.into_iter().chain(right).collect(),
        }
    }

    /// All its frames, the first at `start_us`.
    pub fn frames(&self, fps: u32, start_us: u64) -> impl Iterator<Item = HandFrame> {
        let count = (self.seconds() * fps as f32).ceil() as u32;
        (0..=count).map(move |i| {
            let t_us = start_us + u64::from(i) * 1_000_000 / u64::from(fps);
            self.frame(i as f32 / fps as f32, t_us, i)
        })
    }

    /// What to say at `t`.
    pub fn say(&self, t: f32) -> Option<&str> {
        let step = self.steps.iter().rev().find(|step| step.t <= t)?;
        Some(&step.say)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scenario(right: &str) -> Scenario {
        let json = format!(r#"{{"title": "t", "about": "a", "right": {right}}}"#);
        Scenario::parse(&json).unwrap()
    }

    fn middle_knuckle(frame: &HandFrame) -> Option<[f32; 3]> {
        frame.hands.first().map(|hand| hand.landmarks[9])
    }

    #[test]
    fn a_hand_moves_between_its_keys_and_leaves() {
        let s = scenario(
            r#"[{"t": 1, "at": [0.2, 0.5]}, {"t": 2, "at": [0.6, 0.5]}, {"t": 3}, {"t": 3, "gone": true}, {"t": 4}]"#,
        );
        assert_eq!(s.seconds(), 4.0);
        let x = |t| middle_knuckle(&s.frame(t, 0, 0)).map(|p| p[0]);
        assert_eq!(x(0.5), None);
        // The tracker's picture is not mirrored.
        let [start, half, end, held] = [1.0, 1.5, 2.0, 2.9].map(|t| x(t).unwrap());
        assert!((start - half - 0.2).abs() < 1e-4 && (half - end - 0.2).abs() < 1e-4);
        assert!((end - held).abs() < 1e-6);
        assert_eq!(x(3.0), None);
        assert_eq!(s.frames(30, 5_000_000).count(), 121);
    }

    #[test]
    fn poses_blend_and_read_as_what_they_are_called() {
        use handos_hands::{
            HandState,
            features::{PinchModel, pinch_with},
        };
        let s = scenario(r#"[{"t": 0, "pose": "ready"}, {"t": 1, "pose": "pinch"}]"#);
        let strength = |t: f32| {
            let hand = s.frame(t, 0, 0).hands.remove(0);
            let image = hand.landmarks.map(|[x, y, z]| [1.0 - x, y, z]);
            let hand = HandState {
                image,
                world: hand.world,
                raw: (image, hand.world),
                ..SynthHand::open(Role::Right, [0.5; 2]).state(1, 0)
            };
            pinch_with(&hand, Finger::Index, &PinchModel::DEFAULT)
                .unwrap()
                .strength
        };
        assert!(strength(0.0) < 0.2, "{}", strength(0.0));
        assert!(strength(1.0) > 0.85, "{}", strength(1.0));
        assert!(strength(0.5) > strength(0.0) && strength(0.5) < strength(1.0));
    }

    #[test]
    fn slow_motion_leaves_quick_movements_alone() {
        let json = r#"{"title": "t", "about": "a",
            "steps": [{"t": 0, "say": "wait"}, {"t": 1.65, "say": "done"}],
            "left": [{"t": 0}, {"t": 1.25}, {"t": 1.4}, {"t": 2.4}],
            "right": [{"t": 1}, {"t": 1.1, "pose": "pinch"}, {"t": 1.2}, {"t": 1.3, "pose": "ready"}]}"#;
        let slowed = Scenario::parse(json).unwrap().slowed(0.5);
        let near = |a: Vec<f32>, b: &[f32]| {
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5), "{a:?}");
        };
        near(
            slowed.right.iter().map(|key| key.t).collect(),
            &[2.0, 2.1, 2.2, 2.3],
        );
        near(
            slowed.left.iter().map(|key| key.t).collect(),
            &[0.0, 2.25, 2.4, 4.4],
        );
        near(
            slowed.steps.iter().map(|step| step.t).collect(),
            &[0.0, 2.9],
        );
    }

    #[test]
    fn a_way_through_several_keys_does_not_stop_at_each() {
        let s = scenario(
            r#"[{"t": 0, "at": [0.2, 0.5]}, {"t": 1, "at": [0.4, 0.5]}, {"t": 2, "at": [0.6, 0.5]}, {"t": 3}, {"t": 4, "at": [0.6, 0.7]}]"#,
        );
        let at = |t: f32| middle_knuckle(&s.frame(t, 0, 0)).unwrap();
        let speed = |t: f32, k: usize| (at(t + 0.01)[k] - at(t - 0.01)[k]).abs() / 0.02;
        assert!((speed(1.0, 0) - 0.2).abs() < 0.01, "{}", speed(1.0, 0));
        assert!(speed(2.0, 0) < 0.01 && speed(2.5, 0) < 1e-3 && speed(3.0, 1) < 0.01);
        assert!((0..400).all(|i| at(i as f32 / 100.0)[0] >= at(2.0)[0] - 1e-4));
    }

    #[test]
    fn a_fingertip_touches_the_other_palm() {
        let json = r#"{"title": "t", "about": "a",
            "left": [{"t": 0, "at": [0.2, 0.5], "pose": "point", "turn": 180, "roll": 90}, {"t": 1, "tip": "palm"}, {"t": 2}],
            "right": [{"t": 0, "at": [0.6, 0.4]}, {"t": 1, "at": [0.7, 0.6]}, {"t": 2}]}"#;
        let frame = Scenario::parse(json).unwrap().frame(1.0, 0, 0);
        let [left, right] = &frame.hands[..] else {
            panic!("{} hands", frame.hands.len());
        };
        let palm = |k| {
            [0, 5, 9, 13, 17]
                .map(|i| right.landmarks[i][k])
                .iter()
                .sum::<f32>()
                / 5.0
        };
        let tip = left.landmarks[8];
        assert!((tip[0] - palm(0)).abs() < 1e-3 && (tip[1] - palm(1)).abs() < 1e-3);
        assert!((palm(0) - 0.3).abs() < 1e-3 && (palm(1) - 0.6).abs() < 1e-3);
    }

    #[test]
    fn keys_out_of_order_and_unknown_words_are_refused() {
        let late = r#"{"title": "t", "about": "", "left": [{"t": 2}, {"t": 1}]}"#;
        assert!(Scenario::parse(late).is_err());
        let typo = r#"{"title": "t", "about": "", "left": [{"t": 2, "pos": "open"}]}"#;
        assert!(Scenario::parse(typo).is_err());
    }
}
