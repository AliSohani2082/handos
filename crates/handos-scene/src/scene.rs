//! The scene: what scripts create and change, one placement pass per frame, and drawing it.

use std::collections::{BTreeMap, HashMap, HashSet};

use handos_model::{
    HostEvent, Id, Owner, Role, SignalState, Snapshot,
    command::TargetSpec,
    item::{AnchorLost, Burst, Easing, ItemSpec, Kind, Prop, z},
    snapshot::ItemView,
};
use handos_render::{DisplayList, Measure};

use crate::{
    draw::{self, Snap},
    interact::{Grab, Hold, Hover},
    item::{Item, Pass},
    particles::Particles,
    value::Eval,
};

const MAX_ITEMS: usize = 2000;
/// An item removed because its hand was lost goes this quickly.
const LOST_FADE_S: f32 = 0.15;

/// Every canvas item, the interactions with them, and what flies around them.
#[derive(Debug)]
pub struct Scene {
    /// By id, which is the order of creation: all ids come from one counter.
    pub(crate) items: BTreeMap<Id, Item>,
    pub(crate) signals: SignalState,
    /// The host's snapshot, but with the items where they are *now*. An item that follows another
    /// one created before it is therefore not a frame behind.
    pub(crate) world: Snapshot,
    particles: Particles,
    pub(crate) snaps: Vec<Snap>,

    pub(crate) grabs: BTreeMap<Id, Grab>,
    pub(crate) targets: BTreeMap<Id, TargetSpec>,
    pub(crate) holds: Vec<Hold>,
    /// Per hand (left, right): the candidate it was told about.
    pub(crate) hover: [Option<Hover>; 2],
    /// Per hand: the last candidate, which keeps a small advantage while the pinch closes.
    pub(crate) nearest: [Option<Id>; 2],
    /// Per hand and finger: the pinch is closed.
    pub(crate) closed: [[bool; 5]; 2],
    pub(crate) highlight: bool,
    /// Events caused by commands; they leave with the next ones.
    pub(crate) pending: Vec<HostEvent>,
    dead_grabs: Vec<Id>,

    /// Reused from frame to frame: the items to place, and the ones to draw.
    ids: Vec<Id>,
    placement: Vec<Id>,
    order: Vec<(f32, Id)>,
    /// A command changed something since the last render.
    pub(crate) dirty: bool,
    /// Something moves by itself.
    pub(crate) busy: bool,
    /// The item limit was reported.
    full: bool,
}

impl Default for Scene {
    fn default() -> Self {
        let mut scene = Self {
            items: BTreeMap::new(),
            signals: SignalState::default(),
            world: Snapshot::default(),
            particles: Particles::default(),
            snaps: Vec::new(),
            grabs: BTreeMap::new(),
            targets: BTreeMap::new(),
            holds: Vec::new(),
            hover: [None; 2],
            nearest: [None; 2],
            closed: [[false; 5]; 2],
            highlight: true,
            pending: Vec::new(),
            dead_grabs: Vec::new(),
            ids: Vec::new(),
            placement: Vec::new(),
            order: Vec::new(),
            dirty: false,
            busy: false,
            full: false,
        };
        scene.restyle_defaults();
        scene
    }
}

fn is_skeleton(id: Id) -> bool {
    Id::SKELETON.contains(&id)
}

// Commands from scripts.
impl Scene {
    pub fn create(&mut self, spec: ItemSpec) {
        if self.items.contains_key(&spec.id) || matches!(spec.kind, Kind::Skeleton(_)) {
            tracing::debug!(
                id = spec.id.0,
                "an item that exists already was not created"
            );
            return;
        }
        if self.items.len() >= MAX_ITEMS + Id::SKELETON.len() {
            if !self.full {
                tracing::warn!("the canvas holds {MAX_ITEMS} items; new ones are refused");
                self.full = true;
            }
            return;
        }
        self.full = false;
        let children = spec.props.iter().rev().find_map(|prop| match prop {
            Prop::Children(children) => Some(children.clone()),
            _ => None,
        });
        let id = spec.id;
        self.placement.clear();
        self.items.insert(id, Item::new(spec));
        if let Some(children) = children {
            self.adopt(id, children);
        }
        self.dirty = true;
    }

