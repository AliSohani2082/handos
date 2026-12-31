//! `h.hand`, `h.point` and `h.signal`: values that change by themselves.

use handos_hands::features::{Finger, pose_of};
use handos_model::{
    ApiError, Bool, Num, Point,
    item::Follow,
    signal::{MAX_COST, NumNode, PointNode},
};
use mlua::{IntoLua, Value};

use super::{Args, Outcome, Raw, position};
use crate::{
    ctx::Sample,
    sched::{Callback, Watch, Watched},
    values::{BoolRef, NumRef, PointRef, finite, item},
};

/// More than this many calls a second is animation, which belongs to the host.
const MAX_HZ: f32 = 60.0;

pub(super) fn register(raw: &Raw) -> mlua::Result<()> {
    raw.add("hand_point", "h.hand", |_, a| {
        let role = a.role(0)?;
        let joint = || a.read(2, "joint", "a landmark number", joint_number);
        let node = match a.string(1, "what")?.as_str() {
            "joint" => PointNode::Joint(role, joint()?),
            "align" => PointNode::Align(role, joint()?),
            "palm" => PointNode::Palm(role),
            "aim" => PointNode::Aim(role),
            _ => PointNode::Pinch(role, finger(a, 2)?),
        };
        Ok(PointRef(Point::new(node)))
    })?;
    raw.add("hand_number", "h.hand", |_, a| {
        let role = a.role(0)?;
        let node = match a.string(1, "what")?.as_str() {
            "facing" => NumNode::Facing(role),
            "roll" => NumNode::Roll(role),
            "quality" => NumNode::Quality(role),
            "extension" => NumNode::Extension(role, finger(a, 2)?),
            _ => NumNode::Pinch(role, finger(a, 2)?),
        };
        Ok(NumRef(Num::new(node)))
    })?;
    raw.add("hand_visible", "h.hand", |_, a| {
        Ok(BoolRef(Bool::Visible(a.role(0)?)))
    })?;
    raw.add("hand_pose", "hand:pose", |c, a| {
        let world = c.ctx.world.borrow();
        let pose = world.hand(a.role(0)?).and_then(|hand| {
            let extension = hand.extension?;
            Some(pose_of(&extension, hand.thumb_out))
        });
        Ok(match pose {
            Some((pose, score)) => (Some(pose.name()), Some(score)),
            None => (None, None),
        })
    })?;

    raw.add("point", "h.point", |_, a| {
        let at = match a.value(0) {
            Value::Table(table) => crate::values::pair(&table)
                .ok_or_else(|| a.wrong("x", "a number", &Value::Table(table)))?,
            _ => [a.number(0, "x")?, a.number(1, "y")?],
        };
        Ok(PointRef(Point::fixed(at)))
    })?;
    raw.add("output_point", "h.point.output", |_, a| {
        // Without a name, the output the hands reach.
        let (name, first) = match a.value(0) {
            Value::String(_) => (Some(a.string(0, "name")?), 1),
            Value::Nil => (None, 1),
            _ => (None, 0),
        };
        let at = [a.number(first, "fx")?, a.number(first + 1, "fy")?];
        Ok(PointRef(Point::new(PointNode::Output { name, at })))
    })?;
    raw.add("pointer_point", "h.desktop.pointer.position", |_, _| {
        Ok(PointRef(Point::new(PointNode::Pointer)))
    })?;
    raw.add("item_point", "item:position", |_, a| {
        Ok(PointRef(Point::new(PointNode::Item(a.item(0)?.0))))
    })?;

    raw.add("offset", "point:offset", |_, a| {
        let by = [a.num(1, "dx")?, a.num(2, "dy")?];
        point(a.point(0, "point")?.offset(by))
    })?;
    raw.add("smooth", "point:smooth", |_, a| {
        point(a.point(0, "point")?.smooth(a.seconds(1, "tau")?))
    })?;
    raw.add("lerp", "h.signal.lerp", |_, a| {
        let (from, to) = (a.point(0, "a")?, a.point(1, "b")?);
        point(Point::lerp(&from, &to, a.num(2, "t")?))
    })?;
    raw.add("distance", "h.signal.distance", |_, a| {
        number(Num::new(NumNode::Distance(
            a.point(0, "a")?,
            a.point(1, "b")?,
        )))
    })?;
    raw.add("angle", "h.signal.angle", |_, a| {
        number(Num::new(NumNode::Angle(a.point(0, "a")?, a.point(1, "b")?)))
    })?;

    raw.add("constant", "h.signal.constant", |_, a| {
        Ok(NumRef(Num::constant(a.number(0, "value")?)))
    })?;
    raw.add("scale", "number:scale", |_, a| {
        number(a.num(0, "number")?.scale(a.number(1, "k")?))
    })?;
    raw.add("clamp", "number:clamp", |_, a| {
        let (lo, hi) = (a.number(1, "lo")?, a.number(2, "hi")?);
        number(a.num(0, "number")?.clamp(lo, hi))
    })?;
    raw.add("remap", "number:remap", |_, a| {
        let from = [a.number(1, "from_a")?, a.number(2, "from_b")?];
        let to = [a.number(3, "to_a")?, a.number(4, "to_b")?];
        number(a.num(0, "number")?.remap(from, to))
    })?;
    raw.add("spring", "h.signal.spring", |_, a| {
        let target = a.num(0, "target")?;
        let o = a.opts(1)?;
        let stiffness = o
            .positive("stiffness")?
            .unwrap_or(Follow::DEFAULT_STIFFNESS);
        let damping = o.positive("damping")?.unwrap_or(Follow::DEFAULT_DAMPING);
        o.finish()?;
        number(target.spring(stiffness, damping))
    })?;
    raw.add("timer", "h.signal.timer", |c, a| {
        Ok(NumRef(Num::new(NumNode::Timer {
            start_us: c.ctx.now_us.get(),
            seconds: a.seconds(0, "seconds")?,
        })))
    })?;

    raw.add("get", "signal:get", |c, a| {
        let watched = watched(a, 0)?;
        Ok(match c.ctx.sample(&watched) {
            Sample::Point(Some(at)) => position(c.lua, at)?.into_lua(c.lua)?,
            Sample::Num(Some(value)) => Value::Number(f64::from(value)),
            Sample::Bool(value) => Value::Boolean(value),
            Sample::Point(None) | Sample::Num(None) => Value::Nil,
        })
    })?;
    raw.add("watch", "signal:watch", |c, a| {
        let signal = watched(a, 0)?;
        let hz = a.read(1, "hz", "calls per second, above 0", |value| {
            finite(value).filter(|hz| *hz > 0.0)
        })?;
        let f = a.function(2, "fn")?;
        let id = c.ctx.next_id();
        let running = c.ctx.running.get();
        let mut sched = c.ctx.sched.borrow_mut();
        let watch = Watch {
            signal,
            callback: Callback {
                f,
                process: running.process,
                package: running.package,
                binding: Some(id),
            },
            interval_us: (1e6 / hz.min(MAX_HZ)) as u64,
            next_us: 0,
            last: None,
            running: None,
            scheduled: false,
        };
        sched.watches.insert(id, watch);
        // The first value is reported without waiting for the hands to move.
        sched.schedule_watch(id, c.ctx.now_us.get());
        Ok(id.0 as f64)
    })
}

