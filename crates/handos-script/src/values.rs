//! Host values a script holds: points, numbers, triggers, pictures. They are immutable userdata
//! whose methods live in Luau tables (see `runtime/prelude.luau`), so that a method can raise the
//! structured errors of the API.

use std::sync::Arc;

use handos_model::{
    Bool, Id, Num, Point, Trigger,
    item::ImageData,
    service::AudioClip,
    signal::{NumNode, PointNode},
    trigger::Region,
};
use mlua::{Lua, MetaMethod, Table, UserData, UserDataFields, UserDataMethods, Value};

pub(crate) struct PointRef(pub Point);
pub(crate) struct NumRef(pub Num);
pub(crate) struct BoolRef(pub Bool);
pub(crate) struct TriggerRef(pub Trigger);
pub(crate) struct RegionRef(pub Region);
pub(crate) struct Picture(pub Arc<ImageData>);
pub(crate) struct Clip(pub Arc<AudioClip>);
/// Something `p:wait` can wait for: the end of a recording or of a child task.
pub(crate) struct Awaitable(pub Id);

/// The registry key under which the prelude stores the methods of a type.
fn methods_key(kind: &str) -> String {
    format!("handos.methods.{kind}")
}

pub(crate) fn set_methods(lua: &Lua, kind: &str, methods: Table) -> mlua::Result<()> {
    lua.set_named_registry_value(&methods_key(kind), methods)
}

fn method(lua: &Lua, kind: &str, name: &Value) -> mlua::Result<Value> {
    match lua.named_registry_value::<Value>(&methods_key(kind))? {
        Value::Table(methods) => methods.raw_get(name),
        _ => Ok(Value::Nil),
    }
}

/// Implements `UserData` for a type whose members come from its Luau methods table, after `$own`
/// had a chance to answer.
macro_rules! host_value {
    ($type:ty, $name:literal, $own:expr) => {
        impl UserData for $type {
            fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
                fields.add_meta_field(MetaMethod::Type, $name);
            }

            fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
                methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| {
                    let own: fn(&Lua, &$type, &str) -> mlua::Result<Option<Value>> = $own;
                    if let Value::String(name) = &key
                        && let Some(value) = own(lua, this, &name.to_string_lossy())?
                    {
                        return Ok(value);
                    }
                    method(lua, $name, &key)
                });
                methods.add_meta_method(MetaMethod::ToString, |_, _, ()| Ok($name));
            }
        }
    };
}

fn number(lua: &Lua, node: NumNode) -> mlua::Result<Option<Value>> {
    lua.create_userdata(NumRef(Num::new(node)))
        .map(|value| Some(Value::UserData(value)))
}

host_value!(PointRef, "Point", |lua, this, name| match name {
    "x" => number(lua, NumNode::Axis(this.0.clone(), 0)),
    "y" => number(lua, NumNode::Axis(this.0.clone(), 1)),
    _ => Ok(None),
});
host_value!(NumRef, "Number", |_, _, _| Ok(None));
host_value!(BoolRef, "Boolean", |_, _, _| Ok(None));
host_value!(TriggerRef, "Trigger", |_, _, _| Ok(None));
host_value!(RegionRef, "Region", |_, _, _| Ok(None));
host_value!(Picture, "Image", |_, this, name| Ok(match name {
    "width" => Some(Value::Number(f64::from(this.0.width))),
    "height" => Some(Value::Number(f64::from(this.0.height))),
    _ => None,
}));
host_value!(Clip, "Audio", |_, this, name| Ok(match name {
    "duration" => Some(Value::Number(f64::from(this.0.seconds()))),
    "sample_rate" => Some(Value::Number(f64::from(this.0.sample_rate))),
    _ => None,
}));
host_value!(Awaitable, "Awaitable", |_, _, _| Ok(None));

/// A finite number, whether Luau holds it as an integer or a float.
pub(crate) fn finite(value: &Value) -> Option<f32> {
    let n = match value {
        Value::Integer(n) => *n as f64,
        Value::Number(n) => *n,
        _ => return None,
    };
    let n = n as f32;
    n.is_finite().then_some(n)
}

/// A duration: finite and not negative.
pub(crate) fn seconds(value: &Value) -> Option<f32> {
    match value {
        // A script may well say "for ever"; a year is the same thing.
        Value::Number(n) if *n == f64::INFINITY => Some(3.2e7),
        _ => finite(value).filter(|n| *n >= 0.0),
    }
}