    pub fn set(&mut self, id: Id, props: Vec<Prop>) {
        self.placement.clear();
        for prop in props {
            let Some(item) = self.items.get_mut(&id).filter(|item| !item.fading()) else {
                return;
            };
            match prop {
                Prop::Children(children) => self.adopt(id, children),
                prop => item.set(prop),
            }
        }
        self.dirty = true;
    }

    pub fn animate(&mut self, id: Id, props: Vec<Prop>, seconds: f32, easing: Easing, now_us: u64) {
        self.placement.clear();
        for prop in props {
            let Some(item) = self.items.get_mut(&id).filter(|item| !item.fading()) else {
                return;
            };
            if let Prop::Children(children) = prop {
                self.adopt(id, children);
                continue;
            }
            let mut eval = Eval {
                signals: &mut self.signals,
                world: &self.world,
                now_us,
                busy: false,
            };
            item.animate(prop, seconds, easing, &mut eval);
        }
        self.dirty = true;
    }

    /// Takes an item away, and the children of a group with it. It cannot be touched and no
    /// script sees it from now on, but it fades for `fade` seconds. A skeleton is only hidden.
    pub fn remove(&mut self, id: Id, fade: f32, now_us: u64) {
        if is_skeleton(id) {
            self.set(id, vec![Prop::Visible(handos_model::Bool::Const(false))]);
            return;
        }
        for id in self.family(id) {
            self.forget(id);
            let Some(item) = self.items.get_mut(&id) else {
                continue;
            };
            if fade > 0.0 && fade.is_finite() && item.drawn.shown {
                item.begin_fade(now_us, fade);
            } else {
                self.delete(id);
            }
        }
        self.dirty = true;
    }

    /// Hands an item, and a group's children, to `owner`. Returns the grabs on it, which move to
    /// the new owner too.
    pub fn own(&mut self, id: Id, owner: Owner) -> Vec<Id> {
        if is_skeleton(id) {
            return Vec::new();
        }
        let family = self.family(id);
        for id in &family {
            if let Some(item) = self.items.get_mut(id) {
                item.owner = owner;
            }
        }
        let mut moved = Vec::new();
        for (id, grab) in &mut self.grabs {
            if family.contains(&grab.spec.item) {
                grab.spec.owner = owner;
                moved.push(*id);
            }
        }
        moved
    }

    /// Ends a stroke: it keeps its shape and stops following its pen.
    pub fn finish(&mut self, id: Id) {
        self.placement.clear();
        if let Some(item) = self.items.get_mut(&id) {
            item.pen.finish();
            self.dirty = true;
        }
    }

    pub fn pluck(&mut self, id: Id, at: f32, strength: f32, now_us: u64) {
        if let Some(item) = self.items.get_mut(&id) {
            item.pluck(at, strength, now_us);
            self.dirty = true;
        }
    }

    pub fn burst(&mut self, burst: Burst, now_us: u64) {
        self.particles.burst(&burst, now_us);
        self.dirty = true;
    }

