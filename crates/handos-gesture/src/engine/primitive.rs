//! Per-primitive hysteresis and measurement in camera or world space.

use handos_hands::identity::index;
use handos_model::{
    HandView, P2, Point, Quality, Role, Snapshot, event::Detail, signal::PointNode,
    trigger::Primitive,
};

use super::{
    Frame, distance,
    eval::Value,
    motion::{Cross, Motion},
};
use crate::{
    phase::{Phase, PhaseMachine, Thresholds},
    pinch::PinchPhase,
};

pub(super) const PINCH: Thresholds = Thresholds {
    enter: 0.75,
    exit: 0.45,
};

/// What a primitive remembers between frames.
enum Memory {
    Threshold(PhaseMachine),
    Pinch(PinchPhase),
    Motion(Motion),
    Cross(Box<Cross>),
}

/// A primitive under `none` can have two independent histories, one for each hand.
pub(super) struct Leaf {
    role: Option<Role>,
    needs: [bool; 2],
    memory: Memory,
    last: Value,
    /// A grab came back after a gap and is still judged by its own phase.
    resumed: bool,
}

impl Leaf {
    pub fn new(primitive: &Primitive, bound: Option<Role>, needs: [bool; 2]) -> Self {
        let role = match primitive {
            Primitive::Pinch { hand, .. }
            | Primitive::Pose { hand, .. }
            | Primitive::Facing { hand, .. }
            | Primitive::Extended { hand, .. }
            | Primitive::Shake { hand, .. }
            | Primitive::Swipe { hand, .. }
            | Primitive::Cross { hand, .. }
            | Primitive::Present { hand } => hand.bind(bound),
            _ => None,
        };
        let memory = match primitive {
            Primitive::Pinch { .. } => Memory::Pinch(PinchPhase::default()),
            Primitive::Shake { .. } | Primitive::Swipe { .. } => Memory::Motion(Motion::default()),
            Primitive::Cross { .. } => Memory::Cross(Box::default()),
            _ => Memory::Threshold(PhaseMachine::default()),
        };
        Self {
            role,
            needs,
            memory,
            last: Value::default(),
            resumed: false,
        }
    }

    pub fn reset(&mut self) {
        self.resumed = false;
        self.last = Value::default();
        match &mut self.memory {
            Memory::Threshold(m) => {
                m.cancel();
            }
            Memory::Pinch(p) => {
                p.cancel();
            }
            Memory::Motion(m) => m.reset(),
            Memory::Cross(c) => **c = Cross::default(),
        }
    }

