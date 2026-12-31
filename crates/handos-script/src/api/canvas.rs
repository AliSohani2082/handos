//! `h.canvas` and `h.interact`: items, how they are grabbed and where they can be dropped.

use std::sync::Arc;

use handos_model::{
    ApiError, Command, Id, P2, Point, Role, Trigger,
    command::{Accepts, Detach, Feedback, GrabSpec, GrabWants, TargetSpec, Tether},
    item::{AnchorLost, Burst, Easing, Fit, Follow, Hit, ItemSpec, Kind, Prop, TextAlign, Vertex},
    trigger::{HandSel, Region},
};
use mlua::{IntoLua, Table, Value};

use super::{Args, Call, Outcome, Raw};
use crate::{
    ctx::{Content, Item},
    opts::Opts,
    sched::{Callback, GrabCallbacks, Ready, TargetCallbacks},
    values::{self, Picture, RegionRef},
};

const MAX_ITEMS: usize = 2_000;
const MAX_TEXT: usize = 4_096;
const MAX_VERTICES: usize = 4_096;

pub(super) fn register(raw: &Raw) -> mlua::Result<()> {
    raw.add("text", "h.canvas.text", |c, a| create(c, a, Kind::Text))?;
    raw.add("image", "h.canvas.image", |c, a| create(c, a, Kind::Image))?;
    raw.add("shape", "h.canvas.shape", |c, a| {
        let kinds = [
            ("rect", Kind::Rect),
            ("ellipse", Kind::Ellipse),
            ("line", Kind::Line),
            ("polyline", Kind::Polyline),
        ];
        let o = a.opts(0)?;
        let kind = o.require("kind", o.choice("kind", &kinds)?)?;
        create(c, a, kind)
    })?;
    raw.add("stroke", "h.canvas.stroke", |c, a| {
        create(c, a, Kind::Stroke)
    })?;
    raw.add("string", "h.canvas.string", |c, a| {
        create(c, a, Kind::String)
    })?;
    raw.add("group", "h.canvas.group", |c, a| create(c, a, Kind::Group))?;
    raw.add("skeleton", "h.canvas.skeleton", |c, a| {
        let role = a.role(0)?;
        skeleton(c, role)
    })?;
    raw.add("find", "h.canvas.find", |c, a| {
        let tag = tag(a)?;
        Ok(c.lua.create_sequence_from(tagged(c, &tag))?)
    })?;
    raw.add("each", "h.canvas.each", |c, a| {
        let tag = tag(a)?;
        let id = c.ctx.next_id();
        let running = c.ctx.running.get();
        let callback = Callback {
            f: a.function(1, "fn")?,
            process: running.process,
            package: running.package,
            binding: Some(id),
        };
        let now = tagged(c, &tag);
        let mut sched = c.ctx.sched.borrow_mut();
        for item in now {
            sched
                .ready
                .push_back(Ready::handler(callback.clone(), item));
        }
        sched.tagged.push((id, tag, callback));
        Ok(id.0 as f64)
    })?;

    raw.add("set", "item:set", |c, a| {
        let (id, _) = a.item(0)?;
        let Some((kind, anchored)) = known(c, id) else {
            return Ok(());
        };
        let o = a.opts(1)?;
        let props = props(c, &o, kind, anchored)?;
        o.finish()?;
        c.ctx.remember(id, &props);
        c.ctx.send(Command::Set { id, props });
        Ok(())
    })?;
    raw.add("animate", "item:animate", animate)?;
    raw.add("remove", "item:remove", |c, a| {
        let (id, _) = a.item(0)?;
        let fade = match values::seconds(&a.value(1)) {
            Some(fade) => fade,
            None => {
                let o = a.opts(1)?;
                let fade = o.positive("fade")?.unwrap_or(0.0);
                o.finish()?;
                fade
            }
        };
        if id < Id(1000) {
            return Err(ApiError::invalid(
                "a hand's skeleton cannot be removed; use :set({ visible = false })",
            )
            .into());
        }
        if known(c, id).is_some() {
            c.ctx.bury(id);
            c.ctx.send(Command::Remove { id, fade });
        }
        Ok(())
    })?;
    raw.add("bounds", "item:bounds", |c, a| {
        let (id, _) = a.item(0)?;
        let world = c.ctx.world.borrow();
        let Some(view) = world.items.get(&id) else {
            return Ok(Value::Nil);
        };
        let table = c.lua.create_table_with_capacity(0, 4)?;
        for (name, value) in ["x", "y", "width", "height"].into_iter().zip(view.bounds) {
            table.raw_set(name, value)?;
        }
        Ok(Value::Table(table))
    })?;
    raw.add("exists", "item:exists", |c, a| {
        Ok(known(c, a.item(0)?.0).is_some())
    })?;
    raw.add("content", "item:content", |c, a| {
        let (id, _) = a.item(0)?;
        let content = c
            .ctx
            .items
            .borrow()
            .get(&id)
            .and_then(|i| i.content.clone());
        Ok(match content {
            Some(Content::Text(text)) => Value::String(c.lua.create_string(text)?),
            Some(Content::Image(image)) => Picture(image).into_lua(c.lua)?,
            None => Value::Nil,
        })
    })?;
    raw.add("finish", "stroke:finish", |c, a| {
        let id = of_kind(c, a, Kind::Stroke)?;
        c.ctx.send(Command::Finish { id });
        Ok(())
    })?;
    raw.add("closed", "stroke:closed", |c, a| {
        let id = of_kind(c, a, Kind::Stroke)?;
        let tolerance = a
            .maybe(1, "tolerance", "a number of pixels", values::finite)?
            .unwrap_or(40.0);
        Ok(path(c, id).is_some_and(|path| closed(&path, tolerance)))
    })?;
    raw.add("region", "stroke:region", |c, a| {
        let id = of_kind(c, a, Kind::Stroke)?;
        Ok(path(c, id)
            .filter(|path| path.len() >= 3)
            .map(|path| RegionRef(Region::Polygon(path))))
    })?;
    raw.add("pluck", "string:pluck", |c, a| {
        let id = of_kind(c, a, Kind::String)?;
        let at = a.maybe(1, "at", "a number from 0 to 1", values::finite)?;
        let strength = a.maybe(2, "strength", "a number from 0 to 1", values::finite)?;
        c.ctx.send(Command::Pluck {
            id,
            at: at.unwrap_or(0.5).clamp(0.0, 1.0),
            strength: strength.unwrap_or(0.7).clamp(0.0, 1.0),
        });
        Ok(())
    })?;
    raw.add("burst", "h.canvas.burst", burst)?;
    raw.add("feedback", "h.canvas.feedback", |c, a| {
        let o = a.opts(0)?;
        let change = Feedback {
            pinch_dot: o.bool("pinch_dot")?,
            hold_ring: o.bool("hold_ring")?,
            hover: o.bool("hover")?,
            hands: o.bool("hands")?,
        };
        o.finish()?;
        c.ctx.send(Command::Feedback(change));
        Ok(())
    })?;

    raw.add("grab", "h.interact.grab", grab)?;
    raw.add("target", "h.interact.target", target)?;
    raw.add("held", "h.interact.held", |c, a| {
        let world = c.ctx.world.borrow();
        let held = world.held(a.role(0)?);
        let items = c.ctx.items.borrow();
        Ok(held
            .and_then(|id| items.get(&id))
            .filter(|item| item.package == c.package)
            .map(|item| item.handle.clone()))
    })
}