    /// A scope ended: its grabs and targets are gone and its items fade out.
    pub fn release(&mut self, owner: Owner, fade: f32, now_us: u64) {
        let registered: Vec<Id> = self
            .grabs
            .values()
            .map(|grab| (grab.spec.id, grab.spec.owner))
            .chain(
                self.targets
                    .values()
                    .map(|target| (target.id, target.owner)),
            )
            .filter(|(_, of)| *of == owner)
            .map(|(id, _)| id)
            .collect();
        for id in registered {
            self.drop_registration(id, now_us);
        }
        // Release only what the scope still owns. An explicit remove(group) still removes
        // the whole group, but a child handed to another owner survives its parent's scope.
        let survivors: Vec<_> = self
            .items
            .values()
            .filter(|item| {
                item.owner != owner
                    && item
                        .parent
                        .and_then(|id| self.items.get(&id))
                        .is_some_and(|parent| parent.owner == owner)
            })
            .map(|item| item.id)
            .collect();
        for child in survivors {
            self.pin(child);
        }
        let owned: Vec<Id> = self
            .items
            .values()
            .filter(|item| {
                item.owner == owner
                    && !item.fading()
                    && !is_skeleton(item.id)
                    && item
                        .parent
                        .and_then(|id| self.items.get(&id))
                        .is_none_or(|parent| parent.owner != owner)
            })
            .map(|item| item.id)
            .collect();
        for id in owned {
            self.remove(id, fade, now_us);
        }
    }

    /// Everything scripts made goes away, for a new generation.
    pub fn clear(&mut self, fade: f32, now_us: u64) {
        let mut owners: Vec<Owner> = Vec::new();
        let items = self.items.values().map(|item| item.owner);
        let grabs = self.grabs.values().map(|grab| grab.spec.owner);
        let targets = self.targets.values().map(|target| target.owner);
        for owner in items.chain(grabs).chain(targets) {
            if owner != Owner::Host && !owners.contains(&owner) {
                owners.push(owner);
            }
        }
        for owner in owners {
            self.release(owner, fade, now_us);
        }
    }

    /// How many items scripts have on the canvas.
    pub fn len(&self) -> usize {
        self.items
            .values()
            .filter(|item| !is_skeleton(item.id) && !item.fading())
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A new generation starts: the skeletons get their default look back.
    pub fn restyle_defaults(&mut self) {
        self.placement.clear();
        for role in [Role::Left, Role::Right] {
            let id = Id::skeleton(role);
            let item = Item::new(ItemSpec {
                id,
                kind: Kind::Skeleton(role),
                owner: Owner::Host,
                props: vec![Prop::OnAnchorLost(AnchorLost::Hide)],
            });
            self.items.insert(id, item);
        }
        self.dirty = true;
    }

    /// Grabs whose item is gone; the host drops their triggers.
    pub fn take_dead_grabs(&mut self) -> Vec<Id> {
        std::mem::take(&mut self.dead_grabs)
    }

    pub(crate) fn bury(&mut self, grab: Id) {
        self.grabs.remove(&grab);
        self.dead_grabs.push(grab);
    }

    /// An item and everything in it, if it is a group.
    fn family(&self, id: Id) -> Vec<Id> {
        let mut family = vec![id];
        let mut next = 0;
        while let Some(id) = family.get(next) {
            if let Some(item) = self.items.get(id) {
                family.extend_from_slice(&item.children);
            }
            next += 1;
        }
        family
    }

    /// Makes `children` the children of a group, taking them out of any other one. A group
    /// cannot contain itself.
    fn adopt(&mut self, group: Id, children: Vec<Id>) {
        let Some(item) = self.items.get_mut(&group) else {
            return;
        };
        if item.kind != Kind::Group {
            return;
        }
        let before = std::mem::take(&mut item.children);
        for child in children {
            let fits = !is_skeleton(child)
                && self.items.get(&child).is_some_and(|item| !item.fading())
                && !self.family(child).contains(&group);
            if !fits {
                continue;
            }
            self.leave_group(child);
            if let Some(item) = self.items.get_mut(&child) {
                item.parent = Some(group);
            }
            if let Some(item) = self.items.get_mut(&group) {
                item.children.push(child);
            }
        }
        let now = self.items.get(&group).map_or(&[][..], |g| &g.children);
        let gone: Vec<Id> = before.into_iter().filter(|c| !now.contains(c)).collect();
        for child in gone {
            if let Some(child) = self.items.get_mut(&child) {
                child.pin();
            }
        }
    }

    fn leave_group(&mut self, id: Id) {
        let parent = self.items.get(&id).and_then(|item| item.parent);
        if let Some(group) = parent.and_then(|parent| self.items.get_mut(&parent)) {
            group.children.retain(|child| *child != id);
        }
    }

    /// Cuts an item loose from its anchor and its group: it stays where it is drawn.
    pub(crate) fn pin(&mut self, id: Id) {
        self.placement.clear();
        self.leave_group(id);
        if let Some(item) = self.items.get_mut(&id) {
            if item.parent.is_some() {
                self.pending.push(HostEvent::Loose(id));
            }
            item.pin();
        }
    }

    fn delete(&mut self, id: Id) {
        self.placement.clear();
        self.leave_group(id);
        if let Some(item) = self.items.remove(&id) {
            for child in item.children {
                if let Some(child) = self.items.get_mut(&child) {
                    child.pin();
                }
            }
        }
        self.world.items.remove(&id);
    }
}

// Every frame.
impl Scene {
    /// Once per tracking frame, before the engine: positions, pull, targets, hover and lost
    /// anchors.
    pub fn track(
        &mut self,
        world: &Snapshot,
        now_us: u64,
        measure: &mut dyn Measure,
        out: &mut Vec<HostEvent>,
    ) {
        self.look_at(world);
        out.append(&mut self.pending);
        self.freeze_untracked();
        let lost = self.advance(Pass::Track, now_us, measure);
        self.pull(now_us, out);
        self.aim_at_targets(now_us, out);
        self.find_candidates(now_us, out);
        for id in lost {
            let family = self.family(id);
            self.remove(id, LOST_FADE_S, now_us);
            out.append(&mut self.pending);
            out.extend(family.into_iter().map(HostEvent::Removed));
        }
    }