fn point(point: Point) -> Outcome<PointRef> {
    affordable(point.cost())?;
    Ok(PointRef(point))
}

fn number(num: Num) -> Outcome<NumRef> {
    affordable(num.cost())?;
    Ok(NumRef(num))
}

/// The host works signals out on every frame. One that a loop or a callback makes out of itself
/// again and again would soon keep it from drawing anything else.
fn affordable(cost: u32) -> Result<(), ApiError> {
    if cost <= MAX_COST {
        return Ok(());
    }
    Err(ApiError::invalid(format!(
        "this signal is made of more than {MAX_COST} parts; if it is built from itself in a loop \
         or a callback, build it once and keep it"
    )))
}

fn joint_number(value: &Value) -> Option<usize> {
    let n = finite(value)?;
    ((0.0..21.0).contains(&n) && n.fract() == 0.0).then_some(n as usize)
}

fn finger(a: &Args, index: usize) -> Result<Finger, ApiError> {
    a.read(
        index,
        "finger",
        "\"thumb\", \"index\", \"middle\", \"ring\" or \"pinky\"",
        |value| Finger::parse(&value.as_string()?.to_str().ok()?),
    )
}

fn watched(a: &Args, index: usize) -> Result<Watched, ApiError> {
    a.read(index, "signal", "a signal", |value| {
        if let Some(id) = item(value) {
            return Some(Watched::Point(Point::new(PointNode::Item(id))));
        }
        crate::values::point(value)
            .map(Watched::Point)
            .or_else(|| crate::values::num(value).map(Watched::Num))
            .or_else(|| crate::values::boolean(value).map(Watched::Bool))
    })
}