fn tag(a: &Args) -> Result<String, ApiError> {
    let o = a.opts(0)?;
    let tag = o.require("tag", o.string("tag")?)?;
    o.finish()?;
    Ok(tag)
}

/// The package's own items with a tag, oldest first.
fn tagged(c: &Call, tag: &str) -> Vec<Table> {
    let items = c.ctx.items.borrow();
    let mut found: Vec<_> = items
        .iter()
        .filter(|(_, item)| item.package == c.package && item.tags.iter().any(|t| t == tag))
        .map(|(id, item)| (*id, item.handle.clone()))
        .collect();
    found.sort_by_key(|(id, _)| *id);
    found.into_iter().map(|(_, handle)| handle).collect()
}

/// The kind of an item that still exists, and whether it was given a place.
fn known(c: &Call, id: Id) -> Option<(Kind, bool)> {
    let items = c.ctx.items.borrow();
    items.get(&id).map(|item| (item.kind, item.anchored))
}

/// The item a method was called on, if it is of the kind that has this method.
fn of_kind(c: &Call, a: &Args, kind: Kind) -> Result<Id, ApiError> {
    let (id, _) = a.item(0)?;
    match known(c, id) {
        Some((found, _)) if found != kind => Err(ApiError::invalid(format!(
            "{} is only for items made with h.canvas.{}",
            c.name,
            if kind == Kind::Stroke {
                "stroke"
            } else {
                "string"
            }
        ))),
        _ => Ok(id),
    }
}

