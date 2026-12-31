//! One canvas item: its properties, where they put it this frame, and how far a pinch is from it.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use handos_model::{
    Bool, Id, Num, Owner, P2, Point, Rgba, Role,
    item::{
        AnchorLost, Easing, Fit, Follow, Hit, ImageData, ItemSpec, Kind, Prop, TextAlign, Vertex, z,
    },
    signal::spring_step,
    snapshot::ItemView,
};
use handos_render::{Measure, Style, TextRun};

use crate::{
    geometry::{
        Area, add, box_area, distance, length, place, sub, times, to_box, to_ellipse, to_path,
        turned, within,
    },
    pen::Pen,
    value::{Anchor, ColorValue, Eval, NumValue, drawable, is_fixed, seconds},
    vibration::Vibration,
};

const WHITE: Rgba = [1.0; 4];
/// Pixels; larger than any wall of screens, small enough for a texture coordinate.
const MAX_SIDE: f32 = 16_384.0;
const MAX_SCALE: f32 = 100.0;
const MAX_LINE: f32 = 512.0;
const MAX_FONT: f32 = 1000.0;
const MAX_TEXT: usize = 4096;
/// A spring that was let go is back once it is this close, in pixels.
const BACK: f32 = 0.3;

/// The place, turn, scale and opacity a group gives its children.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub at: P2,
    pub z: f32,
    pub shown: bool,
    pub inherited: Inherited,
}

/// What a group passes on. An item that leaves its group keeps it, so that nothing jumps.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Inherited {
    pub rotation: f32,
    pub scale: f32,
    pub opacity: f32,
}

impl Default for Inherited {
    fn default() -> Self {
        Self {
            rotation: 0.0,
            scale: 1.0,
            opacity: 1.0,
        }
    }
}

/// How a hand moves the item it holds.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Grip {
    /// Carried or frozen: the centre is here.
    At(P2),
    /// Tethered: follows this share of how far the pinch moved relative to the source.
    Pull {
        pinch: P2,
        rest: P2,
        compliance: f32,
    },
}

/// Why an item is placed: a tracking frame, or a redraw between two of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pass {
    Track,
    Redraw,
}

/// What a script put into a text item, and the laid-out result.
#[derive(Debug)]
pub(crate) struct Text {
    text: String,
    font: Option<String>,
    size: NumValue,
    pub background: ColorValue,
    padding: f32,
    max_width: Option<f32>,
    /// Of the whole box.
    width: Option<f32>,
    align: TextAlign,
    /// Rebuilt when something above changes; equal runs are shaped once by the renderer.
    pub run: Option<Arc<TextRun>>,
    run_size: P2,
}

impl Text {
    fn new() -> Self {
        Self {
            text: String::new(),
            font: None,
            size: NumValue::new(24.0),
            background: ColorValue::new(None),
            padding: 8.0,
            max_width: None,
            width: None,
            align: TextAlign::default(),
            run: None,
            run_size: [0.0; 2],
        }
    }

    fn lay_out(&mut self, eval: &mut Eval, measure: &mut dyn Measure) {
        self.background.eval(eval);
        // Half pixels, so that an animated size does not shape the text anew on every frame.
        let size = (within(self.size.eval(eval), 1.0, MAX_FONT) * 2.0).round() / 2.0;
        let inner = self
            .width
            .map(|width| (width - 2.0 * self.margin()).max(1.0));
        let max_width = inner.or(self.max_width);
        let same = |run: &Arc<TextRun>| run.size == size && run.max_width == max_width;
        if self.run.as_ref().is_some_and(same) {
            return;
        }
        let run = TextRun {
            text: self.text.clone(),
            font: self.font.clone(),
            size,
            max_width,
            align: self.align,
        };
        self.run_size = measure.measure(&run).map(side);
        self.run = Some(Arc::new(run));
    }

    pub fn has_background(&self) -> bool {
        self.background.now()[3] > 0.0
    }

    /// Between the text and the edge of its box.
    fn margin(&self) -> f32 {
        if self.has_background() {
            self.padding
        } else {
            0.0
        }
    }

    fn padded(&self) -> P2 {
        let [w, h] = self.run_size.map(|side| side + 2.0 * self.margin());
        [self.width.unwrap_or(w), h]
    }

    /// How far right of the middle of its box the text stands, before scaling.
    pub fn shift(&self) -> f32 {
        let Some(width) = self.width else { return 0.0 };
        let room = (width / 2.0 - self.margin() - self.run_size[0] / 2.0).max(0.0);
        match self.align {
            TextAlign::Left => -room,
            TextAlign::Center => 0.0,
            TextAlign::Right => room,
        }
    }
}

/// Where the last evaluation put the item and what it looks like there.
#[derive(Clone, Debug)]
pub(crate) struct Drawn {
    pub at: P2,
    pub rotation: f32,
    pub scale: f32,
    pub opacity: f32,
    pub z: f32,
    /// Its anchor exists and nothing hides it.
    pub shown: bool,
    /// Boxes: width and height, scaled but not turned.
    pub size: P2,
    /// Lines, polylines, strings and skeletons.
    pub points: Vec<P2>,
    pub area: Area,
    /// The hand of a skeleton is only guessed at.
    pub coasting: bool,
}

