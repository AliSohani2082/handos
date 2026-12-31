//! Grab, pluck and drop: which item is under a pinch, how a held one moves, when it comes off
//! what it hung on, and which target takes it.

use handos_model::{
    HandView, HostEvent, Id, P2, Point, Quality, Role, SignalState, Snapshot,
    command::{Accepts, GrabSpec, GrabWants, TargetSpec},
    event::{GrabEvent, GrabPhase, Phase, TargetEvent, TargetPhase, TriggerEvent},
    item::Easing,
    signal::PointNode,
    trigger::{Anchor, Region},
};
use handos_render::DisplayList;

use crate::{
    draw::{self, Snap},
    geometry::{Area, distance, mix, place, sub},
    item::{Grip, Item, Strand},
    scene::Scene,
    value::seconds,
};

const ROLES: [Role; 2] = [Role::Left, Role::Right];
/// How much nearer (hand units) another item must be to take over from the current candidate…
const STICKY_HU: f32 = 0.08;
/// …and how much further than `hover_radius` the current one may be before it is let go.
const LEAVE: f32 = 1.1;
/// A pinch is closed from the first strength until the second.
const CLOSED: [f32; 2] = [0.75, 0.45];
/// A quick movement shorter than this many hand units is a trembling landmark, not a pull.
const MIN_QUICK_PULL: f32 = 0.2;
/// After it came off, and when a lost hand returns, the item reaches the pinch in this time.
const CATCH_UP_S: f32 = 0.2;

#[derive(Debug)]
pub(crate) struct Grab {
    pub spec: GrabSpec,
    /// Where its trigger happens: the first pinch in it.
    anchor: Option<Anchor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hover {
    grab: Id,
    pub item: Id,
}

/// An item in a hand.
#[derive(Debug)]
pub(crate) struct Hold {
    grab: Id,
    pub item: Id,
    pub hand: Role,
    track_id: u32,
    wants: GrabWants,
    anchor: Option<Anchor>,
    /// The last pinch point.
    pinch: P2,
    state: State,
    /// Its hand is not tracked, or came back and the engine has not said yet what that means.
    frozen: bool,
    /// The target that would take it now.
    over: Option<Id>,
    /// The targets that decide by themselves, and their answers.
    asked: Vec<(Id, Option<bool>)>,
}

#[derive(Clone, Copy, Debug)]
enum State {
    Tethered {
        /// The pinch relative to the source when it was grabbed, on the screen in pixels and
        /// where hands are compared in hand units ([`span`]).
        rest: P2,
        rest_hu: P2,
        /// The source in the camera picture, if it is a landmark; the last one if its hand is
        /// lost.
        source: Option<P2>,
        /// The last pull in hand units and its time.
        pull: Option<(f32, u64)>,
    },
    /// The item's centre relative to the pinch, on its way from one value to the other.
    Carried { from: P2, to: P2, start_us: u64 },
}

/// A place on a hand that a trigger reports: on the screen and, for landmarks, in the picture.
struct Reach {
    at: P2,
    hu: f32,
    camera: Option<P2>,
    camera_hu: f32,
}

fn tracked(world: &Snapshot, role: Role) -> Option<&HandView> {
    world
        .hand(role)
        .filter(|hand| hand.quality == Quality::Tracked)
}

/// A landmark in the camera picture.
fn in_picture(point: &Point, world: &Snapshot) -> Option<P2> {
    let hand = tracked(world, point.landmark()?)?;
    match point.node() {
        PointNode::Joint(_, joint) => hand.camera.get(*joint).copied(),
        PointNode::Palm(_) => Some(hand.camera_palm()),
        PointNode::Pinch(_, finger) => Some(mix(hand.camera[4], hand.camera[finger.tip()], 0.5)),
        _ => None,
    }
    .and_then(place)
}

fn anchor_in_picture(anchor: &Anchor, hand: &HandView, world: &Snapshot) -> Option<P2> {
    match anchor {
        Anchor::Point(point) => in_picture(point, world),
        Anchor::Pinch(_, finger) => place(mix(hand.camera[4], hand.camera[finger.tip()], 0.5)),
        Anchor::Palm(_) => place(hand.camera_palm()),
    }
}

/// `None` unless the hand is tracked.
fn reach(
    anchor: Option<&Anchor>,
    role: Role,
    world: &Snapshot,
    signals: &mut SignalState,
    now_us: u64,
) -> Option<Reach> {
    let hand = tracked(world, role)?;
    let anchor = anchor?;
    Some(Reach {
        at: place(match anchor {
            Anchor::Pinch(_, finger) => hand.pinch_point(*finger),
            Anchor::Palm(_) => hand.palm,
            Anchor::Point(point) => signals.point(point, world, now_us)?,
        })?,
        hu: hand.hu.max(1e-3),
        camera: anchor_in_picture(anchor, hand, world),
        camera_hu: hand.camera_hu.max(1e-6),
    })
}

/// How good a candidate an item is: hand units away, then what is on top.
#[derive(Clone, Copy, Debug)]
struct Rank {
    away: f32,
    z: f32,
    item: Id,
}

impl Rank {
    fn beats(&self, other: &Self) -> bool {
        if (self.away - other.away).abs() > 1e-3 {
            self.away < other.away
        } else {
            self.z
                .total_cmp(&other.z)
                .then(self.item.cmp(&other.item))
                .is_gt()
        }
    }
}

fn grab_event(hold: &Hold, phase: GrabPhase, at: P2, target: Option<Id>) -> HostEvent {
    HostEvent::Grab(GrabEvent {
        id: hold.grab,
        item: hold.item,
        hand: hold.hand,
        phase,
        at,
        target,
    })
}

fn target_event(hold: &Hold, id: Id, phase: TargetPhase, at: P2) -> HostEvent {
    HostEvent::Target(TargetEvent {
        id,
        item: hold.item,
        hand: hold.hand,
        phase,
        at,
    })
}

// What the host calls.
impl Scene {
    pub fn grab(&mut self, spec: GrabSpec) {
        let id = spec.id;
        self.drop_registration(id, self.world.t_us);
        let there = self
            .items
            .get(&spec.item)
            .is_some_and(|item| !item.fading());
        let anchor = spec.by.anchor();
        self.grabs.insert(id, Grab { spec, anchor });
        if !there {
            self.bury(id);
        }
    }