    pub fn update(&mut self, p: &Primitive, limits: Thresholds, frame: &mut Frame<'_>) -> Value {
        let now = frame.now;
        if !frame.resume && frame.lost(self.needs) {
            self.reset();
        }
        let quality = frame.quality(self.needs);
        if quality == Quality::Lost {
            self.reset();
            return Value::default();
        }
        if quality == Quality::Coasting {
            match &mut self.memory {
                Memory::Threshold(m) => {
                    m.update(None, quality, limits);
                }
                Memory::Pinch(p) => {
                    p.update(None, false, quality, now, limits);
                }
                Memory::Motion(_) => {}
                Memory::Cross(_) => self.reset(),
            }
            return self.last;
        }
        let hand = self.role.and_then(|r| frame.world.hand(r));
        let result = match (&mut self.memory, p) {
            (Memory::Pinch(phase), Primitive::Pinch { finger, .. }) => {
                let Some(hand) = hand else {
                    return Value::default();
                };
                let score = hand.pinch[*finger as usize];
                let folded = frame.mistaken[index(hand.role)] || hand.folded[*finger as usize];
                frame.invalid_pinch |= !score.is_finite();
                let shared = frame.pinches[index(hand.role)][*finger as usize];
                let default = limits.enter == PINCH.enter && limits.exit == PINCH.exit;
                if frame.resume && self.last.on {
                    // A grab keeps its old hysteresis on a new track, even in the exit band.
                    phase.cancel();
                    // Fingers that come back in a fist did not open to let go.
                    frame.invalid_pinch |= folded;
                    self.resumed = score > limits.exit && !folded;
                    if self.resumed {
                        let seed = Thresholds {
                            enter: limits.exit,
                            ..limits
                        };
                        phase.update(Some(score), folded, quality, now, seed);
                        phase.update(Some(score), folded, quality, now, seed);
                    }
                }
                let (on, cancelled) = if default && !self.resumed {
                    (shared.active, shared.cancelled)
                } else {
                    let event = phase.update(Some(score), folded, quality, now, limits);
                    // Once released, the shared phase may still be on: it began later, so it
                    // ends at another strength. Going back to it now would begin a second pinch.
                    self.resumed &= phase.is_active() || shared.active;
                    (phase.is_active(), event == Some(Phase::Cancelled))
                };
                frame.invalid_pinch |= cancelled && self.last.on;
                let score = if on { score } else { hand.strength(*finger) };
                // Relaxed fingers often rest between the thresholds, so unlike other scores
                // that is not a gesture under way; a pinch the hand's own phase knows of is.
                let engaged = on || shared.active || score >= limits.enter;
                Value {
                    score: if score.is_finite() {
                        score.clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                    on,
                    engaged,
                    ..Value::default()
                }
            }
            (Memory::Motion(m), Primitive::Shake { axis, .. }) => {
                Value::shot(hand.is_some_and(|h| m.shake(h, *axis, now)), None, None)
            }
            (Memory::Motion(m), Primitive::Swipe { direction, .. }) => {
                let dir = hand
                    .and_then(|h| m.swipe(h, now))
                    .filter(|d| direction.is_none_or(|wanted| wanted == *d));
                Value::shot(dir.is_some(), dir.map(Detail::Swipe), None)
            }
            (
                Memory::Cross(c),
                Primitive::Cross {
                    a,
                    b,
                    fingers,
                    min_speed,
                    ..
                },
            ) => {
                let ends = frame.point(a).zip(frame.point(b));
                let hit = hand.and_then(|h| c.update(h, *fingers, ends, *min_speed, now));
                Value::shot(hit.is_some(), hit.map(|(_, d)| d), hit.map(|(at, _)| at))
            }
            (Memory::Threshold(phase), _) => {
                let score = measure(p, hand, frame, self.last.on)
                    .filter(|s| s.is_finite())
                    .map(|s| s.clamp(0.0, 1.0));
                let on = match phase.update(score, quality, limits) {
                    Some(Phase::Began | Phase::Changed) => true,
                    Some(_) => false,
                    None => self.last.on,
                };
                Value {
                    on,
                    engaged: on || score.is_some_and(|s| s > limits.exit),
                    score: score.unwrap_or_default(),
                    ..Value::default()
                }
            }
            _ => Value::default(),
        };
        self.last = result;
        result
    }
}

fn measure(
    p: &Primitive,
    hand: Option<&HandView>,
    frame: &mut Frame<'_>,
    active: bool,
) -> Option<f32> {
    Some(match p {
        Primitive::Present { .. } => 1.0,
        Primitive::Custom { score, .. } => score.get(),
        Primitive::Facing { palm, .. } => {
            let f = hand?.facing?;
            if *palm { 1.0 - f } else { f }
        }
        Primitive::Pose { is, .. } => {
            let extension = extension(hand)?;
            is.score(&extension, hand?.thumb_out)
        }
        Primitive::Extended {
            fingers,
            others_curled,
            ..
        } => extension(hand)?
            .into_iter()
            .zip(fingers)
            .filter_map(|(e, &up)| {
                if up {
                    Some(e)
                } else {
                    others_curled.then_some(1.0 - e)
                }
            })
            .fold(1.0, f32::min),
        Primitive::Near { a, b, within } => {
            let d = separation(a, b, frame)?;
            f32::from(d <= *within || (active && d < 1.4 * within))
        }
        Primitive::Inside { point, region } => {
            let at = frame.point(point)?;
            f32::from(region.contains(at, frame.world, frame.signals, frame.now))
        }
        _ => return None,
    })
}

/// A score built from a NaN would read as a perfect one, because `min` skips it.
fn extension(hand: Option<&HandView>) -> Option<[f32; 5]> {
    hand?.extension.filter(|e| e.iter().all(|x| x.is_finite()))
}

pub(super) fn camera(point: &Point, hand: &HandView) -> Option<P2> {
    match point.node() {
        PointNode::Joint(_, i) => hand.camera.get(*i).copied(),
        PointNode::Palm(_) => Some(hand.camera_palm()),
        PointNode::Pinch(_, f) => Some(std::array::from_fn(|i| {
            (hand.camera[4][i] + hand.camera[f.tip()][i]) * 0.5
        })),
        _ => None,
    }
}

fn point_hand<'a>(point: &Point, world: &'a Snapshot) -> Option<&'a HandView> {
    let [left, right] = point.hands();
    if left {
        world.hand(Role::Left)
    } else if right {
        world.hand(Role::Right)
    } else {
        None
    }
}

fn separation(a: &Point, b: &Point, frame: &mut Frame<'_>) -> Option<f32> {
    if let (Some(left), Some(right)) = (a.landmark(), b.landmark()) {
        let (first, second) = (frame.world.hand(left)?, frame.world.hand(right)?);
        if left != right && !(0.7..=1.4).contains(&(first.camera_hu / second.camera_hu)) {
            return None;
        }
        return Some(distance(camera(a, first)?, camera(b, second)?) / second.camera_hu);
    }
    let unit = point_hand(b, frame.world)
        .or_else(|| point_hand(a, frame.world))?
        .hu;
    Some(distance(frame.point(a)?, frame.point(b)?) / unit)
}
