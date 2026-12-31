//! Between Luau values and the host's: JSON, events, windows, results.

use handos_model::{
    ApiError, P2, Role,
    command::{Clip, Window},
    event::{Detail, Reply, TriggerEvent},
    service::Blob,
};
use mlua::{IntoLuaMulti, Lua, MultiValue, Table, Value};
use serde_json::{Map, Number, Value as Json};

use crate::{
    ctx::{Ctx, refs},
    values::{self, Clip as AudioRef, Picture},
};

/// Deeper than any sensible document, shallower than the Rust stack.
const MAX_DEPTH: usize = 64;

/// JSON for `value`. Audio and pictures go into `blobs` where a provider can take them.
pub(super) fn to_json(
    value: &Value,
    what: &str,
    mut blobs: Option<&mut Vec<Blob>>,
) -> Result<Json, ApiError> {
    json(value, what, &mut blobs, 0)
}

fn json(
    value: &Value,
    what: &str,
    blobs: &mut Option<&mut Vec<Blob>>,
    depth: usize,
) -> Result<Json, ApiError> {
    let cannot = |why: &str| ApiError::invalid(format!("{what} cannot become JSON: {why}"));
    if depth > MAX_DEPTH {
        return Err(cannot("it is nested too deeply, or contains itself"));
    }
    match value {
        Value::Nil => Ok(Json::Null),
        value if *value == Value::NULL => Ok(Json::Null),
        Value::Boolean(value) => Ok(Json::Bool(*value)),
        Value::Integer(n) => Ok(Json::Number((*n).into())),
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 9e15 => {
            Ok(Json::Number((*n as i64).into()))
        }
        Value::Number(n) => Number::from_f64(*n)
            .map(Json::Number)
            .ok_or_else(|| cannot("it contains a number that is not finite")),
        Value::String(text) => text
            .to_str()
            .map(|text| Json::String(text.to_owned()))
            .map_err(|_| cannot("it contains a string that is not UTF-8")),
        Value::Table(table) => {
            let length = table.raw_len();
            let mut array = vec![Json::Null; length];
            let mut object = Map::new();
            for pair in table.pairs::<Value, Value>() {
                let (key, value) = pair.map_err(|e| cannot(&e.to_string()))?;
                let value = json(&value, what, blobs, depth + 1)?;
                match key {
                    Value::String(key) => {
                        object.insert(key.to_string_lossy(), value);
                    }
                    key => {
                        let slot = values::finite(&key)
                            .filter(|n| *n >= 1.0 && n.fract() == 0.0)
                            .and_then(|n| array.get_mut(n as usize - 1))
                            .ok_or_else(|| {
                                cannot("a table has keys that are neither names nor a list")
                            })?;
                        *slot = value;
                    }
                }
            }
            match (length, object.is_empty()) {
                (0, _) => Ok(Json::Object(object)),
                (_, true) => Ok(Json::Array(array)),
                _ => Err(cannot("a table is both a list and a set of names")),
            }
        }
        Value::UserData(data) => {
            let blob = if let Ok(audio) = data.borrow::<AudioRef>() {
                Some(Blob::Audio(audio.0.clone()))
            } else if let Ok(image) = data.borrow::<Picture>() {
                Some(Blob::Image(image.0.clone()))
            } else {
                None
            };
            match (blob, blobs) {
                (Some(blob), Some(blobs)) => {
                    blobs.push(blob);
                    Ok(serde_json::json!({ "$blob": blobs.len() - 1 }))
                }
                _ => Err(cannot(&format!("it contains {}", values::describe(value)))),
            }
        }
        other => Err(cannot(&format!("it contains {}", values::describe(other)))),
    }
}

/// JSON `null` becomes `nil` in an object and `h.json.null` in a list, where `nil` would be a hole.
pub(super) fn from_json(lua: &Lua, json: &Json) -> mlua::Result<Value> {
    Ok(match json {
        Json::Null => Value::Nil,
        Json::Bool(value) => Value::Boolean(*value),
        Json::Number(n) => Value::Number(n.as_f64().unwrap_or(f64::NAN)),
        Json::String(text) => Value::String(lua.create_string(text)?),
        Json::Array(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (index, item) in items.iter().enumerate() {
                let value = match item {
                    Json::Null => Value::NULL,
                    item => from_json(lua, item)?,
                };
                table.raw_set(index + 1, value)?;
            }
            Value::Table(table)
        }
        Json::Object(fields) => {
            let table = lua.create_table_with_capacity(0, fields.len())?;
            for (name, value) in fields {
                table.raw_set(name.as_str(), from_json(lua, value)?)?;
            }
            Value::Table(table)
        }
    })
}