    pub fn target(&mut self, spec: TargetSpec) {
        let valid = match &spec.region {
            Region::Circle { radius, .. } => radius.is_finite() && (0.0..=1e6).contains(radius),
            Region::Rect(rect) => rect.iter().all(|v| v.abs() <= 2e6),
            Region::Polygon(path) => path.iter().all(|p| place(*p) == Some(*p)),
            Region::Item(_) => true,
        };
        if valid {
            self.targets.insert(spec.id, spec);
        }
    }

    /// The answer to [`TargetPhase::Ask`]. It counts for as long as the item is held.
    pub fn accept(&mut self, target: Id, item: Id, ok: bool) {
        for hold in self.holds.iter_mut().filter(|hold| hold.item == item) {
            for (_, answer) in hold.asked.iter_mut().filter(|(id, _)| *id == target) {
                *answer = Some(ok);
            }
        }
    }

    /// Removes a grab or a target. False if the id is neither. An item it was holding is let
    /// go of: pinned where it is, or back to where it hung.
    pub fn drop_registration(&mut self, id: Id, now_us: u64) -> bool {
        if self.targets.remove(&id).is_some() {
            for hold in &mut self.holds {
                hold.over = hold.over.filter(|over| *over != id);
                hold.asked.retain(|(target, _)| *target != id);
            }
            self.dirty = true;
            return true;
        }
        if !self.grabs.contains_key(&id) {
            return false;
        }
        self.end_hover(|hover| hover.grab == id);
        if let Some(index) = self.holds.iter().position(|hold| hold.grab == id) {
            let hold = self.holds.swap_remove(index);
            self.leave_target(&hold);
            self.let_go(&hold, now_us);
        }
        self.grabs.remove(&id);
        self.dirty = true;
        true
    }

    /// Whether to light up the item a pinch would take, and the target that would take an item.
    pub fn set_hover_highlight(&mut self, on: bool) {
        self.dirty |= self.highlight != on;
        self.highlight = on;
    }

