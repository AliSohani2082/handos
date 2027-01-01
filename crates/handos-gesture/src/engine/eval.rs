//! Runtime state for a trigger tree. Children have their own timing, but only roots compete.

use handos_model::{
    HandView, P2, Role, Trigger,
    event::Detail,
    trigger::{Anchor, Node, Primitive, TAP_MOVE_HU, TAP_S},
};

use super::{
    Frame, distance, finite,
    primitive::{Leaf, camera},
    seconds,
};
use crate::phase::Thresholds;

/// A pulse participates in combinations for this frame only. A late drag has both edges.
#[derive(Clone, Copy, Default)]
pub(super) struct Value {
    pub score: f32,
    pub on: bool,
    pub began: bool,
    pub pulse: bool,
    pub late: bool,
    /// On, or not clearly off: between the two thresholds counts. A gesture that must be made
    /// afresh waits for this to go out, or an open palm that wavers would wake what it put to sleep.
    pub engaged: bool,
    pub detail: Option<Detail>,
    pub crossing: Option<P2>,
}

impl Value {
    pub fn shot(on: bool, detail: Option<Detail>, crossing: Option<P2>) -> Self {
        Self {
            score: f32::from(on),
            on,
            pulse: on,
            engaged: on,
            detail,
            crossing,
            ..Self::default()
        }
    }

    pub fn sustained(self) -> bool {
        self.on && !self.pulse && !self.late
    }

    fn combine(&mut self, other: Self, all: bool) {
        if all {
            self.score = self.score.min(other.score);
            self.on &= other.on;
            self.engaged &= other.engaged;
            self.pulse |= other.pulse;
            self.late |= other.late;
        } else {
            self.score = self.score.max(other.score);
            // One child that stays on makes the whole stay on, whatever else fires beside it.
            let sustained = self.sustained() || other.sustained();
            self.on |= other.on;
            self.late = !sustained && (self.late || other.late);
            self.pulse = self.on && !sustained && !self.late;
            self.engaged |= other.engaged;
        }
        if other.on && other.detail.is_some() {
            self.detail = other.detail;
            self.crossing = other.crossing;
        }
    }
}

#[derive(Default)]
struct Sequence {
    first: Option<u64>,
    running: bool,
}

impl Sequence {
    fn step(&mut self, first: Value, then: Value, within: f32, now: u64) -> Value {
        if first.began {
            self.first = Some(now);
        }
        if then.began {
            self.running = self.first.take().is_some_and(|t| seconds(now, t) <= within);
        }
        let result = if self.running { then } else { Value::default() };
        self.running &= then.sustained();
        result
    }
}

#[derive(Default)]
struct Timing {
    start: u64,
    origin: P2,
    anchor: Option<(P2, f32)>,
    travel: f32,
    first_tap: Option<u64>,
    ended: Option<u64>,
    /// Silent until the trigger underneath begins again: cooling down, or its claim was taken.
    muted: bool,
}

pub(super) struct Eval {
    leaves: Vec<Leaf>,
    children: Vec<Eval>,
    sequence: Sequence,
    /// It is a `none`: what stands under it claims nothing, so nobody can take it away.
    pub negates: bool,
    anchor: Option<Anchor>,
    bound: Option<Role>,
    pub hand: Option<Role>,
    pub needs: [bool; 2],
    /// Of the required hands, which need more than mere presence?
    pub strict: [bool; 2],
    pub value: Value,
    pub raw: bool,
    pub point: P2,
    timing: Timing,
}

impl Eval {
    pub fn new(trigger: &Trigger, bound: Option<Role>) -> Self {
        let anchor = trigger.anchor();
        let needs = trigger.needs(bound);
        let hand = bound
            .or_else(|| anchor.as_ref()?.hand(bound))
            .or(match needs {
                [true, false] => Some(Role::Left),
                [false, true] => Some(Role::Right),
                _ => None,
            });
        let mut leaves = Vec::new();
        let mut strict = needs;
        let children = match &*trigger.node {
            Node::Prim { primitive, .. } => {
                if matches!(primitive, Primitive::Present { .. }) {
                    strict = [false; 2];
                }
                if bound.is_none() && trigger.any_hand() {
                    for role in [Role::Left, Role::Right] {
                        leaves.push(Leaf::new(primitive, Some(role), trigger.needs(Some(role))));
                    }
                } else {
                    leaves.push(Leaf::new(primitive, bound, needs));
                }
                Vec::new()
            }
            Node::None(children) => children.iter().map(|t| Self::new(t, None)).collect(),
            Node::All(children) | Node::Any(children) => {
                children.iter().map(|t| Self::new(t, bound)).collect()
            }
            Node::Seq { first, then, .. } => vec![Self::new(first, bound), Self::new(then, bound)],
        };
        if !children.is_empty() {
            strict = std::array::from_fn(|i| needs[i] && children.iter().any(|c| c.strict[i]));
        }
        Self {
            leaves,
            children,
            sequence: Sequence::default(),
            negates: matches!(&*trigger.node, Node::None(_)),
            anchor,
            bound,
            hand,
            needs,
            strict,
            value: Value::default(),
            raw: false,
            point: [0.0; 2],
            timing: Timing::default(),
        }
    }