/// A sampled position: plain `x` and `y`, with the methods of a Point.
pub(crate) fn position(lua: &Lua, at: P2) -> mlua::Result<Table> {
    let table = lua.create_table_with_capacity(0, 2)?;
    table.raw_set("x", at[0])?;
    table.raw_set("y", at[1])?;
    table.set_metatable(Some(refs::position(lua)?))?;
    Ok(table)
}

/// The Hand table of `package`, or `nil` for no hand.
pub(crate) fn hand_table(ctx: &Ctx, package: usize, hand: Option<Role>) -> Value {
    let packages = ctx.packages.borrow();
    let hands = packages.get(package).and_then(|p| p.parts.as_ref());
    match (hand, hands) {
        (Some(role), Some(parts)) => {
            Value::Table(parts.hands[handos_hands::identity::index(role)].clone())
        }
        _ => Value::Nil,
    }
}

pub(crate) fn event_table(
    lua: &Lua,
    ctx: &Ctx,
    package: usize,
    event: &TriggerEvent,
) -> mlua::Result<Table> {
    let table = lua.create_table_with_capacity(0, 9)?;
    table.raw_set("phase", event.phase.name())?;
    table.raw_set("hand", hand_table(ctx, package, event.hand))?;
    table.raw_set("point", position(lua, event.point)?)?;
    table.raw_set("origin", position(lua, event.origin)?)?;
    table.raw_set("score", event.score)?;
    table.raw_set("t", event.t_us as f64 * 1e-6)?;
    table.raw_set("duration", event.duration)?;
    match event.detail {
        Some(Detail::Swipe(direction)) => table.raw_set("direction", direction.name())?,
        Some(Detail::Cross {
            finger,
            along,
            speed,
            side,
        }) => {
            table.raw_set("finger", finger.name())?;
            table.raw_set("along", along)?;
            table.raw_set("speed", speed)?;
            table.raw_set("side", side)?;
        }
        None => {}
    }
    Ok(table)
}

fn window_table(lua: &Lua, window: &Window) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.raw_set("id", window.id.as_str())?;
    table.raw_set("title", window.title.as_str())?;
    table.raw_set("app", window.app.as_str())?;
    table.raw_set("output", window.output.as_str())?;
    table.raw_set("focused", window.focused)?;
    for (name, value) in ["x", "y", "width", "height"].into_iter().zip(window.rect) {
        table.raw_set(name, value)?;
    }
    Ok(table)
}

/// What an async call resumes its coroutine with: `true, value` or `false, code, message`.
pub(crate) fn reply_values(lua: &Lua, result: Result<Reply, ApiError>) -> mlua::Result<MultiValue> {
    let reply = match result {
        Ok(reply) => reply,
        Err(error) => return (false, error.code.as_str(), error.message).into_lua_multi(lua),
    };
    let value = match reply {
        Reply::Done => Value::Nil,
        Reply::Json(json) => from_json(lua, &json)?,
        Reply::Clip(None) | Reply::Window(None) => Value::Nil,
        Reply::Clip(Some(Clip::Text(text))) => Value::String(lua.create_string(&text)?),
        Reply::Clip(Some(Clip::Image(image))) | Reply::Image(image) => {
            Value::UserData(lua.create_userdata(Picture(image))?)
        }
        Reply::Window(Some(window)) => Value::Table(window_table(lua, &window)?),
        Reply::Windows(windows) => {
            let list = lua.create_table_with_capacity(windows.len(), 0)?;
            for (index, window) in windows.iter().enumerate() {
                list.raw_set(index + 1, window_table(lua, window)?)?;
            }
            Value::Table(list)
        }
        Reply::Http {
            status,
            headers,
            body,
        } => {
            let table = lua.create_table()?;
            table.raw_set("status", status)?;
            table.raw_set("body", lua.create_string(&body)?)?;
            let named = lua.create_table()?;
            for (name, value) in headers {
                named.raw_set(name.to_ascii_lowercase(), value)?;
            }
            table.raw_set("headers", named)?;
            Value::Table(table)
        }
        Reply::Exec {
            code,
            stdout,
            stderr,
        } => {
            let table = lua.create_table()?;
            table.raw_set("code", code)?;
            table.raw_set("stdout", lua.create_string(&stdout)?)?;
            table.raw_set("stderr", lua.create_string(&stderr)?)?;
            Value::Table(table)
        }
    };
    (true, value).into_lua_multi(lua)
}