fn path(c: &Call, id: Id) -> Option<Arc<Vec<P2>>> {
    c.ctx.world.borrow().items.get(&id)?.path.clone()
}

/// The end came back to within `tolerance` of the start, after having been further away.
fn closed(path: &[P2], tolerance: f32) -> bool {
    let (Some(first), Some(last)) = (path.first(), path.last()) else {
        return false;
    };
    let far = |p: &P2| (p[0] - first[0]).hypot(p[1] - first[1]);
    far(last) <= tolerance && path.iter().any(|p| far(p) > tolerance)
}

fn create(c: &Call, a: &Args, kind: Kind) -> Outcome<Table> {
    let o = a.opts(0)?;
    if matches!(
        kind,
        Kind::Rect | Kind::Ellipse | Kind::Line | Kind::Polyline
    ) {
        let _ = o.value("kind"); // read by `h.canvas.shape`
    }
    let anchored = !(o.value("at").is_nil() && o.value("offset").is_nil());
    let props = props(c, &o, kind, anchored)?;
    let data = o.value("data");
    o.finish()?;
    require(&o, kind, &props)?;
    if c.ctx.items.borrow().len() >= MAX_ITEMS {
        return Err(ApiError::invalid(format!(
            "the canvas is full: scripts may have {MAX_ITEMS} items at a time"
        ))
        .into());
    }
    let id = c.ctx.next_id();
    let handle = handle(c, id, kind, data)?;
    let owner = c.ctx.owner();
    c.ctx.items.borrow_mut().insert(
        id,
        Item {
            handle: handle.clone(),
            kind,
            owner,
            package: c.package,
            tags: Vec::new(),
            at: None,
            anchored,
            content: None,
            ends: None,
            parent: None,
            children: Vec::new(),
        },
    );
    c.ctx.remember(id, &props);
    c.ctx.send(Command::Create(ItemSpec {
        id,
        kind,
        owner,
        props,
    }));
    Ok(handle)
}

/// Fails when the option that makes an item of this kind is missing.
fn require(o: &Opts, kind: Kind, props: &[Prop]) -> Result<(), ApiError> {
    let has = |test: fn(&Prop) -> bool| props.iter().any(test);
    let missing = match kind {
        Kind::Text => (!has(|p| matches!(p, Prop::Text(_)))).then_some("text"),
        Kind::Image => (!has(|p| matches!(p, Prop::Image(_)))).then_some("image"),
        Kind::Line | Kind::Polyline => (!has(|p| matches!(p, Prop::Points(_)))).then_some("points"),
        Kind::Rect | Kind::Ellipse => (!has(|p| matches!(p, Prop::Extent(_)))).then_some("size"),
        Kind::Stroke => (!has(|p| matches!(p, Prop::From(_)))).then_some("from"),
        Kind::String if !has(|p| matches!(p, Prop::From(_))) => Some("from"),
        Kind::String => (!has(|p| matches!(p, Prop::To(_)))).then_some("to"),
        Kind::Group | Kind::Skeleton(_) => None,
    };
    let places_itself = matches!(
        kind,
        Kind::Line | Kind::Polyline | Kind::Stroke | Kind::String | Kind::Skeleton(_)
    );
    if let Some(name) = missing {
        return o.require(name, None::<()>);
    }
    if !places_itself && !has(|p| matches!(p, Prop::At(_) | Prop::Offset(_))) {
        return Err(ApiError::invalid(format!(
            "{} needs `at`, or only an `offset` if the item goes into a group",
            o.call()
        )));
    }
    Ok(())
}