/// The id in a handle: an item, a binding, a timer…
pub(crate) fn id(value: &Value) -> Option<Id> {
    let Value::Table(table) = value else {
        return None;
    };
    match table.raw_get::<Value>("id").ok()? {
        Value::Number(n) if (1.0..9e15).contains(&n) && n.fract() == 0.0 => Some(Id(n as u64)),
        Value::Integer(n) => u64::try_from(n).ok().map(Id),
        _ => None,
    }
}

/// The id of a canvas item. Only its handle carries a `kind`.
pub(crate) fn item(value: &Value) -> Option<Id> {
    let kind = value.as_table()?.raw_get::<Value>("kind").ok()?;
    kind.as_string()?;
    id(value)
}

/// Whether a table has no other fields than these: a misspelt one would do nothing.
pub(crate) fn only(table: &Table, names: &[&str]) -> bool {
    table.pairs::<Value, Value>().all(|pair| {
        let Ok((Value::String(key), _)) = pair else {
            return false;
        };
        key.to_str().is_ok_and(|key| names.contains(&&*key))
    })
}

/// A list of strings, or a single one.
pub(crate) fn strings(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(text) => Some(vec![text.to_str().ok()?.to_owned()]),
        Value::Table(list) => list
            .sequence_values::<Value>()
            .map(|item| Some(item.ok()?.as_string()?.to_str().ok()?.to_owned()))
            .collect(),
        _ => None,
    }
}

/// A Region, an item, `{ x, y, width, height }` or `{ center = p, radius = r }`.
pub(crate) fn region(value: &Value) -> Option<Region> {
    if let Some(id) = item(value) {
        return Some(Region::Item(id));
    }
    match value {
        Value::UserData(data) => data.borrow::<RegionRef>().ok().map(|r| r.0.clone()),
        Value::Table(table) => {
            let get = |key: &str| table.raw_get::<Value>(key).ok();
            if let Some(center) = get("center").as_ref().and_then(point) {
                if !only(table, &["center", "radius"]) {
                    return None;
                }
                let radius = finite(&get("radius")?).filter(|r| *r >= 0.0)?;
                return Some(Region::Circle { center, radius });
            }
            let part = |index: i32, name: &str| {
                let value: Value = table.raw_get(index).ok()?;
                finite(&if value.is_nil() { get(name)? } else { value })
            };
            let rect = [
                part(1, "x")?,
                part(2, "y")?,
                part(3, "width")?,
                part(4, "height")?,
            ];
            Some(Region::Rect(rect))
        }
        _ => None,
    }
}

/// `{ x, y }` or `{ x = …, y = … }`.
pub(crate) fn pair(table: &Table) -> Option<[f32; 2]> {
    let get = |index: i32, name: &str| {
        let by_index: Value = table.raw_get(index).ok()?;
        if by_index.is_nil() {
            finite(&table.raw_get(name).ok()?)
        } else {
            finite(&by_index)
        }
    };
    Some([get(1, "x")?, get(2, "y")?])
}

/// A Point, a literal position, or an item, which stands for where it is.
pub(crate) fn point(value: &Value) -> Option<Point> {
    match value {
        Value::UserData(data) => data.borrow::<PointRef>().ok().map(|p| p.0.clone()),
        Value::Table(table) => match item(value) {
            Some(id) => Some(Point::new(PointNode::Item(id))),
            None => pair(table).map(Point::fixed),
        },
        _ => None,
    }
}

/// A Number signal or a constant.
pub(crate) fn num(value: &Value) -> Option<Num> {
    match value {
        Value::UserData(data) => data.borrow::<NumRef>().ok().map(|n| n.0.clone()),
        _ => finite(value).map(Num::constant),
    }
}

/// A Boolean signal or a constant.
pub(crate) fn boolean(value: &Value) -> Option<Bool> {
    match value {
        Value::Boolean(value) => Some(Bool::Const(*value)),
        Value::UserData(data) => data.borrow::<BoolRef>().ok().map(|b| b.0),
        _ => None,
    }
}

pub(crate) fn trigger(value: &Value) -> Option<Trigger> {
    match value {
        Value::UserData(data) => data.borrow::<TriggerRef>().ok().map(|t| t.0.clone()),
        _ => None,
    }
}

