//! `h.gesture`, `h.on` and `h.mode`.

use handos_hands::features::{Finger, Pose};
use handos_model::{
    ApiError, Command, Point, Trigger,
    command::{ANY_MODE, DEFAULT_MODE, ModeSpec},
    signal::Cell,
    trigger::{
        DOUBLE_TAP_GAP_S, Direction, HandSel, Hold, Listen, Node, Primitive, ResourceSel,
        SEQ_WITHIN_S, Scope, TAP_S,
    },
};
use mlua::{Function, Value};

use super::{Args, Call, Outcome, Raw};
use crate::{
    ctx::Stage,
    opts::Opts,
    sched::{Binding, Callback, ModeHooks, Recogniser},
    values::{self, TriggerRef},
};

/// The distance at which two points touch, in hand units.
const NEAR_HU: f32 = 0.35;
/// How fast a fingertip crosses a line on purpose, in hand units per second.
const CROSS_HU_S: f32 = 1.5;

const FINGERS: [(&str, Finger); 5] = [
    ("thumb", Finger::Thumb),
    ("index", Finger::Index),
    ("middle", Finger::Middle),
    ("ring", Finger::Ring),
    ("pinky", Finger::Pinky),
];

pub(super) fn register(raw: &Raw) -> mlua::Result<()> {
    raw.add("pinch", "h.gesture.pinch", |_, a| {
        let o = a.opts(0)?;
        let primitive = Primitive::Pinch {
            hand: hand(&o)?,
            finger: o.choice("finger", &FINGERS)?.unwrap_or(Finger::Index),
        };
        tuned(&o, primitive)
    })?;
    raw.add("near", "h.gesture.near", |_, a| {
        let o = a.opts(0)?;
        let primitive = Primitive::Near {
            a: o.require("a", o.point("a")?)?,
            b: o.require("b", o.point("b")?)?,
            within: o.positive("within")?.unwrap_or(NEAR_HU),
        };
        exact(&o, primitive)
    })?;
    raw.add("pose", "h.gesture.pose", |_, a| {
        let o = a.opts(0)?;
        let poses = Pose::NAMED.map(|pose| (pose.name(), pose));
        let primitive = Primitive::Pose {
            hand: hand(&o)?,
            is: o.require("is", o.choice("is", &poses)?)?,
        };
        tuned(&o, primitive)
    })?;
    raw.add("facing", "h.gesture.facing", |_, a| {
        let o = a.opts(0)?;
        let primitive = Primitive::Facing {
            hand: hand(&o)?,
            palm: o
                .choice("side", &[("palm", true), ("back", false)])?
                .unwrap_or(true),
        };
        tuned(&o, primitive)
    })?;
    raw.add("extended", "h.gesture.extended", |_, a| {
        let o = a.opts(0)?;
        let primitive = Primitive::Extended {
            hand: hand(&o)?,
            fingers: o.require("fingers", fingers(&o, "fingers")?)?,
            others_curled: o
                .choice("others", &[("curled", true), ("any", false)])?
                .unwrap_or(false),
        };
        tuned(&o, primitive)
    })?;
    raw.add("motion", "h.gesture.motion", |_, a| {
        let o = a.opts(0)?;
        let shake = o.choice("kind", &[("shake", true), ("swipe", false)])?;
        let (hand, axis) = (hand(&o)?, o.choice("axis", &[("x", 0), ("y", 1)])?);
        let direction = [
            Direction::Left,
            Direction::Right,
            Direction::Up,
            Direction::Down,
        ]
        .map(|direction| (direction.name(), direction));
        let direction = o.choice("direction", &direction)?;
        let primitive = match (o.require("kind", shake)?, axis, direction) {
            (true, axis, None) => Primitive::Shake { hand, axis },
            (true, ..) => return Err(ApiError::invalid("a shake has no `direction`").into()),
            (false, None, direction) => Primitive::Swipe { hand, direction },
            (false, ..) => {
                return Err(ApiError::invalid("a swipe takes a `direction`, not an `axis`").into());
            }
        };
        exact(&o, primitive)
    })?;
    raw.add("cross", "h.gesture.cross", |c, a| {
        let o = a.opts(0)?;
        let [from, to] = line(c, &o)?;
        let primitive = Primitive::Cross {
            hand: hand(&o)?,
            fingers: fingers(&o, "fingers")?.unwrap_or([false, true, false, false, false]),
            a: from,
            b: to,
            min_speed: o.positive("min_speed")?.unwrap_or(CROSS_HU_S),
        };
        exact(&o, primitive)
    })?;
    raw.add("inside", "h.gesture.inside", |_, a| {
        let o = a.opts(0)?;
        let region = o.region("region")?;
        let primitive = Primitive::Inside {
            point: o.require("point", o.point("point")?)?,
            region: o.require("region", region)?,
        };
        exact(&o, primitive)
    })?;
    raw.add("present", "h.gesture.present", |_, a| {
        let o = a.opts(0)?;
        let primitive = Primitive::Present { hand: hand(&o)? };
        exact(&o, primitive)
    })?;
    raw.add("custom", "h.gesture.custom", |c, a| {
        let (name, f) = (a.string(0, "name")?, a.function(1, "fn")?);
        let o = a.opts(2)?;
        let score = Cell::default();
        c.ctx.sched.borrow_mut().recognisers.push(Recogniser {
            name: name.clone(),
            f,
            package: c.package,
            score: score.clone(),
            slow: 0,
            disabled: false,
        });
        tuned(&o, Primitive::Custom { name, score })
    })?;
    raw.add("learned", "h.gesture.learned", |_, _| {
        Err::<(), _>(
            ApiError::unsupported(
                "learned poses are not part of this version of handOs; combine h.gesture.pose, \
                 .extended and .facing instead",
            )
            .into(),
        )
    })?;

    raw.add("all", "h.gesture.all", |_, a| {
        combined(triggers(a, 0)?, Node::All)
    })?;
    raw.add("any", "h.gesture.any", |_, a| {
        combined(triggers(a, 0)?, Node::Any)
    })?;
    raw.add("none", "h.gesture.none", |_, a| {
        combined(triggers(a, 0)?, Node::None)
    })?;
    raw.add("seq", "h.gesture.seq", |_, a| {
        let Ok([first, then]) = <[Trigger; 2]>::try_from(triggers(a, 0)?) else {
            return Err(ApiError::invalid("h.gesture.seq takes two triggers, { a, b }").into());
        };
        let within = a.maybe(1, "within", "a number of seconds", values::seconds)?;
        combined(vec![first, then], |mut pair| {
            let then = Box::new(pair.remove(1));
            Node::Seq {
                first: Box::new(pair.remove(0)),
                then,
                within: within.unwrap_or(SEQ_WITHIN_S),
            }
        })
    })?;

    raw.add("hold", "trigger:hold", |_, a| {
        let mut trigger = lasting(a)?;
        let seconds = a.seconds(1, "seconds")?;
        let o = a.opts(2)?;
        let hold = Hold {
            seconds,
            or_move: o.positive("or_move")?,
            still: o.positive("still")?,
            ring: o.bool("ring")?.unwrap_or(true),
        };
        o.finish()?;
        if hold.or_move.is_some() && hold.still.is_some() {
            return Err(ApiError::invalid("`or_move` does not go with `still`").into());
        }
        trigger.hold = Some(hold);
        Ok(TriggerRef(trigger))
    })?;
    raw.add("tap", "trigger:tap", |_, a| {
        let mut trigger = untimed(a)?;
        trigger.tap = Some(number_or_option(a, "max", TAP_S)?);
        Ok(TriggerRef(trigger))
    })?;
    raw.add("double_tap", "trigger:double_tap", |_, a| {
        let mut trigger = untimed(a)?;
        trigger.double_tap = Some(number_or_option(a, "gap", DOUBLE_TAP_GAP_S)?);
        Ok(TriggerRef(trigger))
    })?;
    raw.add("cooldown", "trigger:cooldown", |_, a| {
        let mut trigger = a.trigger(0, "trigger")?;
        trigger.cooldown = Some(a.seconds(1, "seconds")?);
        Ok(TriggerRef(trigger))
    })?;
    raw.add("priority", "trigger:priority", |_, a| {
        let mut trigger = a.trigger(0, "trigger")?;
        trigger.priority = a.number(1, "priority")? as i32;
        Ok(TriggerRef(trigger))
    })?;
    raw.add("claims", "trigger:claims", |_, a| {
        let mut trigger = a.trigger(0, "trigger")?;
        trigger.claims = Some(resources(a, 1)?);
        Ok(TriggerRef(trigger))
    })?;

    raw.add("on", "h.on", on)?;
    raw.add("drop", "handle:remove", |c, a| {
        c.ctx.forget(a.id(0)?);
        Ok(())
    })?;

    raw.add("mode_define", "h.mode.define", define)?;
    raw.add("mode_set", "h.mode.set", |c, a| {
        c.running()?;
        let name = a.string(0, "name")?;
        c.ctx.require_mode(&name)?;
        c.ctx.send(Command::SetMode(name));
        Ok(())
    })?;
    raw.add("mode_push", "h.mode.push", |c, a| {
        c.running()?;
        let name = a.string(0, "name")?;
        c.ctx.require_mode(&name)?;
        let id = c.ctx.next_id();
        c.ctx.send(Command::PushMode {
            id,
            owner: c.ctx.owner(),
            name,
        });
        Ok(id.0 as f64)
    })?;
    raw.add("mode_current", "h.mode.current", |c, _| {
        Ok(c.ctx.mode.borrow().clone())
    })?;
    raw.add("mode_sleep", "h.mode.sleep", |c, _| {
        c.running()?;
        c.ctx.send(Command::Sleep);
        Ok(())
    })?;
    raw.add("mode_wake", "h.mode.wake", |c, _| {
        c.running()?;
        c.ctx.send(Command::Wake);
        Ok(())
    })
}