/// The way back of an item that was let go before it came off.
#[derive(Clone, Copy, Debug)]
struct Recoil {
    by: P2,
    velocity: P2,
    from: f32,
    at_us: u64,
}

/// The slime or line between an item and what it is pulled off.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Strand {
    pub tether: handos_model::command::Tether,
    /// 0 at rest, 1 where it snaps.
    pub stretch: f32,
}

#[derive(Debug)]
pub(crate) struct Item {
    pub id: Id,
    pub kind: Kind,
    pub owner: Owner,
    pub parent: Option<Id>,
    pub children: Vec<Id>,
    pub tags: Vec<String>,
    pub hit: Hit,
    on_lost: AnchorLost,

    anchor: Anchor,
    offset: [NumValue; 2],
    follow: Follow,
    rotation: NumValue,
    scale: NumValue,
    opacity: NumValue,
    z: NumValue,
    visible: Bool,

    pub color: ColorValue,
    pub glow: NumValue,
    pub width: NumValue,
    pub radius: NumValue,
    extent: Option<[NumValue; 2]>,
    pub sweep: NumValue,
    pub text: Text,
    pub image: Option<Arc<ImageData>>,
    pub fit: Fit,
    vertices: Vec<Vertex>,
    /// `None` until a script gives one: a shape with neither gets a white border.
    fill: Option<ColorValue>,
    border: Option<ColorValue>,
    pub border_width: NumValue,
    ends: [Anchor; 2],
    smoothing: f32,
    pub pen: Pen,
    pub vibration: Vibration,
    pub joints: Option<(Rgba, f32)>,
    pub outline: Option<Rgba>,

    inherited: Inherited,
    /// Where it belongs, before a hand or a recoil moves it.
    natural: Option<P2>,
    /// The absolute points of lines and strings, before the same.
    raw: Vec<P2>,
    scratch: Vec<P2>,
    /// The spring that follows the anchor; a new one whenever the anchor returns.
    spring: Option<u64>,
    recoil: Option<Recoil>,
    pub strand: Option<Strand>,
    /// When it started to disappear, and in how many seconds.
    fade: Option<(u64, f32)>,
    pub drawn: Drawn,
    pub located: bool,
}

/// Apart from the keys that signals count upwards from 1.
fn spring_key() -> u64 {
    static KEYS: AtomicU64 = AtomicU64::new(1 << 63);
    KEYS.fetch_add(1, Ordering::Relaxed)
}

fn side(v: f32) -> f32 {
    within(v, 0.0, MAX_SIDE)
}

impl Item {
    pub fn new(spec: ItemSpec) -> Self {
        let style = Style::overlay();
        let (color, width, glow) = match spec.kind {
            Kind::String => ([0.62, 0.88, 1.0, 1.0], 3.0, 14.0),
            Kind::Skeleton(_) => (style.line_rgba, style.line_width, 0.0),
            _ => (WHITE, 4.0, 0.0),
        };
        let mut item = Self {
            id: spec.id,
            kind: spec.kind,
            owner: spec.owner,
            parent: None,
            children: Vec::new(),
            tags: Vec::new(),
            hit: Hit::default(),
            // What was drawn does not vanish because the pen's hand left the picture.
            on_lost: if spec.kind == Kind::Stroke {
                AnchorLost::Hold
            } else {
                AnchorLost::default()
            },
            anchor: Anchor::default(),
            offset: [NumValue::new(0.0), NumValue::new(0.0)],
            follow: Follow::default(),
            rotation: NumValue::new(0.0),
            scale: NumValue::new(1.0),
            opacity: NumValue::new(1.0),
            z: NumValue::new(if matches!(spec.kind, Kind::Skeleton(_)) {
                z::SKELETON
            } else {
                z::ITEM
            }),
            visible: Bool::Const(true),
            color: ColorValue::new(Some(color)),
            glow: NumValue::new(glow),
            width: NumValue::new(width),
            radius: NumValue::new(if spec.kind == Kind::Text { 8.0 } else { 0.0 }),
            extent: None,
            sweep: NumValue::new(1.0),
            text: Text::new(),
            image: None,
            fit: Fit::default(),
            vertices: Vec::new(),
            fill: None,
            border: None,
            border_width: NumValue::new(2.0),
            ends: [Anchor::default(), Anchor::default()],
            smoothing: 0.5,
            pen: Pen::default(),
            vibration: Vibration::default(),
            joints: Some((style.joint_rgba, style.joint_radius)),
            outline: style.outline_rgba,
            inherited: Inherited::default(),
            natural: None,
            raw: Vec::new(),
            scratch: Vec::new(),
            spring: None,
            recoil: None,
            strand: None,
            fade: None,
            located: false,
            drawn: Drawn {
                at: [0.0; 2],
                rotation: 0.0,
                scale: 1.0,
                opacity: 1.0,
                z: 0.0,
                shown: false,
                size: [0.0; 2],
                points: Vec::new(),
                area: Area([0.0; 4]),
                coasting: false,
            },
        };
        for prop in spec.props {
            item.set(prop);
        }
        item
    }