/// `"#rgb"`, `"#rrggbb"`, `"#rrggbbaa"`, a name, or `{ r, g, b, a }` with channels in 0..=1.
pub(crate) fn color(value: &Value) -> Option<[f32; 4]> {
    match value {
        Value::String(text) => named_color(&text.to_str().ok()?),
        Value::Table(table) => {
            let channel = |index: i32, name: &str, default: Option<f32>| {
                let by_index: Value = table.raw_get(index).ok()?;
                let value = if by_index.is_nil() {
                    table.raw_get(name).ok()?
                } else {
                    by_index
                };
                if value.is_nil() {
                    return default;
                }
                finite(&value).map(|v| v.clamp(0.0, 1.0))
            };
            Some([
                channel(1, "r", None)?,
                channel(2, "g", None)?,
                channel(3, "b", None)?,
                channel(4, "a", Some(1.0))?,
            ])
        }
        _ => None,
    }
}

fn named_color(text: &str) -> Option<[f32; 4]> {
    let hex = match text {
        "white" => "ffffff",
        "black" => "000000",
        "gray" | "grey" => "9aa0a6",
        "red" => "ff4d4d",
        "orange" => "ff9f43",
        "yellow" => "ffd93d",
        "green" => "3ddc84",
        "cyan" => "4dd8ff",
        "blue" => "4d8dff",
        "purple" => "a66bff",
        "pink" => "ff6bcb",
        "transparent" => "00000000",
        _ => text.strip_prefix('#')?,
    };
    if !hex.is_ascii() {
        return None;
    }
    let digit = |i: usize, len: usize| u8::from_str_radix(hex.get(i..i + len)?, 16).ok();
    let bytes = match hex.len() {
        3 | 4 => (0..hex.len())
            .map(|i| digit(i, 1).map(|d| d * 17))
            .collect::<Option<Vec<_>>>()?,
        6 | 8 => (0..hex.len() / 2)
            .map(|i| digit(i * 2, 2))
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    let mut rgba = [1.0; 4];
    for (channel, byte) in rgba.iter_mut().zip(bytes) {
        *channel = f32::from(byte) / 255.0;
    }
    Some(rgba)
}

/// What a value is, for "expected a Point, got …".
pub(crate) fn describe(value: &Value) -> String {
    match value {
        Value::Nil => "nothing".into(),
        Value::String(text) => {
            let text = text.to_string_lossy();
            if text.chars().count() > 40 {
                "a string".into()
            } else {
                format!("the string \"{text}\"")
            }
        }
        Value::Integer(n) => format!("the number {n}"),
        Value::Number(n) => format!("the number {n}"),
        Value::Boolean(b) => format!("{b}"),
        Value::UserData(data) => match data.type_name() {
            Ok(name) => format!("a {}", name.to_string_lossy()),
            Err(_) => "a host value".into(),
        },
        Value::Table(_) if item(value).is_some() => "a canvas item".into(),
        other => format!("a {}", other.type_name()),
    }
}

/// The item whose position this point is.
pub(crate) fn is_item(point: &Point) -> Option<Id> {
    match point.node() {
        PointNode::Item(id) => Some(*id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_come_in_the_usual_spellings() {
        assert_eq!(named_color("#fff"), Some([1.0; 4]));
        assert_eq!(named_color("#ff000080").map(|c| c[3]), Some(128.0 / 255.0));
        assert_eq!(named_color("#f000").map(|c| c[3]), Some(0.0));
        assert_eq!(named_color("transparent").map(|c| c[3]), Some(0.0));
        assert!(named_color("cyan").is_some());
        for wrong in [
            "", "#", "#12", "#12345", "#gggggg", "blurple", "ffffff", "#é1",
        ] {
            assert_eq!(named_color(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn positions_may_be_written_as_tables() {
        let lua = Lua::new();
        let table: Table = lua.load("{ 3, 4 }").eval().unwrap();
        assert_eq!(pair(&table), Some([3.0, 4.0]));
        let table: Table = lua.load("{ x = 3, y = 4 }").eval().unwrap();
        assert_eq!(pair(&table), Some([3.0, 4.0]));
        let table: Table = lua.load("{ 3, 0/0 }").eval().unwrap();
        assert_eq!(pair(&table), None);
        let table: Table = lua.load("{ 3 }").eval().unwrap();
        assert_eq!(pair(&table), None);
    }
}