    /// What scripts and triggers may know about the items (fills [`Snapshot::items`]).
    pub fn views(&self, out: &mut HashMap<Id, ItemView>) {
        out.clear();
        out.extend(
            self.world
                .items
                .iter()
                .map(|(id, view)| (*id, view.clone())),
        );
    }

    /// Appends everything to draw, back to front. `world` may hold hands predicted for display.
    pub fn render(
        &mut self,
        world: &Snapshot,
        now_us: u64,
        measure: &mut dyn Measure,
        out: &mut DisplayList,
    ) {
        self.look_at(world);
        self.advance(Pass::Redraw, now_us, measure);
        self.dirty = false;

        let mut order = std::mem::take(&mut self.order);
        order.clear();
        order.extend(self.items.values().map(|item| (item.drawn.z, item.id)));
        order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let carried = order.partition_point(|(z, _)| *z < z::HELD);
        self.draw_items(&order[..carried], out);
        self.light_targets(now_us, out);
        self.draw_items(&order[carried..], out);
        self.order = order;

        for snap in &mut self.snaps {
            if let Some(item) = self.items.get(&snap.item) {
                snap.end = item.drawn.at;
            }
            snap.draw(now_us, out);
        }
        self.particles.draw(out);
    }

    /// The next frame will look different even if no hand moves.
    pub fn animating(&self) -> bool {
        self.dirty || self.busy
    }

    fn draw_items(&self, order: &[(f32, Id)], out: &mut DisplayList) {
        for (_, id) in order {
            if let Some(item) = self.items.get(id) {
                let hovered =
                    self.highlight && self.hover.iter().flatten().any(|hover| hover.item == *id);
                draw::item(item, hovered, out);
            }
        }
    }