    /// Unsupported properties must not introduce invisible anchors or animations.
    fn accepts(&self, prop: &Prop) -> bool {
        use Kind::*;
        match prop {
            Prop::Points(_) => matches!(self.kind, Line | Polyline),
            Prop::From(_) => matches!(self.kind, Stroke | String),
            Prop::To(_) => self.kind == String,
            Prop::Sweep(_) => self.kind == Ellipse,
            Prop::Width(_) => matches!(self.kind, Stroke | String | Skeleton(_)),
            Prop::Radius(_) => matches!(self.kind, Text | Rect | Image),
            Prop::Extent(_) => matches!(self.kind, Rect | Ellipse | Image),
            Prop::Stroke(_) | Prop::StrokeWidth(_) | Prop::Fill(_) => {
                matches!(self.kind, Rect | Ellipse | Line | Polyline)
            }
            Prop::Color(_) => matches!(self.kind, Text | Stroke | String | Skeleton(_)),
            Prop::Glow(_) => !matches!(self.kind, Text | Image | Group),
            _ => true,
        }
    }

    /// `Children` is not handled here: it concerns other items too.
    pub fn set(&mut self, prop: Prop) {
        if !self.accepts(&prop) {
            return;
        }
        match prop {
            Prop::At(point) => self.anchor.set(point),
            Prop::Offset(to) => set_pair(&mut self.offset, to),
            Prop::Follow(follow) => {
                self.follow = follow;
                self.spring = None;
            }
            Prop::Rotation(to) => self.rotation.set(to),
            Prop::Scale(to) => self.scale.set(to),
            Prop::Opacity(to) => self.opacity.set(to),
            Prop::Z(to) => self.z.set(to),
            Prop::Visible(visible) => self.visible = visible,
            Prop::Hit(hit) => self.hit = hit,
            Prop::Tags(tags) => self.tags = tags,
            Prop::OnAnchorLost(rule) => self.on_lost = rule,
            Prop::Color(color) => self.color.set(Some(color)),
            Prop::Glow(to) => self.glow.set(to),
            Prop::Width(to) => self.width.set(to),
            Prop::Radius(to) => self.radius.set(to),
            Prop::Extent(to) => set_pair(self.extent.get_or_insert_with(no_extent), to),
            Prop::Sweep(to) => self.sweep.set(to),
            Prop::Text(mut text) => {
                if let Some((end, _)) = text.char_indices().nth(MAX_TEXT) {
                    text.truncate(end);
                }
                self.text.text = text;
                self.text.run = None;
            }
            Prop::Font(font) => {
                self.text.font = font;
                self.text.run = None;
            }
            Prop::Size(to) => self.text.size.set(to),
            Prop::Background(color) => self.text.background.set(color),
            Prop::Padding(padding) => self.text.padding = side(padding),
            Prop::MaxWidth(width) => {
                self.text.max_width = width.map(|w| within(w, 1.0, MAX_SIDE));
                self.text.run = None;
            }
            Prop::BoxWidth(width) => {
                self.text.width = width.map(|w| within(w, 1.0, MAX_SIDE));
                self.text.run = None;
            }
            Prop::Align(align) => {
                self.text.align = align;
                self.text.run = None;
            }
            Prop::Image(image) => self.image = Some(image),
            Prop::Fit(fit) => self.fit = fit,
            Prop::Points(vertices) => self.vertices = vertices,
            Prop::Fill(color) => self.fill.get_or_insert_with(no_color).set(color),
            Prop::Stroke(color) => self.border.get_or_insert_with(no_color).set(color),
            Prop::StrokeWidth(to) => self.border_width.set(to),
            Prop::From(point) => self.ends[0].set(point),
            Prop::To(point) => self.ends[1].set(point),
            Prop::Smoothing(smoothing) => self.smoothing = within(smoothing, 0.0, 1.0),
            Prop::Joints(joints) => {
                self.joints = joints.map(|(color, radius)| (drawable(color), radius));
            }
            Prop::Outline(outline) => self.outline = outline.map(drawable),
            Prop::Children(_) => {}
        }
    }