fn hand(o: &Opts) -> Result<HandSel, ApiError> {
    Ok(o.hand("hand")?.unwrap_or(HandSel::Any))
}

/// A trigger whose score rises and falls, so its thresholds may be moved.
fn tuned(o: &Opts, primitive: Primitive) -> Outcome<TriggerRef> {
    let [enter, exit] = primitive.limits();
    let enter = o.positive("enter")?.unwrap_or(enter);
    let exit = o.positive("exit")?.unwrap_or(exit.min(enter));
    o.finish()?;
    if exit > enter {
        return Err(ApiError::invalid(format!(
            "`exit` ({exit}) must not be above `enter` ({enter}), or the gesture would flicker"
        ))
        .into());
    }
    Ok(TriggerRef(Trigger::new(Node::Prim {
        primitive,
        enter,
        exit,
    })))
}

fn exact(o: &Opts, primitive: Primitive) -> Outcome<TriggerRef> {
    o.finish()?;
    Ok(TriggerRef(Trigger::primitive(primitive)))
}

/// Which fingers a list names, thumb first.
fn fingers(o: &Opts, name: &'static str) -> Result<Option<[bool; 5]>, ApiError> {
    o.read(
        name,
        "a list of fingers such as { \"index\", \"middle\" }",
        |value| {
            let mut named = [false; 5];
            for finger in values::strings(value)? {
                named[Finger::parse(&finger)? as usize] = true;
            }
            named.contains(&true).then_some(named)
        },
    )
}