    /// The trigger engine asks before a grab trigger begins: is its item the one under this
    /// pinch?
    pub fn is_candidate(&self, grab: Id, hand: Role, point: P2) -> bool {
        let Some(asking) = self.grabs.get(&grab) else {
            return false;
        };
        if self.world.mode == handos_model::command::SLEEP_MODE
            || !asking.takes(hand)
            || self.holds.iter().any(|hold| hold.hand == hand)
        {
            return false;
        }
        let Some(own) = self.rank(asking, hand, point) else {
            return false;
        };
        let finger = |grab: &Grab| match grab.anchor {
            Some(Anchor::Pinch(_, finger)) => Some(finger),
            _ => None,
        };
        !self.grabs.values().any(|other| {
            other.spec.item != asking.spec.item
                && finger(other) == finger(asking)
                && other.takes(hand)
                && self
                    .rank(other, hand, point)
                    .is_some_and(|rank| rank.beats(&own))
        })
    }

    /// An event of a grab's trigger. False if the id is not a grab.
    pub fn on_trigger(
        &mut self,
        event: &TriggerEvent,
        world: &Snapshot,
        now_us: u64,
        out: &mut Vec<HostEvent>,
    ) -> bool {
        if !self.grabs.contains_key(&event.id) {
            return false;
        }
        self.look_at(world);
        out.append(&mut self.pending);
        if self
            .holds
            .iter()
            .any(|hold| hold.grab == event.id && event.hand != Some(hold.hand))
        {
            return true;
        }
        match event.phase {
            Phase::Began => self.begin(event, now_us, out),
            Phase::Changed => self.resume(event.id, now_us),
            Phase::Ended => self.end(event.id, true, now_us, out),
            Phase::Cancelled => self.end(event.id, false, now_us, out),
            Phase::Fired => {}
        }
        out.append(&mut self.pending);
        true
    }
}

// Candidates.
impl Grab {
    /// Its trigger can be made with this hand.
    fn takes(&self, hand: Role) -> bool {
        self.anchor
            .as_ref()
            .is_none_or(|anchor| anchor.hand(Some(hand)) == Some(hand))
    }
}

impl Scene {
    /// Hand units from a pinch to an item. The screen mapping draws two hands further apart than
    /// they are, and people reach for the finger they see in front of them: so an item on a
    /// landmark is also as near as the pinch is to that landmark in the camera picture.
    fn away(&self, item: &Item, from: &Reach) -> f32 {
        let on_screen = item.distance(from.at) / from.hu;
        let in_picture = item
            .landmark()
            .and_then(|point| in_picture(point, &self.world))
            .zip(from.camera)
            .map_or(f32::INFINITY, |(a, b)| distance(a, b) / from.camera_hu);
        on_screen.min(in_picture)
    }

    /// The item can be taken by this hand: seen, not in a hand already, and not riding on this
    /// very hand, which is always near itself and could never pull it off.
    fn takeable(&self, id: Id, hand: Role) -> Option<&Item> {
        let item = self.items.get(&id).filter(|item| item.interactive())?;
        if self.holds.iter().any(|hold| {
            hold.item == id || self.is_inside(id, hold.item) || self.is_inside(hold.item, id)
        }) {
            return None;
        }
        let mut root = item;
        while let Some(parent) = root.parent.and_then(|parent| self.items.get(&parent)) {
            root = parent;
        }
        let mut only_this = [false; 2];
        only_this[handos_hands::identity::index(hand)] = true;
        (root.hands() != only_this).then_some(item)
    }

    /// `None` when the grab's item is out of reach for a pinch at `point`.
    fn rank(&self, grab: &Grab, hand: Role, point: P2) -> Option<Rank> {
        let view = tracked(&self.world, hand)?;
        let item = self.takeable(grab.spec.item, hand)?;
        let from = Reach {
            at: place(point)?,
            hu: view.hu.max(1e-3),
            camera: grab
                .anchor
                .as_ref()
                .and_then(|anchor| anchor_in_picture(anchor, view, &self.world)),
            camera_hu: view.camera_hu.max(1e-6),
        };
        let away = self.away(item, &from);
        (away <= grab.spec.grab_radius).then(|| self.ranked(item, away, hand))
    }

    fn ranked(&self, item: &Item, away: f32, hand: Role) -> Rank {
        let current = self.nearest[handos_hands::identity::index(hand)] == Some(item.id);
        Rank {
            away: away - if current { STICKY_HU } else { 0.0 },
            z: item.drawn.z,
            item: item.id,
        }
    }

    pub(crate) fn held_by(&self, item: Id) -> Option<Role> {
        self.holds
            .iter()
            .find(|hold| hold.item == item)
            .map(|hold| hold.hand)
    }