    /// Moves a number, a colour or the anchor there over time; anything else is set at once.
    pub fn animate(&mut self, prop: Prop, seconds: f32, easing: Easing, eval: &mut Eval) {
        if !self.accepts(&prop) {
            return;
        }
        let mut pair = |pair: &mut [NumValue; 2], [x, y]: [Num; 2]| {
            pair[0].animate(x, seconds, easing, eval);
            pair[1].animate(y, seconds, easing, eval);
        };
        match prop {
            Prop::Offset(to) => pair(&mut self.offset, to),
            Prop::Extent(to) => {
                let natural = self.natural_extent();
                let extent = self
                    .extent
                    .get_or_insert_with(|| natural.map(NumValue::new));
                pair(extent, to);
            }
            Prop::At(to) => {
                if self.anchor.point().is_none()
                    && let Some(at) = self.natural
                {
                    self.anchor.set(Point::fixed(sub(
                        at,
                        self.offset.each_ref().map(NumValue::now),
                    )));
                }
                self.anchor.animate(to, seconds, easing, eval);
            }
            Prop::Rotation(to) => self.rotation.animate(to, seconds, easing, eval),
            Prop::Scale(to) => self.scale.animate(to, seconds, easing, eval),
            Prop::Opacity(to) => self.opacity.animate(to, seconds, easing, eval),
            Prop::Z(to) => self.z.animate(to, seconds, easing, eval),
            Prop::Glow(to) => self.glow.animate(to, seconds, easing, eval),
            Prop::Width(to) => self.width.animate(to, seconds, easing, eval),
            Prop::Radius(to) => self.radius.animate(to, seconds, easing, eval),
            Prop::Sweep(to) => self.sweep.animate(to, seconds, easing, eval),
            Prop::Size(to) => self.text.size.animate(to, seconds, easing, eval),
            Prop::StrokeWidth(to) => self.border_width.animate(to, seconds, easing, eval),
            Prop::Color(to) => self.color.animate(Some(to), seconds, easing, eval),
            Prop::Background(to) => self.text.background.animate(to, seconds, easing, eval),
            Prop::Fill(to) => {
                let fill = self.fill.get_or_insert_with(no_color);
                fill.animate(to, seconds, easing, eval);
            }
            Prop::Stroke(to) => {
                let current = self.border();
                let border = self
                    .border
                    .get_or_insert_with(|| ColorValue::new(Some(current)));
                border.animate(to, seconds, easing, eval);
            }
            other => self.set(other),
        }
    }

    pub fn fill(&self) -> Rgba {
        self.fill.as_ref().map_or([0.0; 4], ColorValue::now)
    }

    /// The border as given; white on a shape that would be invisible because nobody gave it any
    /// colour, and on a line that got only a fill.
    pub fn border(&self) -> Rgba {
        let unfilled = matches!(self.kind, Kind::Line | Kind::Polyline) || self.fill()[3] <= 0.0;
        match &self.border {
            Some(border) => border.now(),
            None if unfilled => WHITE,
            None => [0.0; 4],
        }
    }

    pub fn begin_fade(&mut self, now_us: u64, seconds: f32) {
        self.fade.get_or_insert((now_us, seconds));
    }

    pub fn fading(&self) -> bool {
        self.fade.is_some()
    }

    pub fn faded_away(&self, now_us: u64) -> bool {
        self.fade
            .is_some_and(|(start, span)| seconds(start, now_us) >= span)
    }

    /// Somebody could see it and take hold of it.
    pub fn interactive(&self) -> bool {
        self.drawn.shown
            && self.drawn.opacity > 0.01
            && self.fade.is_none()
            && self.hit != Hit::None
            && !matches!(self.kind, Kind::Skeleton(_))
    }

    /// It rides on something that can move, so there is something to pull it off.
    pub fn rides(&self) -> bool {
        match self.kind {
            Kind::Stroke | Kind::Skeleton(_) => false,
            Kind::String => self
                .ends
                .iter()
                .any(|end| end.point().is_some_and(|p| !is_fixed(p))),
            _ if self.parent.is_some() => true,
            _ => match self.anchor.point() {
                Some(point) => !is_fixed(point),
                None => self
                    .vertices
                    .iter()
                    .any(|v| matches!(v, Vertex::At(p) if !is_fixed(p))),
            },
        }
    }

    /// Place the sources before their readers, irrespective of creation order.
    pub fn sources(&self, mut visit: impl FnMut(Id)) {
        for value in self
            .offset
            .iter()
            .chain(self.extent.iter().flatten())
            .chain([
                &self.rotation,
                &self.scale,
                &self.opacity,
                &self.z,
                &self.width,
                &self.glow,
                &self.radius,
                &self.border_width,
                &self.sweep,
                &self.text.size,
            ])
        {
            value.sources(&mut visit);
        }
        for point in self.ends.iter().filter_map(Anchor::point) {
            crate::value::point_sources(point, &mut visit);
        }
        for vertex in &self.vertices {
            if let Vertex::At(point) = vertex {
                crate::value::point_sources(point, &mut visit);
            }
        }
        if let Some(parent) = self.parent {
            visit(parent);
        } else if let Some(point) = self.anchor.point() {
            crate::value::point_sources(point, &mut visit);
        }
    }