/// The table a script holds: the id, the kind and a free `data` table.
fn handle(c: &Call, id: Id, kind: Kind, data: Value) -> Outcome<Table> {
    let table = c.lua.create_table_with_capacity(0, 3)?;
    table.raw_set("id", id.0 as f64)?;
    table.raw_set("kind", kind_name(kind))?;
    let data = match data {
        Value::Nil => c.lua.create_table()?.into_lua(c.lua)?,
        given => given,
    };
    table.raw_set("data", data)?;
    let packages = c.ctx.packages.borrow();
    let meta = packages.get(c.package).and_then(|p| p.parts.as_ref());
    table.set_metatable(meta.map(|parts| parts.item.clone()))?;
    Ok(table)
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Text => "text",
        Kind::Image => "image",
        Kind::Rect => "rect",
        Kind::Ellipse => "ellipse",
        Kind::Line => "line",
        Kind::Polyline => "polyline",
        Kind::Stroke => "stroke",
        Kind::Group => "group",
        Kind::Skeleton(_) => "skeleton",
        Kind::String => "string",
    }
}

fn skeleton(c: &Call, role: Role) -> Outcome<Table> {
    let id = Id::skeleton(role);
    if let Some(item) = c.ctx.items.borrow().get(&id) {
        return Ok(item.handle.clone());
    }
    let kind = Kind::Skeleton(role);
    let handle = handle(c, id, kind, Value::Nil)?;
    c.ctx.items.borrow_mut().insert(
        id,
        Item {
            handle: handle.clone(),
            kind,
            owner: handos_model::Owner::Host,
            package: c.package,
            tags: Vec::new(),
            at: None,
            anchored: false,
            content: None,
            ends: None,
            parent: None,
            children: Vec::new(),
        },
    );
    Ok(handle)
}