    pub fn reset(&mut self) {
        self.value = Value::default();
        self.raw = false;
        self.sequence = Sequence::default();
        self.timing = Timing::default();
        for leaf in &mut self.leaves {
            leaf.reset();
        }
        for child in &mut self.children {
            child.reset();
        }
    }

    pub fn forget_tap(&mut self) {
        self.timing.first_tap = None;
    }

    /// A tap or a hold, here or in a child, is waiting to be decided.
    pub fn pending(&self, t: &Trigger) -> bool {
        (self.raw && !self.value.on && (t.hold.is_some() || is_tap(t)))
            || self.parts(t).any(|(child, t)| child.pending(t))
    }

    /// Silences every pending tap and hold until what they wait on is made again.
    pub fn mute_pending(&mut self, t: &Trigger) {
        self.forget_tap();
        self.timing.muted |= self.raw && !self.value.on && (t.hold.is_some() || is_tap(t));
        if !self.negates {
            for (child, t) in self.children.iter_mut().zip(parts(t)) {
                child.mute_pending(t);
            }
        }
    }

    fn parts<'a>(&'a self, t: &'a Trigger) -> impl Iterator<Item = (&'a Self, &'a Trigger)> {
        let children: &[Self] = if self.negates { &[] } else { &self.children };
        children.iter().zip(parts(t))
    }

    pub fn origin(&self) -> P2 {
        self.timing.origin
    }

    pub fn duration(&self, now: u64) -> f32 {
        seconds(now, self.timing.start)
    }

    fn sample(&mut self, trigger: &Trigger, frame: &mut Frame<'_>) -> Value {
        let mut result = Value::default();
        match &*trigger.node {
            Node::Prim {
                primitive,
                enter,
                exit,
            } => {
                let limits = Thresholds {
                    enter: *enter,
                    exit: *exit,
                };
                for leaf in &mut self.leaves {
                    result.combine(leaf.update(primitive, limits, frame), false);
                }
            }
            Node::All(children) | Node::Any(children) | Node::None(children) => {
                let all = matches!(&*trigger.node, Node::All(_));
                if all {
                    result = Value {
                        on: true,
                        score: 1.0,
                        engaged: true,
                        ..Value::default()
                    };
                }
                for (child, t) in self.children.iter_mut().zip(children) {
                    result.combine(child.step(t, frame, false), all);
                }
                if matches!(&*trigger.node, Node::None(_)) {
                    result = Value {
                        on: !result.on,
                        score: 1.0 - result.score,
                        engaged: !result.on,
                        ..Value::default()
                    };
                }
            }
            Node::Seq {
                first,
                then,
                within,
            } => {
                let a = self.children[0].step(first, frame, false);
                let b = self.children[1].step(then, frame, false);
                result = self.sequence.step(a, b, *within, frame.now);
            }
        }
        if !result.on {
            result.pulse = false;
            result.late = false;
            result.detail = None;
            result.crossing = None;
        }
        result
    }

    pub fn step(&mut self, t: &Trigger, frame: &mut Frame<'_>, root: bool) -> Value {
        let interrupted = !frame.resume && frame.lost(self.strict);
        if interrupted {
            // Losing the hand is an end too, so a cooldown counts from here.
            let ended = if self.value.sustained() {
                Some(frame.now)
            } else {
                self.timing.ended
            };
            self.sequence = Sequence::default();
            self.timing = Timing {
                ended,
                ..Timing::default()
            };
            self.raw = false;
            self.value = Value::default();
        }
        let mut input = self.sample(t, frame);
        if frame.coasting(self.needs) {
            let on = self.value.sustained();
            self.value = Value {
                on,
                score: self.value.score,
                engaged: self.raw,
                ..Value::default()
            };
            return self.value;
        }
        let now = frame.now;
        let was_on = self.value.sustained();
        let began = input.on && !self.raw;
        let released = self.raw && !input.on;
        self.raw = input.sustained();
        if root || t.hold.is_some() || is_tap(t) {
            self.locate(frame, input.crossing, began);
        }
        let strayed = !was_on
            && t.hold
                .and_then(|hold| hold.still)
                .is_some_and(|limit| self.timing.travel > limit);
        if strayed {
            self.locate(frame, None, true);
        }
        if began || strayed {
            self.timing.start = now;
            self.timing.origin = self.point;
        }
        if began {
            self.timing.muted = false;
        }
        let duration = self.duration(now);
        if let Some(hold) = t.hold {
            let ready = was_on
                || duration >= hold.seconds
                || hold.or_move.is_some_and(|d| self.timing.travel >= d);
            input.late |= released && !was_on && ready && hold.or_move.is_some();
            input.on = ready && (input.on || input.late);
        }
        if is_tap(t) {
            let valid = released
                && duration < t.tap.unwrap_or(TAP_S)
                && self.timing.travel < TAP_MOVE_HU
                && t.hold.is_none_or(|h| duration >= h.seconds);
            let mut fired = valid;
            if let Some(gap) = t.double_tap
                && released
            {
                fired &= self
                    .timing
                    .first_tap
                    .take()
                    .is_some_and(|end| seconds(self.timing.start, end) <= gap);
                if valid && !fired {
                    self.timing.first_tap = Some(now);
                }
            }
            input.on = fired;
            input.pulse = fired;
            input.late = false;
        }
        // The engine keeps the cooldown of a registration, because both hands share it.
        let cooling = self.timing.ended.zip(t.cooldown);
        self.timing.muted |= !root
            && input.on
            && !was_on
            && cooling.is_some_and(|(end, limit)| seconds(now, end) < limit);
        input.on &= !self.timing.muted;
        input.pulse &= input.on;
        input.late &= input.on;
        input.began = input.on && !was_on;
        if input.pulse || input.late || (was_on && !input.on) {
            self.timing.ended = Some(now);
        }
        self.value = input;
        input
    }

    /// Keep the public event position separate from the position tested for stillness.
    fn locate(&mut self, frame: &mut Frame<'_>, crossing: Option<P2>, began: bool) {
        let world = frame.world;
        let hand = |r: Option<Role>| world.hand(r?);
        let Some(anchor) = &self.anchor else { return };
        let position = match anchor {
            Anchor::Pinch(sel, finger) => {
                hand(sel.bind(self.bound)).map(|h| h.pinch_point(*finger))
            }
            Anchor::Palm(sel) => hand(sel.bind(self.bound)).map(|h| h.palm),
            Anchor::Point(p) => frame.point(p),
        };
        if let Some(p) = crossing.or(position).filter(|p| finite(*p)) {
            self.point = p;
        }
        let camera_position = |h: &HandView, at| (at, h.camera_hu);
        let sample = match anchor {
            Anchor::Pinch(sel, _) => {
                hand(sel.bind(self.bound)).map(|h| camera_position(h, h.camera[5]))
            }
            Anchor::Palm(sel) => {
                hand(sel.bind(self.bound)).map(|h| camera_position(h, h.camera_palm()))
            }
            Anchor::Point(p) if p.landmark().is_some() => {
                hand(p.landmark()).and_then(|h| Some(camera_position(h, camera(p, h)?)))
            }
            Anchor::Point(_) => hand(self.hand).map(|h| (self.point, h.hu)),
        };
        if began {
            self.timing.anchor = sample;
            self.timing.travel = 0.0;
        } else if let (Some((origin, unit)), Some((p, _))) = (self.timing.anchor, sample)
            && unit > 0.0
        {
            self.timing.travel = self.timing.travel.max(distance(p, origin) / unit);
        }
    }
}

fn parts(t: &Trigger) -> impl Iterator<Item = &Trigger> {
    let (list, pair): (&[Trigger], _) = match &*t.node {
        Node::Prim { .. } => (&[], None),
        Node::All(children) | Node::Any(children) | Node::None(children) => (children, None),
        Node::Seq { first, then, .. } => (&[], Some([&**first, &**then])),
    };
    list.iter().chain(pair.into_iter().flatten())
}

pub(super) fn is_tap(t: &Trigger) -> bool {
    t.tap.is_some() || t.double_tap.is_some()
}
