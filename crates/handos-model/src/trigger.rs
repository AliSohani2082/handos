//! Triggers: trees of primitives a script builds once and the gesture engine evaluates on every
//! tracking frame. This module only describes them; `handos-gesture` gives them meaning.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use handos_hands::{
    Role,
    features::{Finger, Pose},
};

use crate::{
    Id, Owner, P2, Point, SignalState, Snapshot,
    signal::{Cell, PointNode},
};

/// Which hand a primitive looks at. Every `Any` in one trigger is the *same* hand: the engine
/// tries the whole trigger with the left hand and with the right one, so two hands can never
/// supply half a gesture each. Under `none`, `Any` means "any hand at all".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HandSel {
    Left,
    Right,
    Any,
}

impl HandSel {
    /// The hand meant, when `Any` is bound to `any`.
    pub fn bind(self, any: Option<Role>) -> Option<Role> {
        match self {
            Self::Left => Some(Role::Left),
            Self::Right => Some(Role::Right),
            Self::Any => any,
        }
    }
}

impl From<Role> for HandSel {
    fn from(role: Role) -> Self {
        match role {
            Role::Left => Self::Left,
            Role::Right => Self::Right,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

/// An area of the world: what `inside{}` tests, a drop target covers and a screenshot captures.
#[derive(Clone, Debug)]
pub enum Region {
    /// `[x, y, width, height]`.
    Rect([f32; 4]),
    Circle {
        center: Point,
        radius: f32,
    },
    /// A closed stroke.
    Polygon(Arc<Vec<P2>>),
    /// The item's bounds, wherever it is now.
    Item(Id),
}

impl Region {
    pub fn contains(
        &self,
        at: P2,
        world: &Snapshot,
        signals: &mut SignalState,
        now_us: u64,
    ) -> bool {
        match self {
            Self::Rect(rect) => in_rect(at, *rect),
            Self::Circle { center, radius } => signals
                .point(center, world, now_us)
                .is_some_and(|c| (at[0] - c[0]).hypot(at[1] - c[1]) <= *radius),
            Self::Polygon(path) => in_polygon(at, path),
            Self::Item(id) => world
                .items
                .get(id)
                .is_some_and(|item| item.visible && in_rect(at, item.bounds)),
        }
    }

    /// `[x, y, width, height]` around the region, if it exists right now.
    pub fn bounds(
        &self,
        world: &Snapshot,
        signals: &mut SignalState,
        now_us: u64,
    ) -> Option<[f32; 4]> {
        match self {
            Self::Rect(rect) => Some(*rect),
            Self::Circle { center, radius } => {
                let c = signals.point(center, world, now_us)?;
                Some([c[0] - radius, c[1] - radius, radius * 2.0, radius * 2.0])
            }
            Self::Polygon(path) => {
                let first = *path.first()?;
                let [l, t, r, b] = path.iter().fold(
                    [first[0], first[1], first[0], first[1]],
                    |[l, t, r, b], p| [l.min(p[0]), t.min(p[1]), r.max(p[0]), b.max(p[1])],
                );
                Some([l, t, r - l, b - t])
            }
            Self::Item(id) => world.items.get(id).map(|item| item.bounds),
        }
    }
}

fn in_rect(at: P2, [x, y, w, h]: [f32; 4]) -> bool {
    at[0] >= x && at[0] <= x + w && at[1] >= y && at[1] <= y + h
}

/// Even-odd rule; the path closes itself.
fn in_polygon(at: P2, path: &[P2]) -> bool {
    let mut inside = false;
    for (i, a) in path.iter().enumerate() {
        let b = path[(i + 1) % path.len()];
        if (a[1] > at[1]) != (b[1] > at[1])
            && at[0] < (b[0] - a[0]) * (at[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    inside
}

#[derive(Clone, Debug)]
pub enum Primitive {
    /// Score: the pinch strength.
    Pinch {
        hand: HandSel,
        finger: Finger,
    },
    /// Active while `a` is within `within` hand units of `b`, measured in `b`'s hand. Between
    /// two landmarks the distance is taken in the camera picture, where touching hands touch,
    /// and the hands must look about equally large (depth ratio 0.7 to 1.4).
    Near {
        a: Point,
        b: Point,
        within: f32,
    },
    Pose {
        hand: HandSel,
        is: Pose,
    },
    /// The palm (or the back) faces the camera.
    Facing {
        hand: HandSel,
        palm: bool,
    },
    /// The listed fingers are straight and, with `others_curled`, the rest are curled.
    Extended {
        hand: HandSel,
        fingers: [bool; 5],
        others_curled: bool,
    },
    /// Fires on three turns of 0.4 hu or more within 0.6 s, along x (0), y (1) or either, and not
    /// again before the hand has come to rest.
    Shake {
        hand: HandSel,
        axis: Option<usize>,
    },
    /// Fires on 2 hu or more within 0.3 s.
    Swipe {
        hand: HandSel,
        direction: Option<Direction>,
    },
    /// Fires when a fingertip crosses the segment from `a` to `b` at `min_speed` hu/s or more,
    /// across the line. What plucks a string.
    Cross {
        hand: HandSel,
        fingers: [bool; 5],
        a: Point,
        b: Point,
        min_speed: f32,
    },
    Inside {
        point: Point,
        region: Region,
    },
    /// The hand is tracked.
    Present {
        hand: HandSel,
    },
    /// A Luau function's score, which the script thread writes once per tracking frame.
    Custom {
        name: String,
        score: Cell,
    },
}

impl Primitive {
    /// The default scores at which it begins and ends.
    pub const fn limits(&self) -> [f32; 2] {
        match self {
            Self::Pinch { .. } => [0.75, 0.45],
            Self::Facing { .. } => [0.75, 0.6],
            Self::Pose { .. } | Self::Extended { .. } | Self::Custom { .. } => [0.7, 0.5],
            // Exact: the score is 0 or 1. `Near` carries its own hysteresis in `within`.
            Self::Near { .. }
            | Self::Inside { .. }
            | Self::Present { .. }
            | Self::Shake { .. }
            | Self::Swipe { .. }
            | Self::Cross { .. } => [1.0, 0.5],
        }
    }

    /// Emits `fired` once instead of being active for a while.
    pub const fn fires(&self) -> bool {
        matches!(
            self,
            Self::Shake { .. } | Self::Swipe { .. } | Self::Cross { .. }
        )
    }

    fn hand(&self) -> Option<HandSel> {
        match self {
            Self::Pinch { hand, .. }
            | Self::Pose { hand, .. }
            | Self::Facing { hand, .. }
            | Self::Extended { hand, .. }
            | Self::Shake { hand, .. }
            | Self::Swipe { hand, .. }
            | Self::Cross { hand, .. }
            | Self::Present { hand } => Some(*hand),
            Self::Near { .. } | Self::Inside { .. } | Self::Custom { .. } => None,
        }
    }

    /// The points it reads, whose hands it depends on.
    fn points(&self) -> Vec<&Point> {
        match self {
            Self::Near { a, b, .. } | Self::Cross { a, b, .. } => vec![a, b],
            Self::Inside {
                point,
                region: Region::Circle { center, .. },
            } => vec![point, center],
            Self::Inside { point, .. } => vec![point],
            _ => Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Node {
    Prim {
        primitive: Primitive,
        /// Begin at this score or above…
        enter: f32,
        /// …and end at this one or below.
        exit: f32,
    },
    All(Vec<Trigger>),
    Any(Vec<Trigger>),
    None(Vec<Trigger>),
    /// Active while `then` is, provided it began within `within` seconds after `first` did.
    Seq {
        first: Box<Trigger>,
        then: Box<Trigger>,
        within: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hold {
    pub seconds: f32,
    /// Also begins as soon as the trigger's point has moved this many hand units, and then a
    /// release that comes after either limit still counts: it begins and ends in one frame. That
    /// is a drag: at 15 fps a quick one can start and stop between two frames.
    pub or_move: Option<f32>,
    /// Draw the closing ring while it counts down.
    pub ring: bool,
}

/// Something only one owner may use at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Resource {
    /// The whole hand, every pinch of it included.
    Hand(Role),
    Pinch(Role, Finger),
    Pointer,
    Keyboard,
}

impl Resource {
    /// Using one of them rules out using the other.
    pub fn conflicts(self, other: Self) -> bool {
        self == other
            || matches!(
                (self, other),
                (Self::Hand(a), Self::Pinch(b, _)) | (Self::Pinch(b, _), Self::Hand(a)) if a == b
            )
    }
}

/// A resource as a trigger names it: `Any` becomes the hand that made the gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResourceSel {
    Hand(HandSel),
    Pinch(HandSel, Finger),
    Pointer,
    Keyboard,
}

impl ResourceSel {
    /// Parses `hand:left`, `pinch:any:index`, `pointer`, `keyboard`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(':');
        let kind = parts.next()?;
        let hand = |part: Option<&str>| match part? {
            "left" => Some(HandSel::Left),
            "right" => Some(HandSel::Right),
            "any" => Some(HandSel::Any),
            _ => None,
        };
        let resource = match kind {
            "hand" => Self::Hand(hand(parts.next())?),
            "pinch" => Self::Pinch(hand(parts.next())?, Finger::parse(parts.next()?)?),
            "pointer" => Self::Pointer,
            "keyboard" => Self::Keyboard,
            _ => return None,
        };
        parts.next().is_none().then_some(resource)
    }

    /// `None` when it names `Any` and no hand is bound.
    pub fn bind(self, any: Option<Role>) -> Option<Resource> {
        Some(match self {
            Self::Hand(hand) => Resource::Hand(hand.bind(any)?),
            Self::Pinch(hand, finger) => Resource::Pinch(hand.bind(any)?, finger),
            Self::Pointer => Resource::Pointer,
            Self::Keyboard => Resource::Keyboard,
        })
    }
}

/// An immutable trigger; every modifier returns a new one.
#[derive(Clone, Debug)]
pub struct Trigger {
    pub node: Arc<Node>,
    /// Shared by all triggers made from the same constructor call. They compete as one: they
    /// share a claim, and once a `hold` begins, the `tap` of the same family cannot fire.
    pub family: u64,
    pub hold: Option<Hold>,
    /// Fires once when the trigger ends within this many seconds without moving.
    pub tap: Option<f32>,
    /// Fires on a second tap that begins within this many seconds after the first.
    pub double_tap: Option<f32>,
    /// Cannot begin again for this many seconds after ending.
    pub cooldown: Option<f32>,
    /// Replaces the default claims.
    pub claims: Option<Vec<ResourceSel>>,
    pub priority: i32,
}

/// How long and how still a tap must be, by default. Half of 50 recorded clicks took up to 0.39 s.
pub const TAP_S: f32 = 0.4;
pub const TAP_MOVE_HU: f32 = 0.3;
pub const DOUBLE_TAP_GAP_S: f32 = 0.4;
pub const SEQ_WITHIN_S: f32 = 0.8;
/// Who holds something for so long is noticed in time, even if the hands are seen only five times a
/// second until then.
pub const PATIENT_S: f32 = 0.4;

/// What a trigger's events report as `point`.
#[derive(Clone, Debug)]
pub enum Anchor {
    Pinch(HandSel, Finger),
    Point(Point),
    Palm(HandSel),
}

impl Trigger {
    pub fn new(node: Node) -> Self {
        static FAMILIES: AtomicU64 = AtomicU64::new(1);
        Self {
            node: Arc::new(node),
            family: FAMILIES.fetch_add(1, Ordering::Relaxed),
            hold: None,
            tap: None,
            double_tap: None,
            cooldown: None,
            claims: None,
            priority: 0,
        }
    }

    /// A trigger with the primitive's default thresholds.
    pub fn primitive(primitive: Primitive) -> Self {
        let [enter, exit] = primitive.limits();
        Self::new(Node::Prim {
            primitive,
            enter,
            exit,
        })
    }

    pub fn pinch(hand: impl Into<HandSel>, finger: Finger) -> Self {
        Self::primitive(Primitive::Pinch {
            hand: hand.into(),
            finger,
        })
    }

    pub fn with_hold(mut self, seconds: f32) -> Self {
        self.hold = Some(Hold {
            seconds,
            or_move: None,
            ring: true,
        });
        self
    }

    pub fn with_tap(mut self, max: f32) -> Self {
        self.tap = Some(max);
        self
    }

    /// Calls `visit` for every primitive, depth first, with whether it stands under a `none`.
    pub fn visit(&self, visit: &mut dyn FnMut(&Primitive, bool)) {
        self.walk(false, visit);
    }

    fn walk(&self, negated: bool, visit: &mut dyn FnMut(&Primitive, bool)) {
        match &*self.node {
            Node::Prim { primitive, .. } => visit(primitive, negated),
            Node::All(children) | Node::Any(children) => {
                for child in children {
                    child.walk(negated, visit);
                }
            }
            Node::None(children) => {
                for child in children {
                    child.walk(true, visit);
                }
            }
            Node::Seq { first, then, .. } => {
                first.walk(negated, visit);
                then.walk(negated, visit);
            }
        }
    }

    /// How many primitives it is made of; more of them win a tie for a claim.
    pub fn primitives(&self) -> usize {
        let mut n = 0;
        self.visit(&mut |_, _| n += 1);
        n
    }

    /// How many triggers it is made of, itself and every `all`, `any`, `none` and `seq` included.
    pub fn parts(&self) -> usize {
        1 + match &*self.node {
            Node::Prim { .. } => 0,
            Node::All(parts) | Node::Any(parts) | Node::None(parts) => {
                parts.iter().map(Self::parts).sum()
            }
            Node::Seq { first, then, .. } => first.parts() + then.parts(),
        }
    }

    /// A primitive outside `none` accepts either hand, so the engine runs one copy per hand.
    pub fn any_hand(&self) -> bool {
        let mut any = false;
        self.visit(&mut |primitive, negated| {
            any |= !negated && primitive.hand() == Some(HandSel::Any);
        });
        any
    }

    /// Whether it waits for somebody to hold something for a while, and nothing in it is over in a
    /// moment.
    pub fn patient(&self) -> bool {
        let long = |hold: Hold| hold.or_move.is_none() && hold.seconds >= PATIENT_S;
        self.hold.is_some_and(long) && self.steady()
    }

    fn steady(&self) -> bool {
        let steady = match &*self.node {
            // Who knows what a script looks at.
            Node::Prim { primitive, .. } => {
                !primitive.fires() && !matches!(primitive, Primitive::Custom { .. })
            }
            Node::All(parts) | Node::Any(parts) | Node::None(parts) => {
                parts.iter().all(Self::steady)
            }
            Node::Seq { .. } => false,
        };
        steady && self.tap.is_none() && self.double_tap.is_none()
    }

    /// The hands (left, right) it needs tracked, with `Any` bound to `any`. What stands under
    /// `none` needs no hand: the absence of a gesture is not lost with it.
    pub fn needs(&self, any: Option<Role>) -> [bool; 2] {
        let mut needs = [false; 2];
        self.visit(&mut |primitive, negated| {
            if negated {
                return;
            }
            if let Some(role) = primitive.hand().and_then(|hand| hand.bind(any)) {
                needs[handos_hands::identity::index(role)] = true;
            }
            for point in primitive.points() {
                let hands = point.hands();
                needs = [needs[0] || hands[0], needs[1] || hands[1]];
            }
        });
        needs
    }

    /// The claims it takes when it begins or fires, with `Any` bound to `any`: the ones given
    /// with `:claims`, or else every pinch in it.
    pub fn resources(&self, any: Option<Role>) -> Vec<Resource> {
        if let Some(claims) = &self.claims {
            return claims.iter().filter_map(|claim| claim.bind(any)).collect();
        }
        let mut resources = Vec::new();
        self.visit(&mut |primitive, negated| {
            if let Primitive::Pinch { hand, finger } = primitive
                && !negated
                && let Some(role) = hand.bind(any)
            {
                let resource = Resource::Pinch(role, *finger);
                if !resources.contains(&resource) {
                    resources.push(resource);
                }
            }
        });
        resources
    }

    /// What its events report as `point`: the first pinch point, else point `b` of the first
    /// `near`, else the point tested by `inside`, else the first hand's palm centre.
    pub fn anchor(&self) -> Option<Anchor> {
        let mut found: [Option<Anchor>; 4] = [None, None, None, None];
        self.visit(&mut |primitive, negated| {
            if negated {
                return;
            }
            let (rank, anchor) = match primitive {
                Primitive::Pinch { hand, finger } => (0, Anchor::Pinch(*hand, *finger)),
                Primitive::Near { b, .. } => (1, Anchor::Point(b.clone())),
                Primitive::Inside { point, .. } => (2, Anchor::Point(point.clone())),
                Primitive::Pose { hand, .. }
                | Primitive::Facing { hand, .. }
                | Primitive::Extended { hand, .. }
                | Primitive::Shake { hand, .. }
                | Primitive::Swipe { hand, .. }
                | Primitive::Cross { hand, .. }
                | Primitive::Present { hand } => (3, Anchor::Palm(*hand)),
                Primitive::Custom { .. } => return,
            };
            found[rank].get_or_insert(anchor);
        });
        found.into_iter().flatten().next()
    }
}

impl Anchor {
    /// The hand it belongs to, with `Any` bound to `any`.
    pub fn hand(&self, any: Option<Role>) -> Option<Role> {
        match self {
            Self::Pinch(hand, _) | Self::Palm(hand) => hand.bind(any),
            Self::Point(point) => match point.hands() {
                [true, false] => Some(Role::Left),
                [false, true] => Some(Role::Right),
                _ => any,
            },
        }
    }

    pub fn position(
        &self,
        any: Option<Role>,
        world: &Snapshot,
        signals: &mut SignalState,
        now_us: u64,
    ) -> Option<P2> {
        let node = match self {
            Self::Point(point) => return signals.point(point, world, now_us),
            Self::Pinch(hand, finger) => PointNode::Pinch(hand.bind(any)?, *finger),
            Self::Palm(hand) => PointNode::Palm(hand.bind(any)?),
        };
        signals.point(&Point::new(node), world, now_us)
    }
}

/// Where a registered trigger is live, and what its beginning means.
#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    /// `h.on` and `h.flow`: live while this mode is on the stack and no exclusive mode covers
    /// it. Needs a fresh gesture: one already being made when the binding goes live is ignored.
    Mode(String),
    /// `p:wait`: live in every mode; a gesture already being made counts.
    Wait,
    /// `h.interact.grab`: begins only over the item, and survives a hand lost for `grace`
    /// seconds.
    Grab { item: Id, grace: f32 },
}

/// A trigger as it is registered with the engine.
#[derive(Clone, Debug)]
pub struct Listen {
    pub id: Id,
    pub owner: Owner,
    pub trigger: Trigger,
    pub scope: Scope,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{ItemView, test_hand};

    fn pose(hand: HandSel, is: Pose) -> Trigger {
        Trigger::primitive(Primitive::Pose { hand, is })
    }

    #[test]
    fn a_modified_trigger_keeps_its_family() {
        let pinch = Trigger::pinch(Role::Right, Finger::Index);
        let tap = pinch.clone().with_tap(0.3);
        let hold = pinch.clone().with_hold(0.3);
        assert_eq!(tap.family, hold.family);
        assert_ne!(
            pinch.family,
            Trigger::pinch(Role::Right, Finger::Index).family
        );
    }

    #[test]
    fn only_holding_something_for_a_while_is_patient() {
        let palm = || {
            Trigger::new(Node::All(vec![
                pose(HandSel::Any, Pose::Open),
                Trigger::primitive(Primitive::Facing {
                    hand: HandSel::Any,
                    palm: true,
                }),
            ]))
        };
        assert!(palm().with_hold(0.5).patient());
        assert!(!palm().patient() && !palm().with_hold(0.2).patient());
        let mut drag = palm().with_hold(0.5);
        drag.hold.as_mut().unwrap().or_move = Some(0.3);
        assert!(!drag.patient());
        // Whatever is over in a moment makes all of it so.
        let quick = [
            Trigger::primitive(Primitive::Shake {
                hand: HandSel::Any,
                axis: None,
            }),
            Trigger::pinch(HandSel::Any, Finger::Index).with_tap(0.3),
            Trigger::new(Node::Seq {
                first: Box::new(palm()),
                then: Box::new(palm()),
                within: SEQ_WITHIN_S,
            }),
        ];
        for quick in quick {
            let either = Trigger::new(Node::Any(vec![palm(), quick]));
            assert!(!either.with_hold(0.5).patient());
        }
    }

    #[test]
    fn default_claims_are_the_pinches_outside_none() {
        let trigger = Trigger::new(Node::All(vec![
            Trigger::pinch(HandSel::Any, Finger::Index),
            pose(HandSel::Left, Pose::Open),
            Trigger::new(Node::None(vec![Trigger::pinch(
                HandSel::Any,
                Finger::Middle,
            )])),
        ]));
        assert!(trigger.any_hand());
        assert_eq!((trigger.primitives(), trigger.parts()), (3, 5));
        assert_eq!(
            trigger.resources(Some(Role::Right)),
            [Resource::Pinch(Role::Right, Finger::Index)]
        );
        assert_eq!(trigger.needs(Some(Role::Right)), [true, true]);
        let claimed = Trigger {
            claims: Some(vec![ResourceSel::Pointer]),
            ..trigger
        };
        assert_eq!(claimed.resources(None), [Resource::Pointer]);
    }

    #[test]
    fn the_absence_of_hands_needs_no_hand() {
        let nobody = Trigger::new(Node::None(vec![Trigger::primitive(Primitive::Present {
            hand: HandSel::Any,
        })]));
        assert!(!nobody.any_hand());
        assert_eq!(nobody.needs(None), [false, false]);
        assert!(nobody.anchor().is_none());
    }

    #[test]
    fn a_near_reports_its_second_point() {
        let touch = Trigger::new(Node::All(vec![
            pose(HandSel::Right, Pose::Open),
            Trigger::primitive(Primitive::Near {
                a: Point::new(PointNode::Joint(Role::Left, 8)),
                b: Point::new(PointNode::Palm(Role::Right)),
                within: 0.35,
            }),
        ]));
        let anchor = touch.anchor().unwrap();
        assert_eq!(anchor.hand(None), Some(Role::Right));
        assert_eq!(touch.needs(None), [true, true]);
        let mut world = Snapshot::default();
        world.hands[1] = Some(test_hand(Role::Right, [400.0, 300.0]));
        let at = anchor.position(None, &world, &mut SignalState::default(), 0);
        assert_eq!(at, Some([400.0, 300.0]));
    }

    #[test]
    fn a_circle_around_a_hand_needs_that_hand() {
        let near_left = Trigger::primitive(Primitive::Inside {
            point: Point::new(PointNode::Pointer),
            region: Region::Circle {
                center: Point::new(PointNode::Palm(Role::Left)),
                radius: 80.0,
            },
        });
        assert_eq!(near_left.needs(None), [true, false]);
    }

    #[test]
    fn resources_parse_and_conflict() {
        assert_eq!(
            ResourceSel::parse("pinch:any:index"),
            Some(ResourceSel::Pinch(HandSel::Any, Finger::Index))
        );
        assert_eq!(
            ResourceSel::parse("hand:left"),
            Some(ResourceSel::Hand(HandSel::Left))
        );
        for bad in ["", "hand", "hand:both", "pinch:left", "pointer:x", "mouse"] {
            assert_eq!(ResourceSel::parse(bad), None, "{bad}");
        }
        let hand = Resource::Hand(Role::Left);
        assert!(hand.conflicts(Resource::Pinch(Role::Left, Finger::Index)));
        assert!(Resource::Pinch(Role::Left, Finger::Index).conflicts(hand));
        assert!(!hand.conflicts(Resource::Pinch(Role::Right, Finger::Index)));
        assert!(!hand.conflicts(Resource::Pointer));
    }

    #[test]
    fn regions_contain_points() {
        let mut world = Snapshot::default();
        world.items.insert(
            Id(1000),
            ItemView {
                bounds: [10.0, 10.0, 20.0, 20.0],
                visible: true,
                ..ItemView::default()
            },
        );
        let mut signals = SignalState::default();
        let mut has = |region: &Region, at| region.contains(at, &world, &mut signals, 0);
        assert!(has(&Region::Item(Id(1000)), [15.0, 15.0]));
        assert!(!has(&Region::Item(Id(1001)), [15.0, 15.0]));
        let l_shape = Region::Polygon(Arc::new(vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 5.0],
            [5.0, 5.0],
            [5.0, 10.0],
            [0.0, 10.0],
        ]));
        assert!(has(&l_shape, [2.0, 8.0]));
        assert!(!has(&l_shape, [8.0, 8.0]));
        assert_eq!(
            l_shape.bounds(&world, &mut SignalState::default(), 0),
            Some([0.0, 0.0, 10.0, 10.0])
        );
    }
}