    /// Takes over the hands, the pointer and the outputs; the items are the scene's own.
    pub(crate) fn look_at(&mut self, world: &Snapshot) {
        self.world.seq = world.seq;
        self.world.t_us = world.t_us;
        self.world.hands.clone_from(&world.hands);
        self.world.pointer = world.pointer;
        if self.world.outputs != world.outputs {
            self.world.outputs.clone_from(&world.outputs);
        }
        if self.world.mode != world.mode {
            self.world.mode.clone_from(&world.mode);
        }
    }

    /// Moves everything on to `now_us`. Returns the items to remove because their anchor's hand
    /// was lost.
    fn advance(&mut self, pass: Pass, now_us: u64, measure: &mut dyn Measure) -> Vec<Id> {
        self.signals.begin_frame(now_us);
        self.particles.advance(now_us);
        self.snaps.retain(|snap| !snap.over(now_us));
        self.busy = !self.particles.is_empty() || !self.snaps.is_empty();

        let mut ids = std::mem::take(&mut self.ids);
        ids.clear();
        ids.extend(self.items.values().filter(|i| i.fading()).map(|i| i.id));
        for id in &ids {
            if self.items.get(id).is_some_and(|i| i.faded_away(now_us)) {
                self.delete(*id);
            } else {
                self.busy = true;
            }
        }
        ids.clear();
        if self.placement.is_empty() {
            self.order_sources();
        }
        // Only a position established this pass can be an anchor. A back edge in a cycle
        // therefore behaves like a missing anchor instead of feeding last frame back in.
        self.world.items.clear();
        let mut lost = Vec::new();
        for index in 0..self.placement.len() {
            let id = self.placement[index];
            let grip = self.grip(id, now_us);
            let held = self.held_by(id);
            let frame = self
                .items
                .get(&id)
                .and_then(|i| self.items.get(&i.parent?))
                .map(Item::frame);
            let Some(item) = self.items.get_mut(&id) else {
                continue;
            };
            let mut eval = Eval {
                signals: &mut self.signals,
                world: &self.world,
                now_us,
                busy: false,
            };
            if !item.place(frame.as_ref(), grip, pass, &mut eval, measure) {
                lost.push(id);
            }
            self.busy |= eval.busy;
            if held.is_some() {
                item.drawn.z = item.drawn.z.max(z::HELD);
            }
            if !item.fading() {
                if item.located {
                    self.world.items.insert(id, item.view(held));
                } else {
                    ids.push(id);
                }
            }
        }
        // Scripts still see unanchored items, with visible set to false.
        for id in &ids {
            if let Some(item) = self.items.get(id) {
                self.world.items.insert(*id, item.view(self.held_by(*id)));
            }
        }
        self.ids = ids;
        // A group's bounds need the opposite order, from the innermost child out.
        for id in self.placement.iter().rev() {
            let Some(group) = self.items.get(id).filter(|i| !i.children.is_empty()) else {
                continue;
            };
            let area = group
                .children
                .iter()
                .filter_map(|child| self.items.get(child))
                .filter(|child| child.drawn.shown)
                .map(|child| child.drawn.area)
                .reduce(crate::geometry::Area::join);
            if let Some(area) = area {
                if let Some(group) = self.items.get_mut(id) {
                    group.drawn.area = area;
                }
                if let Some(view) = self.world.items.get_mut(id) {
                    view.bounds = area.rect();
                }
            }
        }
        self.busy |= self.signals.moving();
        lost
    }

    /// Cache an iterative depth-first traversal until a command changes the dependencies.
    /// Mark on entry so even a self-reference cannot grow the stack indefinitely.
    fn order_sources(&mut self) {
        let mut seen = HashSet::with_capacity(self.items.len());
        let mut stack = Vec::new();
        for &root in self.items.keys() {
            stack.push((root, false));
            while let Some((id, ready)) = stack.pop() {
                if ready {
                    self.placement.push(id);
                } else if seen.insert(id)
                    && let Some(item) = self.items.get(&id)
                {
                    stack.push((id, true));
                    item.sources(|source| stack.push((source, false)));
                }
            }
        }
    }
}