    /// The hands (left, right) its place depends on.
    pub fn hands(&self) -> [bool; 2] {
        let vertices = self.vertices.iter().filter_map(|vertex| match vertex {
            Vertex::At(point) => Some(point),
            Vertex::Offset(_) => None,
        });
        let ends = self.ends.iter().filter_map(Anchor::point);
        self.anchor
            .point()
            .into_iter()
            .chain(vertices)
            .chain(ends)
            .fold([false; 2], |[l, r], point| {
                let [left, right] = point.hands();
                [l || left, r || right]
            })
    }

    /// The landmark it hangs on, if it hangs on one directly.
    pub fn landmark(&self) -> Option<&Point> {
        let own = self.parent.is_none() && self.kind != Kind::String;
        self.anchor
            .point()
            .filter(|point| own && point.landmark().is_some())
    }

    /// Where the thing it hangs on is: a tether starts here.
    pub fn source(&self) -> P2 {
        let own = self.parent.is_none() && self.kind != Kind::String;
        self.anchor
            .now()
            .filter(|_| own)
            .or(self.natural)
            .unwrap_or(self.drawn.at)
    }

    /// Works out where the item is and what it looks like. False when its anchor's hand was
    /// lost and it wants to be removed for that.
    pub fn place(
        &mut self,
        frame: Option<&Frame>,
        grip: Option<Grip>,
        pass: Pass,
        eval: &mut Eval,
        measure: &mut dyn Measure,
    ) -> bool {
        let stays = grip.is_some() || self.fade.is_some() || self.on_lost == AnchorLost::Hold;
        let found = self.find(frame, stays, pass, eval);
        if !found {
            self.spring = None;
        }
        self.located = self.natural.is_some() && (found || stays);
        let Some(natural) = self.natural.filter(|_| self.located) else {
            self.drawn.shown = false;
            self.recoil = None;
            self.strand = None;
            return pass == Pass::Redraw
                || self.natural.is_none()
                || self.on_lost != AnchorLost::Remove
                || matches!(self.kind, Kind::Skeleton(_));
        };
        let at = match grip {
            Some(Grip::At(at)) => at,
            Some(Grip::Pull {
                pinch,
                rest,
                compliance,
            }) => {
                let moved = sub(sub(pinch, self.source()), rest);
                add(
                    add(natural, self.recoil(true, eval)),
                    times(moved, compliance),
                )
            }
            None => add(natural, self.recoil(false, eval)),
        };
        self.drawn.at = place(at).unwrap_or(natural);

        let shown = frame.is_none_or(|frame| frame.shown)
            && eval.signals.bool(self.visible, eval.world)
            && !(matches!(self.kind, Kind::Skeleton(_)) && eval.world.mode == "sleep");
        self.drawn.shown = shown;
        if shown {
            // What is hidden is not evaluated: a level meter nobody sees must not keep the
            // display awake.
            self.look(frame, eval, measure);
            self.drawn.shown = self.drawn.scale > 0.0
                && match self.kind {
                    Kind::Text => {
                        self.text.has_background()
                            || (self.color.now()[3] > 0.0 && !self.text.text.trim().is_empty())
                    }
                    Kind::Rect | Kind::Ellipse => self.fill()[3] > 0.0 || self.border()[3] > 0.0,
                    Kind::Line | Kind::Polyline => self.border()[3] > 0.0,
                    Kind::String | Kind::Stroke => self.color.now()[3] > 0.0,
                    Kind::Image => self
                        .image
                        .as_ref()
                        .is_some_and(|i| i.width > 0 && i.height > 0),
                    Kind::Skeleton(_) | Kind::Group => true,
                };
        }
        self.shape(natural, eval);
        true
    }

    /// Finds the item's natural place and its absolute points. False if they do not exist now.
    fn find(&mut self, frame: Option<&Frame>, stays: bool, pass: Pass, eval: &mut Eval) -> bool {
        let offset = [self.offset[0].eval(eval), self.offset[1].eval(eval)];
        match self.kind {
            Kind::Skeleton(role) => self.find_hand(role, eval),
            Kind::String => {
                let ends = self.ends.each_mut().map(|end| {
                    let now = end.eval(eval);
                    // One end may be held in place while the other still moves.
                    now.or(end.now().filter(|_| stays)).map(|p| add(p, offset))
                });
                let [Some(a), Some(b)] = ends else {
                    return false;
                };
                self.raw.clear();
                self.raw.extend([a, b]);
                self.natural = place(times(add(a, b), 0.5));
                true
            }
            Kind::Stroke => self.find_pen(offset, pass, eval),
            _ => {
                let Some(points) = self.find_vertices(eval) else {
                    return false;
                };
                let natural = match (frame, self.anchor.point()) {
                    (Some(frame), _) => {
                        let Inherited {
                            rotation, scale, ..
                        } = frame.inherited;
                        add(frame.at, turned(times(offset, scale), rotation))
                    }
                    (None, Some(_)) => {
                        let Some(anchor) = self.anchor.eval(eval) else {
                            return false;
                        };
                        self.chase(add(anchor, offset), eval)
                    }
                    (None, None) if points.is_some() => {
                        for p in &mut self.scratch {
                            *p = add(*p, offset);
                        }
                        add(points.map_or([0.0; 2], Area::center), offset)
                    }
                    // Without any place given: the middle of the screen, where it is noticed.
                    (None, None) => {
                        let output = eval.world.output(None);
                        let middle = output.map(|o| Area::from_rect(o.rect).center());
                        add(middle.unwrap_or_default(), offset)
                    }
                };
                std::mem::swap(&mut self.raw, &mut self.scratch);
                self.natural = place(natural).or(self.natural);
                self.natural.is_some()
            }
        }
    }