    /// Finds the item each free, open hand could take and tells the scripts when it changes.
    pub(crate) fn find_candidates(&mut self, now_us: u64, out: &mut Vec<HostEvent>) {
        for (index, role) in ROLES.into_iter().enumerate() {
            let mut best: Option<(Rank, Hover)> = None;
            let awake = self.world.mode != handos_model::command::SLEEP_MODE;
            let hand = tracked(&self.world, role).filter(|_| awake);
            if let Some(hand) = hand {
                for (closed, strength) in self.closed[index].iter_mut().zip(hand.pinch) {
                    *closed = strength >= CLOSED[usize::from(*closed)];
                }
            }
            let busy = hand.is_none() || self.holds.iter().any(|hold| hold.hand == role);
            for (id, grab) in self.grabs.iter().filter(|_| !busy) {
                if let Some(Anchor::Pinch(_, finger)) = grab.anchor
                    && self.closed[index][finger as usize]
                {
                    continue;
                }
                let anchor = grab.anchor.as_ref().filter(|_| grab.takes(role));
                let Some(from) = reach(anchor, role, &self.world, &mut self.signals, now_us) else {
                    continue;
                };
                let Some(item) = self.takeable(grab.spec.item, role) else {
                    continue;
                };
                let away = self.away(item, &from);
                let hover = Hover {
                    grab: *id,
                    item: item.id,
                };
                let leave = if self.hover[index] == Some(hover) {
                    LEAVE
                } else {
                    1.0
                };
                let rank = self.ranked(item, away, role);
                if away <= grab.spec.hover_radius * leave
                    && best.is_none_or(|(best, _)| rank.beats(&best))
                {
                    best = Some((rank, hover));
                }
            }
            let hover = best.map(|(_, hover)| hover);
            if hover.is_some() || !self.closed[index].contains(&true) {
                // While the pinch closes there is no candidate, but the last one is remembered
                // for the engine's question that follows.
                self.nearest[index] = hover.map(|hover| hover.item);
            }
            if self.hover[index] != hover {
                let before = std::mem::replace(&mut self.hover[index], hover);
                self.tell_hover(before, role, false);
                self.tell_hover(hover, role, true);
                out.append(&mut self.pending);
            }
        }
    }

    fn tell_hover(&mut self, hover: Option<Hover>, hand: Role, on: bool) {
        let Some(hover) = hover else { return };
        let wanted = self
            .grabs
            .get(&hover.grab)
            .is_some_and(|grab| grab.spec.wants.hover);
        if wanted {
            self.pending.push(HostEvent::Grab(GrabEvent {
                id: hover.grab,
                item: hover.item,
                hand,
                phase: GrabPhase::Hover(on),
                at: self.position(hover.item),
                target: None,
            }));
        }
    }

    fn end_hover(&mut self, which: impl Fn(Hover) -> bool) {
        for (index, role) in ROLES.into_iter().enumerate() {
            if self.hover[index].is_some_and(&which) {
                let hover = self.hover[index].take();
                self.tell_hover(hover, role, false);
            }
        }
    }

    fn position(&self, item: Id) -> P2 {
        self.items.get(&item).map_or([0.0; 2], |item| item.drawn.at)
    }
}

// Holding.
impl Scene {
    fn begin(&mut self, event: &TriggerEvent, now_us: u64, out: &mut Vec<HostEvent>) {
        let Some(grab) = self.grabs.get(&event.id) else {
            return;
        };
        let spec = &grab.spec;
        let hand = event
            .hand
            .or_else(|| grab.anchor.as_ref()?.hand(None))
            .unwrap_or(Role::Right);
        let Some(view) = tracked(&self.world, hand) else {
            return;
        };
        let free =
            self.held_by(spec.item).is_none() && !self.holds.iter().any(|hold| hold.hand == hand);
        let Some(item) = self
            .items
            .get(&spec.item)
            .filter(|item| free && item.interactive())
        else {
            return;
        };
        let from = reach(
            grab.anchor.as_ref(),
            hand,
            &self.world,
            &mut self.signals,
            now_us,
        );
        let at = item.drawn.at;
        let pinch = from
            .as_ref()
            .map(|from| from.at)
            .or_else(|| place(event.point))
            .unwrap_or(at);
        let (item_id, wants, anchor) = (spec.item, spec.wants, grab.anchor.clone());
        let tethered = spec.detach.is_some() && item.rides();
        let state = if tethered {
            let source = item
                .landmark()
                .and_then(|point| in_picture(point, &self.world))
                .filter(|_| from.as_ref().is_some_and(|from| from.camera.is_some()));
            let rest = sub(pinch, item.source());
            State::Tethered {
                rest,
                rest_hu: from.map_or([0.0; 2], |from| span(&from, item, source)),
                source,
                pull: Some((0.0, now_us)),
            }
        } else {
            let by = sub(at, pinch);
            State::Carried {
                from: by,
                to: by,
                start_us: now_us,
            }
        };
        let hold = Hold {
            grab: event.id,
            track_id: view.track_id,
            item: item_id,
            hand,
            wants,
            anchor,
            pinch,
            state,
            frozen: false,
            over: None,
            asked: Vec::new(),
        };
        self.end_hover(|hover| hover.item == item_id);
        out.append(&mut self.pending);
        if !tethered {
            self.pin(item_id);
        }
        if wants.grab {
            out.push(grab_event(&hold, GrabPhase::Grabbed, at, None));
        }
        self.holds.push(hold);
        self.show_held(item_id);
        self.ask_targets(out);
        self.dirty = true;
    }