/// Reads every property an item of this kind understands.
fn props(c: &Call, o: &Opts, kind: Kind, anchored: bool) -> Outcome<Vec<Prop>> {
    let mut props = Vec::new();
    let mut add = |prop: Option<Prop>| props.extend(prop);

    // The size of a shape comes first: `size` means something else for text.
    add(o.point("at")?.map(Prop::At));
    add(o.num_pair("offset")?.map(Prop::Offset));
    add(follow(o)?.map(Prop::Follow));
    add(o.num("rotation")?.map(Prop::Rotation));
    add(o.num("scale")?.map(Prop::Scale));
    add(o.num("opacity")?.map(Prop::Opacity));
    add(o.num("z")?.map(Prop::Z));
    add(o.boolean("visible")?.map(Prop::Visible));
    add(hit(o)?.map(Prop::Hit));
    add(tags(o)?.map(Prop::Tags));
    let lost = [
        ("hide", AnchorLost::Hide),
        ("hold", AnchorLost::Hold),
        ("remove", AnchorLost::Remove),
    ];
    add(o.choice("on_anchor_lost", &lost)?.map(Prop::OnAnchorLost));

    match kind {
        Kind::Text => {
            add(text(o)?.map(Prop::Text));
            add(o.string("font")?.map(|font| Prop::Font(Some(font))));
            add(o.num("size")?.map(Prop::Size));
            add(o.color("color")?.map(Prop::Color));
            add(o.color_or_none("background")?.map(Prop::Background));
            add(o.positive("padding")?.map(Prop::Padding));
            add(o.num("radius")?.map(Prop::Radius));
            add(o
                .positive("max_width")?
                .map(|width| Prop::MaxWidth(Some(width))));
            add(o
                .positive("width")?
                .map(|width| Prop::BoxWidth(Some(width))));
            let align = [
                ("left", TextAlign::Left),
                ("center", TextAlign::Center),
                ("right", TextAlign::Right),
            ];
            add(o.choice("align", &align)?.map(Prop::Align));
        }
        Kind::Image => {
            add(picture(c, o)?);
            add(o.size("size")?.map(Prop::Extent));
            add(o.num("radius")?.map(Prop::Radius));
            let fit = [
                ("contain", Fit::Contain),
                ("cover", Fit::Cover),
                ("fill", Fit::Fill),
            ];
            add(o.choice("fit", &fit)?.map(Prop::Fit));
        }
        Kind::Rect | Kind::Ellipse | Kind::Line | Kind::Polyline => {
            if matches!(kind, Kind::Rect | Kind::Ellipse) {
                add(o.size("size")?.map(Prop::Extent));
                add(o.color_or_none("fill")?.map(Prop::Fill));
            } else {
                add(vertices(o, anchored, kind == Kind::Line)?.map(Prop::Points));
            }
            if kind == Kind::Polyline {
                add(o.color_or_none("fill")?.map(Prop::Fill));
            }
            if kind == Kind::Rect {
                add(o.num("radius")?.map(Prop::Radius));
            }
            if kind == Kind::Ellipse {
                add(o.num("sweep")?.map(Prop::Sweep));
            }
            add(o.color_or_none("stroke")?.map(Prop::Stroke));
            add(o.num("stroke_width")?.map(Prop::StrokeWidth));
            add(o.num("glow")?.map(Prop::Glow));
        }
        Kind::Stroke => {
            add(o.point("from")?.map(Prop::From));
            add(o.num("width")?.map(Prop::Width));
            add(o.color("color")?.map(Prop::Color));
            add(o.num("glow")?.map(Prop::Glow));
            add(o
                .positive("smoothing")?
                .map(|s| Prop::Smoothing(s.min(1.0))));
        }
        Kind::String => {
            add(o.point("from")?.map(Prop::From));
            add(o.point("to")?.map(Prop::To));
            add(o.num("width")?.map(Prop::Width));
            add(o.color("color")?.map(Prop::Color));
            add(o.num("glow")?.map(Prop::Glow));
        }
        Kind::Group => add(children(o)?.map(Prop::Children)),
        Kind::Skeleton(_) => {
            add(o.color("color")?.map(Prop::Color));
            add(o.num("width")?.map(Prop::Width));
            add(o.num("glow")?.map(Prop::Glow));
            add(o.color_or_none("outline")?.map(Prop::Outline));
            add(joints(o)?.map(Prop::Joints));
        }
    }
    Ok(props)
}

fn follow(o: &Opts) -> Result<Option<Follow>, ApiError> {
    o.read(
        "follow",
        "\"rigid\" or { stiffness = 220, damping = 26 }",
        |value| match value {
            Value::String(name) => {
                (name.to_str().ok()?.as_ref() == "rigid").then_some(Follow::Rigid)
            }
            Value::Table(table) if values::only(table, &["stiffness", "damping"]) => {
                let part = |name: &str, default: f32| match table.raw_get::<Value>(name).ok()? {
                    Value::Nil => Some(default),
                    value => values::finite(&value).filter(|n| *n >= 0.0),
                };
                Some(Follow::Spring {
                    stiffness: part("stiffness", Follow::DEFAULT_STIFFNESS)?,
                    damping: part("damping", Follow::DEFAULT_DAMPING)?,
                })
            }
            _ => None,
        },
    )
}

fn hit(o: &Opts) -> Result<Option<Hit>, ApiError> {
    o.read(
        "hit",
        "a radius, \"bounds\" or false",
        |value| match value {
            Value::Boolean(false) => Some(Hit::None),
            Value::String(name) => {
                (name.to_str().ok()?.as_ref() == "bounds").then_some(Hit::Bounds)
            }
            value => values::seconds(value).map(Hit::Radius),
        },
    )
}

fn tags(o: &Opts) -> Result<Option<Vec<String>>, ApiError> {
    o.read("tags", "a list of names", values::strings)
}