    fn find_hand(&mut self, role: Role, eval: &Eval) -> bool {
        let Some(hand) = eval.world.hand(role) else {
            return false;
        };
        self.raw.clear();
        self.raw.extend_from_slice(&hand.joints);
        self.natural = place(hand.palm);
        self.drawn.coasting = hand.quality != handos_model::Quality::Tracked;
        self.natural.is_some() && self.raw.iter().all(|p| place(*p).is_some())
    }

    /// A pen on a hand is sampled where the camera saw it. Between two tracking frames the hands
    /// are predicted, and a prediction taken back would leave a zigzag; [`Item::pen_tip`] shows
    /// it instead.
    fn find_pen(&mut self, offset: P2, pass: Pass, eval: &mut Eval) -> bool {
        self.raw.clear();
        let mut found = true;
        if !self.pen.finished() {
            let tip = self.ends[0].eval(eval).map(|p| add(p, offset));
            let on_hand = self.ends[0]
                .point()
                .is_some_and(|point| point.hands() != [false; 2]);
            match tip {
                Some(tip) if pass == Pass::Track || !on_hand => {
                    self.pen.follow(tip, self.smoothing);
                }
                Some(tip) => self.raw.push(tip),
                None => {
                    self.pen.lift();
                    found = self.ends[0].point().is_none();
                }
            }
        }
        if let Some(area) = self.pen.area() {
            self.natural = place(area.center());
        }
        found && self.natural.is_some()
    }

    /// Where the pen is on this redraw, ahead of the last sample.
    pub fn pen_tip(&self) -> Option<P2> {
        self.raw
            .first()
            .copied()
            .filter(|_| self.kind == Kind::Stroke)
    }

    /// Evaluates the absolute vertices into `scratch`. `None` if one does not exist, and
    /// `Some(None)` if there are none.
    fn find_vertices(&mut self, eval: &mut Eval) -> Option<Option<Area>> {
        self.scratch.clear();
        for vertex in &self.vertices {
            if let Vertex::At(point) = vertex {
                self.scratch.push(eval.point(point)?);
            }
        }
        Some(Area::around(self.scratch.iter().copied()))
    }

    /// The place of a sprung item on its way to `target`.
    fn chase(&mut self, target: P2, eval: &mut Eval) -> P2 {
        let Follow::Spring { stiffness, damping } = self.follow else {
            return target;
        };
        let key = *self.spring.get_or_insert_with(spring_key);
        // Within these the 120 Hz steps cannot run away, and it always comes to rest.
        let stiffness = within(stiffness, 1.0, 10_000.0);
        let damping = within(damping, 1.0, 120.0);
        eval.signals
            .spring(key, target, stiffness, damping, eval.now_us)
    }

    /// What is left of the way back. The strand goes with it, unless a hand pulls on it again.
    fn recoil(&mut self, held: bool, eval: &mut Eval) -> P2 {
        let Some(recoil) = &mut self.recoil else {
            return [0.0; 2];
        };
        let dt = seconds(recoil.at_us, eval.now_us).min(0.25);
        if dt > 0.0 {
            spring_step(
                &mut recoil.by,
                &mut recoil.velocity,
                [0.0; 2],
                Follow::DEFAULT_STIFFNESS * 1.6,
                Follow::DEFAULT_DAMPING,
                dt,
            );
            recoil.at_us = eval.now_us;
        }
        let left = length(recoil.by);
        if left < BACK && length(recoil.velocity) < 5.0 {
            self.recoil = None;
            if !held {
                self.strand = None;
            }
            return [0.0; 2];
        }
        eval.busy = true;
        let (by, share) = (recoil.by, left / recoil.from.max(1.0));
        if let Some(strand) = self.strand.as_mut().filter(|_| !held) {
            strand.stretch = strand.stretch.min(share);
        }
        by
    }