/// The two ends of the line a finger has to cross.
fn line(c: &Call, o: &Opts) -> Result<[Point; 2], ApiError> {
    let value = o.value("line");
    let ends = match values::item(&value) {
        Some(id) => c.ctx.items.borrow().get(&id).and_then(|i| i.ends.clone()),
        None => value.as_table().and_then(|list| {
            let end = |i: i32| values::point(&list.raw_get::<Value>(i).ok()?);
            Some([end(1)?, end(2)?])
        }),
    };
    ends.ok_or_else(|| o.wrong("line", "a string item or two Points, { a, b }", &value))
}

fn triggers(a: &Args, index: usize) -> Result<Vec<Trigger>, ApiError> {
    let list = a.read(index, "triggers", "a list of triggers", |value| {
        value
            .as_table()?
            .sequence_values::<Value>()
            .collect::<Result<Vec<_>, _>>()
            .ok()
    })?;
    if list.is_empty() {
        return Err(ApiError::invalid(format!(
            "{} needs at least one trigger",
            a.call
        )));
    }
    list.iter()
        .enumerate()
        .map(|(i, value)| {
            values::trigger(value).ok_or_else(|| {
                ApiError::invalid(format!(
                    "part {} of {} must be a trigger, got {}",
                    i + 1,
                    a.call,
                    values::describe(value)
                ))
            })
        })
        .collect()
}

fn combined(parts: Vec<Trigger>, node: impl FnOnce(Vec<Trigger>) -> Node) -> Outcome<TriggerRef> {
    // The engine walks the tree on every frame, once per hand.
    const MAX_PARTS: usize = 128;
    let trigger = Trigger::new(node(parts));
    if trigger.parts() > MAX_PARTS {
        return Err(ApiError::invalid(format!(
            "a trigger may be made of at most {MAX_PARTS} parts"
        ))
        .into());
    }
    Ok(TriggerRef(trigger))
}

/// A trigger that can last, so it can be held or tapped.
fn lasting(a: &Args) -> Result<Trigger, ApiError> {
    let trigger = a.trigger(0, "trigger")?;
    if fires(&trigger) {
        return Err(ApiError::invalid(format!(
            "{} needs a gesture that lasts; a swipe, a shake, a crossing or a tap happens in an \
             instant",
            a.call
        )));
    }
    Ok(trigger)
}

fn untimed(a: &Args) -> Result<Trigger, ApiError> {
    let trigger = lasting(a)?;
    if trigger.hold.is_some() {
        return Err(ApiError::invalid(format!(
            "{} cannot follow `:hold`; build both from the same trigger instead",
            a.call
        )));
    }
    Ok(trigger)
}