    /// The hand is back and still holds on: the item catches up with it.
    fn resume(&mut self, grab: Id, now_us: u64) {
        let Some(hold) = self
            .holds
            .iter_mut()
            .find(|hold| hold.grab == grab && hold.frozen)
        else {
            return;
        };
        let Some(from) = reach(
            hold.anchor.as_ref(),
            hold.hand,
            &self.world,
            &mut self.signals,
            now_us,
        ) else {
            return;
        };
        hold.frozen = false;
        hold.pinch = from.at;
        match &mut hold.state {
            State::Tethered { pull, .. } => *pull = None,
            State::Carried {
                from: by, start_us, ..
            } => {
                if let Some(item) = self.items.get(&hold.item) {
                    *by = sub(item.drawn.at, from.at);
                    *start_us = now_us;
                }
            }
        }
        self.dirty = true;
    }

    /// The fingers opened (`dropped`), or the hold was cancelled.
    fn end(&mut self, grab: Id, dropped: bool, now_us: u64, out: &mut Vec<HostEvent>) {
        let Some(index) = self.holds.iter().position(|hold| hold.grab == grab) else {
            return;
        };
        let carried = matches!(self.holds[index].state, State::Carried { .. });
        let target = if dropped && carried {
            self.target_under(index, now_us)
        } else {
            None
        };
        let hold = self.holds.swap_remove(index);
        let at = self.position(hold.item);
        if hold.over != target {
            self.leave_target(&hold);
        }
        out.append(&mut self.pending);
        self.let_go(&hold, now_us);
        if let Some(target) = target {
            out.push(target_event(&hold, target, TargetPhase::Drop, at));
        }
        if dropped && carried {
            if hold.wants.drop {
                out.push(grab_event(&hold, GrabPhase::Dropped, at, target));
            }
        } else if hold.wants.cancel {
            out.push(grab_event(&hold, GrabPhase::Cancelled, at, None));
        }
        self.dirty = true;
    }

    /// Scripts see at once who holds the item, not one frame later.
    fn show_held(&mut self, item: Id) {
        let held = self.held_by(item);
        if let Some(view) = self.world.items.get_mut(&item) {
            view.held = held;
        }
    }

    /// What happens to the item of a hold that was just taken off the list.
    fn let_go(&mut self, hold: &Hold, now_us: u64) {
        self.show_held(hold.item);
        match hold.state {
            State::Carried { .. } => self.pin(hold.item),
            State::Tethered { .. } => {
                if let Some(item) = self.items.get_mut(&hold.item) {
                    item.spring_back(now_us);
                }
            }
        }
    }

    /// Ends everything that involves an item which is going away.
    pub(crate) fn forget(&mut self, id: Id) {
        self.end_hover(|hover| hover.item == id);
        while let Some(index) = self.holds.iter().position(|hold| hold.item == id) {
            let hold = self.holds.swap_remove(index);
            self.leave_target(&hold);
            // Without a hand it stays where it is while it fades.
            self.pin(id);
        }
        let grabs: Vec<Id> = self
            .grabs
            .values()
            .filter(|grab| grab.spec.item == id)
            .map(|grab| grab.spec.id)
            .collect();
        for grab in grabs {
            self.bury(grab);
        }
        for nearest in &mut self.nearest {
            *nearest = nearest.filter(|nearest| *nearest != id);
        }
        self.world.items.remove(&id);
    }