    /// Evaluates everything but the place.
    fn look(&mut self, frame: Option<&Frame>, eval: &mut Eval, measure: &mut dyn Measure) {
        if let Some(frame) = frame {
            self.inherited = frame.inherited;
        }
        let z = self.z.eval(eval) + frame.map_or(0.0, |frame| frame.z);
        let fade = self.fade.map_or(1.0, |(start, span)| {
            eval.busy = true;
            1.0 - (seconds(start, eval.now_us) / span.max(1e-3)).min(1.0)
        });
        self.drawn.z = z;
        self.drawn.rotation = (self.rotation.eval(eval) + self.inherited.rotation) % 1e4;
        self.drawn.scale = within(self.scale.eval(eval) * self.inherited.scale, 0.0, MAX_SCALE);
        self.drawn.opacity =
            within(self.opacity.eval(eval), 0.0, 1.0) * self.inherited.opacity * fade;
        self.color.eval(eval);
        for value in [
            &mut self.glow,
            &mut self.width,
            &mut self.radius,
            &mut self.border_width,
            &mut self.sweep,
        ] {
            value.eval(eval);
        }
        for color in [&mut self.fill, &mut self.border].into_iter().flatten() {
            color.eval(eval);
        }
        for side in self.extent.iter_mut().flatten() {
            side.eval(eval);
        }
        if self.kind == Kind::Text {
            self.text.lay_out(eval, measure);
        }
    }

    /// Puts together the drawn outline from the place, the turn and the sizes.
    fn shape(&mut self, natural: P2, eval: &mut Eval) {
        let Drawn {
            at,
            rotation,
            scale,
            ..
        } = self.drawn;
        let moved = sub(at, natural);
        let half_line = self.line_width() / 2.0;
        match self.kind {
            Kind::Group => {
                self.drawn.size = [0.0; 2];
                self.drawn.area = Area([at[0], at[1], at[0], at[1]]);
            }
            Kind::Text | Kind::Image | Kind::Rect | Kind::Ellipse => {
                self.drawn.size = self.natural_extent().map(|v| side(v * scale));
                self.drawn.area = box_area(at, self.drawn.size, rotation);
            }
            Kind::Line | Kind::Polyline => {
                let mut absolute = self.raw.iter();
                self.drawn.points.clear();
                self.drawn
                    .points
                    .extend(self.vertices.iter().filter_map(|vertex| {
                        let p = match vertex {
                            Vertex::At(_) => add(*absolute.next()?, moved),
                            Vertex::Offset(by) => add(at, turned(times(*by, scale), rotation)),
                        };
                        place(p)
                    }));
                self.outline_area(half_line);
            }
            Kind::String => {
                self.drawn.points.clear();
                let ends = self.raw.iter().map(|p| add(*p, moved));
                self.drawn.points.extend(ends);
                let length = self.length();
                self.vibration.advance(length, eval.now_us);
                eval.busy |= self.vibration.moving() && self.drawn.shown;
                self.outline_area(half_line + self.vibration.swing());
            }
            Kind::Skeleton(_) => {
                self.drawn.points.clear();
                self.drawn.points.extend_from_slice(&self.raw);
                let joints = self.joints.map_or(0.0, |(_, radius)| radius);
                self.outline_area(half_line.max(within(joints, 0.0, MAX_LINE)));
            }
            Kind::Stroke => {
                self.pen.shift(moved);
                self.natural = Some(at);
                let size = self.pen.area().map_or([0.0; 2], |area| {
                    let [_, _, w, h] = area.rect();
                    [side(w * scale), side(h * scale)]
                });
                self.drawn.size = size;
                self.drawn.area = box_area(at, size, rotation).grown(half_line);
            }
        }
    }

    fn outline_area(&mut self, by: f32) {
        let at = self.drawn.at;
        self.drawn.area = Area::around(self.drawn.points.iter().copied())
            .unwrap_or(Area([at[0], at[1], at[0], at[1]]))
            .grown(by);
    }

    /// Sets a string vibrating.
    pub fn pluck(&mut self, at: f32, strength: f32, now_us: u64) {
        if self.kind == Kind::String {
            // One that was only just created has no length yet; its swing is limited later.
            let length = self.natural.map_or(500.0, |_| self.length());
            self.vibration.pluck(at, strength, length, now_us);
        }
    }

    /// The length of a string.
    pub fn length(&self) -> f32 {
        match self.drawn.points[..] {
            [a, b] => distance(a, b),
            _ => 0.0,
        }
    }

    /// The width of the lines it is made of, as drawn.
    pub fn line_width(&self) -> f32 {
        let width = match self.kind {
            Kind::String | Kind::Stroke | Kind::Skeleton(_) => &self.width,
            _ => &self.border_width,
        };
        within(width.now() * self.drawn.scale, 0.0, MAX_LINE)
    }

    pub fn halo(&self) -> f32 {
        within(self.glow.now() * self.drawn.scale, 0.0, MAX_LINE)
    }

    /// A box's size before scaling.
    fn natural_extent(&self) -> P2 {
        let given = self
            .extent
            .as_ref()
            .map(|pair| [side(pair[0].now()), side(pair[1].now())]);
        match self.kind {
            Kind::Text => self.text.padded(),
            Kind::Image => {
                let Some(image) = &self.image else {
                    return [0.0; 2];
                };
                let own = [image.width, image.height].map(|side| side as f32 / image.scale);
                match (given, self.fit) {
                    (Some(given), Fit::Contain) if own[0] > 0.0 && own[1] > 0.0 => {
                        let k = (given[0] / own[0]).min(given[1] / own[1]);
                        times(own, k)
                    }
                    (Some(given), _) => given,
                    (None, _) => own,
                }
            }
            _ => given.unwrap_or([100.0; 2]),
        }
    }