/// Fires once instead of lasting for a while.
pub(super) fn fires(trigger: &Trigger) -> bool {
    trigger.tap.is_some()
        || trigger.double_tap.is_some()
        || match &*trigger.node {
            Node::Prim { primitive, .. } => primitive.fires(),
            _ => false,
        }
}

/// `t:tap(0.3)`, `t:tap({ max = 0.3 })` or `t:tap()`.
fn number_or_option(a: &Args, name: &'static str, default: f32) -> Result<f32, ApiError> {
    if let Some(seconds) = values::seconds(&a.value(1)) {
        return Ok(seconds);
    }
    let o = a.opts(1)?;
    let seconds = o.positive(name)?.unwrap_or(default);
    o.finish()?;
    Ok(seconds)
}

/// Resource names, as a list or as separate arguments from `index` on.
pub(super) fn resources(a: &Args, index: usize) -> Result<Vec<ResourceSel>, ApiError> {
    let names = match a.value(index) {
        value @ Value::Table(_) => {
            values::strings(&value).ok_or_else(|| a.wrong("claims", "a list of names", &value))?
        }
        _ => (index..a.values.len())
            .map(|i| a.string(i, "resource"))
            .collect::<Result<_, _>>()?,
    };
    names
        .iter()
        .map(|name| {
            ResourceSel::parse(name).ok_or_else(|| {
                ApiError::invalid(format!(
                    "`{name}` is not a resource; they are hand:left, pinch:any:index, pointer \
                     and keyboard, with any hand or finger"
                ))
            })
        })
        .collect()
}

fn on(c: &Call, a: &Args) -> Outcome<f64> {
    let mut trigger = a.trigger(0, "trigger")?;
    let handler = a.value(1);
    let phases = match &handler {
        Value::Function(f) => [Some(f.clone()), None, None, None],
        Value::Table(_) => {
            let o = Opts::new("the handler table of h.on", &handler)?;
            let mut phases = [None, None, None, None];
            for (slot, name) in phases
                .iter_mut()
                .zip(["began", "changed", "ended", "cancelled"])
            {
                *slot = o.function(name)?;
            }
            if fires(&trigger) {
                phases[0] = o.function("fired")?.or(phases[0].take());
            }
            o.finish()?;
            phases
        }
        other => {
            return Err(a
                .wrong("handler", "a function or { began = …, ended = … }", other)
                .into());
        }
    };
    if phases.iter().all(Option::is_none) {
        return Err(ApiError::invalid("h.on was given no handler function").into());
    }
    let o = a.opts(2)?;
    let mode = mode_option(c, &o)?;
    if let Some(priority) = o.number("priority")? {
        trigger.priority = priority as i32;
    }
    o.finish()?;
    let id = c.ctx.next_id();
    let running = c.ctx.running.get();
    let binding = Binding {
        on: phases,
        process: running.process,
        package: running.package,
        mode: mode.clone(),
        place: c.ctx.caller(c.lua),
        trigger: trigger.clone(),
        active: [false; 3],
        changing: None,
        events: 0,
    };
    c.ctx.sched.borrow_mut().bindings.insert(id, binding);
    c.ctx.send(Command::Listen(Listen {
        id,
        owner: c.ctx.owner(),
        trigger,
        scope: Scope::Mode(mode),
    }));
    Ok(id.0 as f64)
}

/// The mode something is live in. While a script loads, the mode may still be defined further
/// down, so the name is checked at the end.
pub(super) fn mode_option(c: &Call, o: &Opts) -> Result<String, ApiError> {
    let mode = o.string("mode")?.unwrap_or_else(|| DEFAULT_MODE.to_owned());
    if c.ctx.stage.get() == Stage::Running {
        c.ctx.require_scope(&mode)?;
    }
    Ok(mode)
}

fn define(c: &Call, a: &Args) -> Outcome<()> {
    let name = a.string(0, "name")?;
    if name.is_empty() || name == ANY_MODE {
        return Err(ApiError::invalid(
            "a mode needs a name, and it cannot be `any`: that means every mode but `sleep`",
        )
        .into());
    }
    let o = a.opts(1)?;
    let running = c.ctx.running.get();
    let hook = |f: Option<Function>| {
        f.map(|f| Callback {
            f,
            process: None,
            package: running.package,
            binding: None,
        })
    };
    let hooks = ModeHooks {
        enter: hook(o.function("on_enter")?),
        exit: hook(o.function("on_exit")?),
    };
    let spec = ModeSpec {
        name: name.clone(),
        owner: c.ctx.owner_of(None),
        exclusive: o.bool("exclusive")?.unwrap_or(false),
        badge: o.string("badge")?,
    };
    o.finish()?;
    c.ctx.modes.borrow_mut().insert(name.clone());
    c.ctx.sched.borrow_mut().modes.insert(name, hooks);
    c.ctx.send(Command::DefineMode(spec));
    Ok(())
}