    /// Where the hand wants a held item to be now.
    pub(crate) fn grip(&mut self, item: Id, now_us: u64) -> Option<Grip> {
        let hold = self.holds.iter_mut().find(|hold| hold.item == item)?;
        let still = Grip::At(self.items.get(&item)?.drawn.at);
        if hold.frozen {
            return Some(still);
        }
        let anchor = hold.anchor.as_ref();
        let Some(from) = reach(anchor, hold.hand, &self.world, &mut self.signals, now_us) else {
            return Some(still);
        };
        hold.pinch = from.at;
        Some(match hold.state {
            State::Carried { from, to, start_us } => {
                let t = seconds(start_us, now_us) / CATCH_UP_S;
                self.busy |= t < 1.0 && from != to;
                let by = mix(from, to, Easing::Out.at(t));
                Grip::At([hold.pinch[0] + by[0], hold.pinch[1] + by[1]])
            }
            State::Tethered { rest, .. } => Grip::Pull {
                pinch: hold.pinch,
                rest,
                compliance: self.grabs.get(&hold.grab).map_or(0.0, |grab| {
                    crate::geometry::within(grab.spec.compliance, 0.0, 1.0)
                }),
            },
        })
    }

    pub(crate) fn freeze_untracked(&mut self) {
        for hold in &mut self.holds {
            if let Some(hand) = tracked(&self.world, hold.hand) {
                hold.frozen |= hand.track_id != hold.track_id;
                hold.track_id = hand.track_id;
            } else {
                hold.frozen = true;
            }
        }
    }

    /// Measures how far tethered items are pulled and takes off the ones pulled far or fast
    /// enough.
    pub(crate) fn pull(&mut self, now_us: u64, out: &mut Vec<HostEvent>) {
        let mut came_off = Vec::new();
        for hold in &mut self.holds {
            let State::Tethered {
                rest_hu,
                source,
                pull,
                ..
            } = &mut hold.state
            else {
                continue;
            };
            let (Some(grab), Some(item)) =
                (self.grabs.get(&hold.grab), self.items.get_mut(&hold.item))
            else {
                continue;
            };
            let Some(detach) = grab.spec.detach.filter(|_| !hold.frozen) else {
                continue;
            };
            let anchor = hold.anchor.as_ref();
            let Some(from) = reach(anchor, hold.hand, &self.world, &mut self.signals, now_us)
            else {
                continue;
            };
            if source.is_some() {
                let now = item
                    .landmark()
                    .and_then(|point| in_picture(point, &self.world));
                *source = now.or(*source);
            }
            let pulled = distance(span(&from, item, *source), *rest_hu);
            let quick = pull.is_some_and(|(before, at_us)| {
                let dt = seconds(at_us, now_us);
                dt > 0.0 && pulled >= MIN_QUICK_PULL && (pulled - before) / dt >= detach.speed
            });
            *pull = Some((pulled, now_us));
            item.strand = Some(Strand {
                tether: grab.spec.tether,
                stretch: pulled / detach.distance.max(1e-3),
            });
            if pulled >= detach.distance || quick {
                let at = item.drawn.at;
                self.snaps.extend(Snap::of(item, now_us));
                hold.state = State::Carried {
                    from: sub(at, from.at),
                    to: [0.0; 2],
                    start_us: now_us,
                };
                if hold.wants.detach {
                    out.push(grab_event(hold, GrabPhase::Detached, at, None));
                }
                came_off.push(hold.item);
            }
        }
        for item in came_off {
            self.pin(item);
            self.busy = true;
        }
    }
}

/// The way from what the item hangs on to the pinch, in hand units: in the camera picture when
/// that is a landmark, on the screen otherwise.
fn span(from: &Reach, item: &Item, source: Option<P2>) -> P2 {
    let (way, hu) = match (from.camera, source) {
        (Some(pinch), Some(source)) => (sub(pinch, source), from.camera_hu),
        _ => (sub(from.at, item.source()), from.hu),
    };
    way.map(|part| part / hu)
}

// Drop targets.
impl Scene {
    /// Asks the targets that decide by themselves about every carried item, once.
    fn ask_targets(&mut self, out: &mut Vec<HostEvent>) {
        for hold in &mut self.holds {
            if !matches!(hold.state, State::Carried { .. }) {
                continue;
            }
            let at = self.items.get(&hold.item).map(|item| item.drawn.at);
            for target in self.targets.values() {
                if target.accepts == Accepts::Ask
                    && !hold.asked.iter().any(|(id, _)| *id == target.id)
                {
                    let at = at.unwrap_or(hold.pinch);
                    out.push(target_event(hold, target.id, TargetPhase::Ask, at));
                    hold.asked.push((target.id, None));
                }
            }
        }
    }