    /// Pixels from `p` to what can be hit; 0 inside.
    pub fn distance(&self, p: P2) -> f32 {
        let Drawn {
            at,
            rotation,
            scale,
            size,
            ..
        } = self.drawn;
        match self.hit {
            Hit::None => f32::INFINITY,
            Hit::Radius(radius) => (distance(p, at) - within(radius, 0.0, MAX_SIDE)).max(0.0),
            Hit::Bounds => match self.kind {
                Kind::Text | Kind::Image | Kind::Rect => to_box(p, at, size, rotation),
                Kind::Ellipse => to_ellipse(p, at, size, rotation),
                Kind::Group => {
                    let [_, _, w, h] = self.drawn.area.rect();
                    to_box(p, self.drawn.area.center(), [w, h], 0.0)
                }
                Kind::Line | Kind::Polyline | Kind::String => to_path(p, &self.drawn.points),
                Kind::Stroke if scale > 1e-3 => {
                    // The samples are neither turned nor scaled, so the pinch is turned back.
                    let local = add(at, times(turned(sub(p, at), -rotation), 1.0 / scale));
                    to_path(local, self.pen.samples()) * scale
                }
                Kind::Stroke | Kind::Skeleton(_) => f32::INFINITY,
            },
        }
    }

    pub fn view(&self, held: Option<Role>) -> ItemView {
        ItemView {
            at: self.drawn.at,
            bounds: self.drawn.area.rect(),
            visible: self.drawn.shown && self.drawn.opacity > 0.0,
            held,
            path: (self.kind == Kind::Stroke).then(|| self.pen.samples().clone()),
        }
    }

    /// What the children of this group follow.
    pub fn frame(&self) -> Frame {
        let fade_free = within(self.opacity.now(), 0.0, 1.0) * self.inherited.opacity;
        Frame {
            at: self.drawn.at,
            z: self.drawn.z,
            shown: self.drawn.shown,
            inherited: Inherited {
                rotation: self.drawn.rotation,
                scale: self.drawn.scale,
                // The children fade by themselves when the group is removed.
                opacity: fade_free,
            },
        }
    }

    /// Lets go of whatever it was anchored to: it stays where it is now, and nothing but a
    /// script or a hand moves it again.
    pub fn pin(&mut self) {
        let Some(natural) = self.natural else {
            // It was never anywhere yet.
            self.parent = None;
            return;
        };
        let at = self.drawn.at;
        let moved = sub(at, natural);
        if self.parent.take().is_some() {
            // Its offset was measured from the group's centre.
            self.offset = [NumValue::new(0.0), NumValue::new(0.0)];
        }
        self.offset.iter_mut().for_each(NumValue::freeze);
        let offset = [self.offset[0].now(), self.offset[1].now()];
        // Vertices of a line without an anchor and the ends of a string carry the offset.
        let has_place = self.anchor.point().is_some() || !self.has_absolute_vertices();
        let carried = |p: P2, offset: P2| Point::fixed(sub(add(p, moved), offset));
        if self.kind == Kind::String {
            for (end, p) in self.ends.iter_mut().zip(&self.raw) {
                end.set(carried(*p, offset));
            }
        }
        let mut absolute = self.raw.iter();
        for vertex in &mut self.vertices {
            if let Vertex::At(point) = vertex
                && let Some(p) = absolute.next()
            {
                *point = carried(*p, if has_place { [0.0; 2] } else { offset });
            }
        }
        if has_place {
            self.anchor.set(Point::fixed(sub(at, offset)));
        }
        if self.kind == Kind::Stroke {
            self.pen.finish();
        }
        self.natural = Some(at);
        for p in &mut self.raw {
            *p = add(*p, moved);
        }
        self.spring = None;
        self.recoil = None;
        self.strand = None;
    }

    fn has_absolute_vertices(&self) -> bool {
        self.vertices.iter().any(|v| matches!(v, Vertex::At(_)))
    }

    /// Let go while still tethered: it swings back to where it belongs.
    pub fn spring_back(&mut self, now_us: u64) {
        let by = sub(self.drawn.at, self.natural.unwrap_or(self.drawn.at));
        self.recoil = Some(Recoil {
            by,
            velocity: [0.0; 2],
            from: length(by),
            at_us: now_us,
        });
    }
}

fn no_color() -> ColorValue {
    ColorValue::new(None)
}

fn no_extent() -> [NumValue; 2] {
    [NumValue::new(100.0), NumValue::new(100.0)]
}

fn set_pair(pair: &mut [NumValue; 2], [x, y]: [Num; 2]) {
    pair[0].set(x);
    pair[1].set(y);
}