fn text(o: &Opts) -> Result<Option<String>, ApiError> {
    let text = o.read("text", "a string", |value| match value {
        Value::String(text) => Some(text.to_str().ok()?.to_owned()),
        // A counter is often just that.
        Value::Integer(n) => Some(n.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })?;
    match &text {
        Some(text) if text.chars().count() > MAX_TEXT => Err(ApiError::invalid(format!(
            "one text item holds at most {MAX_TEXT} characters"
        ))),
        _ => Ok(text),
    }
}

fn picture(c: &Call, o: &Opts) -> Outcome<Option<Prop>> {
    let mut value = o.value("image");
    let source = o.value("source");
    if value.is_nil() {
        value = source;
    }
    let image = match &value {
        Value::Nil => return Ok(None),
        Value::String(path) => c.ctx.picture(c.package, &path.to_string_lossy())?,
        Value::UserData(data) => match data.borrow::<Picture>() {
            Ok(image) => image.0.clone(),
            Err(_) => return Err(o.wrong("image", PICTURE, &value).into()),
        },
        _ => return Err(o.wrong("image", PICTURE, &value).into()),
    };
    Ok(Some(Prop::Image(image)))
}

const PICTURE: &str = "a file such as \"assets/web.png\" or a screenshot";

/// With an anchor, `{ x, y }` is measured from it; without one it is a place on the screen.
fn vertices(o: &Opts, anchored: bool, line: bool) -> Result<Option<Vec<Vertex>>, ApiError> {
    let vertices = o.read("points", "a list of Points and { x, y } pairs", |value| {
        let list = value.as_table()?;
        let mut vertices = Vec::with_capacity(list.raw_len());
        for value in list.sequence_values::<Value>() {
            let value = value.ok()?;
            let offset = match &value {
                Value::Table(table) if anchored && values::item(&value).is_none() => {
                    values::pair(table)
                }
                _ => None,
            };
            vertices.push(match offset {
                Some(offset) => Vertex::Offset(offset),
                None => Vertex::At(values::point(&value)?),
            });
        }
        Some(vertices)
    })?;
    let Some(vertices) = vertices else {
        return Ok(None);
    };
    match vertices.len() {
        n if line && n != 2 => Err(ApiError::invalid("a line has two `points`")),
        0 | 1 => Err(ApiError::invalid("a polyline needs at least two `points`")),
        n if n > MAX_VERTICES => Err(ApiError::invalid(format!(
            "a polyline has at most {MAX_VERTICES} `points`"
        ))),
        _ => Ok(Some(vertices)),
    }
}

fn children(o: &Opts) -> Result<Option<Vec<Id>>, ApiError> {
    o.read("children", "a list of canvas items", |value| {
        value
            .as_table()?
            .sequence_values::<Value>()
            .map(|child| values::item(&child.ok()?))
            .collect()
    })
}

/// `false`, a colour, or `{ color = …, radius = … }`.
#[allow(clippy::type_complexity)]
fn joints(o: &Opts) -> Result<Option<Option<([f32; 4], f32)>>, ApiError> {
    const RADIUS: f32 = 4.0;
    o.read(
        "joints",
        "false, a colour, or { color = \"#…\", radius = 4 }",
        |value| {
            if let Value::Boolean(false) = value {
                return Some(None);
            }
            if let Some(color) = values::color(value) {
                return Some(Some((color, RADIUS)));
            }
            let table = value.as_table()?;
            if !values::only(table, &["color", "radius"]) {
                return None;
            }
            let color = values::color(&table.raw_get("color").ok()?)?;
            let radius = match table.raw_get::<Value>("radius").ok()? {
                Value::Nil => RADIUS,
                value => values::seconds(&value)?,
            };
            Some(Some((color, radius)))
        },
    )
}

const EASINGS: [(&str, Easing); 4] = [
    ("linear", Easing::Linear),
    ("in", Easing::In),
    ("out", Easing::Out),
    ("in_out", Easing::InOut),
];

/// `item:animate(props, duration, easing)`, or one table with these three names.
fn animate(c: &Call, a: &Args) -> Outcome<()> {
    let (id, _) = a.item(0)?;
    let Some((kind, anchored)) = known(c, id) else {
        return Ok(());
    };
    let o = a.opts(1)?;
    let (o, seconds, easing) = if a.given(2) {
        let easing = a.maybe(
            3,
            "easing",
            "\"linear\", \"in\", \"out\" or \"in_out\"",
            |v| Easing::parse(&v.as_string()?.to_str().ok()?),
        )?;
        (o, a.seconds(2, "duration")?, easing)
    } else {
        let seconds = o.require("duration", o.positive("duration")?)?;
        let easing = o.choice("easing", &EASINGS)?;
        let inner = Opts::new(c.name, &o.value("props"))?;
        o.finish()?;
        (inner, seconds, easing)
    };
    let props = props(c, &o, kind, anchored)?;
    o.finish()?;
    c.ctx.remember(id, &props);
    c.ctx.send(Command::Animate {
        id,
        props,
        seconds,
        easing: easing.unwrap_or_default(),
    });
    Ok(())
}

fn burst(c: &Call, a: &Args) -> Outcome<()> {
    let o = a.opts(0)?;
    let at = o.require("at", o.point("at")?)?;
    let burst = Burst {
        at: [0.0; 2],
        color: o.color("color")?.unwrap_or([1.0; 4]),
        count: o.positive("count")?.unwrap_or(24.0).min(300.0) as u16,
        speed: o.positive("speed")?.unwrap_or(260.0).min(10_000.0),
        life: o.positive("life")?.unwrap_or(0.8).min(10.0),
        size: o.positive("size")?.unwrap_or(4.0).min(200.0),
        gravity: o.number("gravity")?.unwrap_or(300.0),
    };
    o.finish()?;
    // Sparks at a finger that has just gone are not worth an error.
    if let Some(at) = c.ctx.locate(&at) {
        c.ctx.send(Command::Burst(Burst { at, ..burst }));
    }
    Ok(())
}

/// Callbacks run on behalf of whoever registered them.
fn callback(c: &Call, o: &Opts, name: &'static str, id: Id) -> Result<Option<Callback>, ApiError> {
    let running = c.ctx.running.get();
    Ok(o.function(name)?.map(|f| Callback {
        f,
        process: running.process,
        package: running.package,
        binding: Some(id),
    }))
}

fn grab(c: &Call, a: &Args) -> Outcome<f64> {
    let (item, _) = a.item(0)?;
    let o = a.opts(1)?;
    let id = c.ctx.next_id();
    let detach = o.read(
        "detach",
        "true, false or { distance = 1.0, speed = 8 }",
        |value| {
            let default = Detach {
                distance: 1.0,
                speed: 8.0,
            };
            match value {
                Value::Boolean(on) => Some(on.then_some(default)),
                Value::Table(table) if values::only(table, &["distance", "speed"]) => {
                    let part = |name: &str, default: f32| match table.raw_get::<Value>(name).ok()? {
                        Value::Nil => Some(default),
                        value => values::seconds(&value),
                    };
                    Some(Some(Detach {
                        distance: part("distance", default.distance)?,
                        speed: part("speed", default.speed)?,
                    }))
                }
                _ => None,
            }
        },
    )?;
    let tether = [
        ("slime", Tether::Slime),
        ("line", Tether::Line),
        ("none", Tether::None),
    ];
    let callbacks = GrabCallbacks {
        hover: callback(c, &o, "on_hover", id)?,
        grab: callback(c, &o, "on_grab", id)?,
        detach: callback(c, &o, "on_detach", id)?,
        drop: callback(c, &o, "on_drop", id)?,
        cancel: callback(c, &o, "on_cancel", id)?,
    };
    let by = o
        .trigger("by")?
        .unwrap_or_else(|| Trigger::pinch(HandSel::Any, handos_hands::features::Finger::Index));
    if super::gesture::fires(&by) {
        return Err(ApiError::invalid(
            "`by` must be a gesture that lasts while the item is held, such as a pinch",
        )
        .into());
    }
    let spec = GrabSpec {
        id,
        owner: c.ctx.owner(),
        item,
        by,
        hover_radius: o.positive("hover_radius")?.unwrap_or(0.6),
        grab_radius: o.positive("grab_radius")?.unwrap_or(0.4),
        detach: detach.flatten(),
        compliance: o.positive("compliance")?.unwrap_or(0.35).min(1.0),
        tether: o.choice("tether", &tether)?.unwrap_or_default(),
        grace: o.positive("grace")?.unwrap_or(0.3),
        wants: GrabWants {
            hover: callbacks.hover.is_some(),
            grab: callbacks.grab.is_some(),
            detach: callbacks.detach.is_some(),
            drop: callbacks.drop.is_some(),
            cancel: callbacks.cancel.is_some(),
        },
    };
    o.finish()?;
    if known(c, item).is_none() {
        return Err(ApiError::invalid("the item to grab has already been removed").into());
    }
    let process = c.ctx.running.get().process;
    c.ctx
        .sched
        .borrow_mut()
        .grabs
        .insert(id, (item, callbacks, process));
    c.ctx.send(Command::Grab(spec));
    Ok(id.0 as f64)
}

fn target(c: &Call, a: &Args) -> Outcome<f64> {
    let region = a.read(
        0,
        "region",
        "a canvas item, a Region, { x, y, width, height } or { center = p, radius = r }",
        values::region,
    )?;
    let o = a.opts(1)?;
    let id = c.ctx.next_id();
    let accepts = o.value("accepts");
    let mut callbacks = TargetCallbacks {
        accepts: None,
        enter: callback(c, &o, "on_enter", id)?,
        leave: callback(c, &o, "on_leave", id)?,
        drop: callback(c, &o, "on_drop", id)?,
    };
    let accepts = match &accepts {
        Value::Nil => Accepts::Everything,
        Value::Function(_) => {
            callbacks.accepts = callback(c, &o, "accepts", id)?;
            Accepts::Ask
        }
        value => Accepts::Tags(
            values::strings(value)
                .ok_or_else(|| o.wrong("accepts", "a list of tags or a function", value))?,
        ),
    };
    o.finish()?;
    let spec = TargetSpec {
        id,
        owner: c.ctx.owner(),
        region,
        accepts,
        wants_hover: callbacks.enter.is_some() || callbacks.leave.is_some(),
    };
    let process = c.ctx.running.get().process;
    c.ctx
        .sched
        .borrow_mut()
        .targets
        .insert(id, (callbacks, process, a.value(0)));
    c.ctx.send(Command::Target(spec));
    Ok(id.0 as f64)
}

/// The points a property ties an item to, for `h.canvas.find`, `g.cross` and `item:position`.
pub(crate) fn remember(item: &mut Item, props: &[Prop]) {
    for prop in props {
        match prop {
            Prop::At(at) => item.at = Some(at.clone()),
            Prop::Tags(tags) => item.tags.clone_from(tags),
            Prop::Text(text) => item.content = Some(Content::Text(text.clone())),
            Prop::Image(image) => item.content = Some(Content::Image(image.clone())),
            Prop::From(from) => match &mut item.ends {
                Some(ends) => ends[0] = from.clone(),
                None => item.ends = Some([from.clone(), from.clone()]),
            },
            Prop::To(to) => match &mut item.ends {
                Some(ends) => ends[1] = to.clone(),
                None => item.ends = Some([to.clone(), to.clone()]),
            },
            Prop::Points(points) if item.kind == Kind::Line => {
                let end = |i: usize| match points.get(i)? {
                    Vertex::At(point) => Some(point.clone()),
                    Vertex::Offset(by) => {
                        let at: &Point = item.at.as_ref()?;
                        Some(at.offset([by[0].into(), by[1].into()]))
                    }
                };
                item.ends = end(0).zip(end(1)).map(|(a, b)| [a, b]);
            }
            _ => {}
        }
    }
}