    /// The topmost target under the item's centre that takes it. Items lie above plain regions,
    /// and of those the last one registered is on top.
    fn target_under(&mut self, hold: usize, now_us: u64) -> Option<Id> {
        let hold = self.holds.get(hold)?;
        let item = self.items.get(&hold.item)?;
        let mut best: Option<(f32, Id, Id)> = None;
        for target in self.targets.values() {
            let takes = match &target.accepts {
                Accepts::Everything => true,
                Accepts::Tags(tags) => tags.iter().any(|tag| item.tags.contains(tag)),
                Accepts::Ask => hold.asked.contains(&(target.id, Some(true))),
            };
            let (z, under) = match &target.region {
                Region::Item(id) if *id == item.id || self.is_inside(*id, item.id) => continue,
                Region::Item(id) => (self.items.get(id).map_or(0.0, |i| i.drawn.z), *id),
                _ => (f32::NEG_INFINITY, Id(0)),
            };
            let rank = (z, under, target.id);
            if takes
                && best.is_none_or(|best| {
                    rank.0
                        .total_cmp(&best.0)
                        .then((rank.1, rank.2).cmp(&(best.1, best.2)))
                        .is_gt()
                })
                && target
                    .region
                    .contains(item.drawn.at, &self.world, &mut self.signals, now_us)
            {
                best = Some(rank);
            }
        }
        best.map(|(_, _, target)| target)
    }

    fn is_inside(&self, mut id: Id, group: Id) -> bool {
        while let Some(parent) = self.items.get(&id).and_then(|item| item.parent) {
            if parent == group {
                return true;
            }
            id = parent;
        }
        false
    }

    /// Follows each carried item over the targets.
    pub(crate) fn aim_at_targets(&mut self, now_us: u64, out: &mut Vec<HostEvent>) {
        self.ask_targets(out);
        for index in 0..self.holds.len() {
            let hold = &self.holds[index];
            if hold.frozen || !matches!(hold.state, State::Carried { .. }) {
                continue;
            }
            let over = self.target_under(index, now_us);
            let before = std::mem::replace(&mut self.holds[index].over, over);
            if before == over {
                continue;
            }
            let hold = &self.holds[index];
            let at = self.position(hold.item);
            for (target, phase) in [(before, TargetPhase::Leave), (over, TargetPhase::Enter)] {
                let target = target.and_then(|id| self.targets.get(&id));
                if let Some(target) = target.filter(|target| target.wants_hover) {
                    out.push(target_event(hold, target.id, phase, at));
                }
            }
        }
    }

    /// Tells the target under a hold that ended otherwise than by a drop on it.
    fn leave_target(&mut self, hold: &Hold) {
        let target = hold.over.and_then(|id| self.targets.get(&id));
        if let Some(target) = target.filter(|target| target.wants_hover) {
            let at = self.position(hold.item);
            self.pending
                .push(target_event(hold, target.id, TargetPhase::Leave, at));
        }
    }

    /// Lights up the targets that would take what is over them.
    pub(crate) fn light_targets(&mut self, now_us: u64, out: &mut DisplayList) {
        if !self.highlight {
            return;
        }
        for hold in &self.holds {
            let Some(target) = hold.over.and_then(|id| self.targets.get(&id)) else {
                continue;
            };
            match &target.region {
                Region::Rect(rect) => draw::region(Area::from_rect(*rect), out),
                Region::Circle { center, radius } => {
                    let center = self.signals.point(center, &self.world, now_us);
                    if let Some(center) = center.and_then(place) {
                        draw::round_region(center, *radius, out);
                    }
                }
                Region::Polygon(path) => draw::path_region(path, out),
                Region::Item(id) => {
                    if let Some(item) = self.world.items.get(id) {
                        draw::region(Area::from_rect(item.bounds), out);
                    }
                }
            }
        }
    }
}
