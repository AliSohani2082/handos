//! Describes errors and what is running, for people.

use mlua::{Lua, MultiValue, Value};
use serde::Serialize;

use crate::{
    ctx::{Ctx, Failure, PRELUDE, Stats, message_of},
    values,
};

/// A traceback longer than this helps nobody.
const MAX_FRAMES: usize = 20;
/// How deep `handos eval` prints tables.
const SHOW_DEPTH: usize = 4;
const SHOW_LENGTH: usize = 4_000;

/// An error that reached the boundary around a handler. `lua` still has the stack it was raised
/// on, unless the coroutine had waited before; then the error has to know its own place.
pub(crate) fn failure(lua: &Lua, error: &Value) -> Failure {
    let frames = frames(lua);
    let mut message = message_of(error);
    if !has_place(&message)
        && let Some(place) = own_place(&frames)
    {
        message = format!("{place}: {message}");
    }
    let traceback: Vec<String> = frames
        .into_iter()
        .map(|(place, function)| format!("{place} in {function}"))
        .collect();
    Failure {
        message,
        traceback: traceback.join("\n"),
    }
}

/// The innermost line that is not the standard library's, if there is one.
fn own_place(frames: &[(String, String)]) -> Option<&str> {
    let own = frames.iter().find(|frame| !frame.0.starts_with("std/"));
    own.or(frames.first()).map(|(place, _)| place.as_str())
}

/// Where the script is, asked by the interrupt.
pub(crate) fn interrupted_at(lua: &Lua) -> Option<String> {
    own_place(&frames_from(lua, 0)).map(str::to_owned)
}

/// The script's own lines on the stack, innermost first: the place, and the function it is in.
pub(crate) fn frames(lua: &Lua) -> Vec<(String, String)> {
    // Level 0 is the host function that asks.
    frames_from(lua, 1)
}

fn frames_from(lua: &Lua, first: usize) -> Vec<(String, String)> {
    let mut frames = Vec::new();
    for level in first.. {
        let frame = lua.inspect_stack(level, |frame| {
            let source = frame.source();
            let file = source.short_src.as_deref().unwrap_or("").to_owned();
            if source.what == "C" || file == PRELUDE {
                return None;
            }
            let function = match frame.names().name {
                Some(name) if !name.is_empty() => format!("function `{name}`"),
                _ if source.what == "main" => "the main chunk".to_owned(),
                _ => "a function".to_owned(),
            };
            let line = frame.current_line().unwrap_or(0);
            Some((format!("{file}:{line}"), function))
        });
        match frame {
            Some(Some(frame)) => frames.push(frame),
            Some(None) => {}
            None => break,
        }
        if frames.len() == MAX_FRAMES {
            break;
        }
    }
    frames
}

/// Whether a message begins like `init.luau:12:`.
fn has_place(message: &str) -> bool {
    message
        .split_once(':')
        .and_then(|(file, rest)| Some((file, rest.split_once(':')?.0)))
        .is_some_and(|(file, line)| {
            !file.contains(char::is_whitespace) && line.parse::<u32>().is_ok()
        })
}

/// The results of an evaluated chunk, as a person would write them.
pub(crate) fn show_all(values: MultiValue) -> String {
    let shown: Vec<String> = values.iter().map(|value| show(value, 0)).collect();
    let mut text = shown.join(", ");
    if text.len() > SHOW_LENGTH {
        let end = (0..=SHOW_LENGTH)
            .rev()
            .find(|i| text.is_char_boundary(*i))
            .unwrap_or(0);
        text.truncate(end);
        text.push('…');
    }
    text
}

fn show(value: &Value, depth: usize) -> String {
    match value {
        Value::Nil => "nil".into(),
        value if *value == Value::NULL => "h.json.null".into(),
        Value::Boolean(value) => value.to_string(),
        Value::Integer(n) => n.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(text) if depth == 0 => text.to_string_lossy(),
        Value::String(text) => format!("{:?}", text.to_string_lossy()),
        Value::Table(_) if values::item(value).is_some() => {
            let table = |name| {
                let table = value.as_table()?;
                table
                    .raw_get::<Value>(name)
                    .ok()?
                    .as_string()?
                    .to_str()
                    .ok()
                    .map(|s| s.to_owned())
            };
            let id = values::id(value).map_or(0, |id| id.0);
            format!("{} item {id}", table("kind").unwrap_or_default())
        }
        Value::Table(_) if depth >= SHOW_DEPTH => "{…}".into(),
        Value::Table(table) => {
            let mut parts = Vec::new();
            let length = table.raw_len();
            for index in 1..=length {
                let value = table.raw_get(index).unwrap_or(Value::Nil);
                parts.push(show(&value, depth + 1));
            }
            for (key, value) in table.pairs::<Value, Value>().flatten() {
                let listed = values::finite(&key)
                    .is_some_and(|n| n >= 1.0 && n <= length as f32 && n.fract() == 0.0);
                if listed {
                    continue;
                }
                let key = match &key {
                    Value::String(name) => name.to_string_lossy(),
                    other => format!("[{}]", show(other, depth + 1)),
                };
                parts.push(format!("{key} = {}", show(&value, depth + 1)));
            }
            if parts.is_empty() {
                "{}".into()
            } else {
                format!("{{ {} }}", parts.join(", "))
            }
        }
        Value::UserData(data) => match data.type_name() {
            Ok(name) => name.to_string_lossy(),
            Err(_) => "a host value".into(),
        },
        other => format!("a {}", other.type_name()),
    }
}

/// What the scripts of one generation have and do, for `handos inspect`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Report {
    pub generation: u32,
    /// `handos preview` is on: desktop actions are only announced.
    pub preview: bool,
    pub mode: String,
    pub memory_kib: usize,
    pub memory_limit_kib: usize,
    pub items: usize,
    /// Coroutines that wait for something.
    pub tasks: usize,
    pub packages: Vec<PackageReport>,
    pub processes: Vec<ProcessReport>,
    pub bindings: Vec<BindingReport>,
    pub recognisers: Vec<RecogniserReport>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PackageReport {
    pub name: String,
    #[serde(flatten)]
    pub stats: Stats,
    /// Capabilities it asked for and was refused.
    pub denied: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProcessReport {
    pub id: u32,
    pub name: String,
    /// What it last told `p:state`.
    pub state: Option<String>,
    pub seconds: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BindingReport {
    pub id: u64,
    /// `init.luau:12`.
    pub place: String,
    pub mode: String,
    pub trigger: String,
    /// The flow it starts.
    pub flow: Option<String>,
    pub events: u64,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecogniserReport {
    pub name: String,
    pub score: f32,
    pub disabled: bool,
}

pub(crate) fn of(ctx: &Ctx, lua: &Lua) -> Report {
    let sched = ctx.sched.borrow();
    let now = ctx.now_us.get();
    let mut bindings: Vec<BindingReport> = sched
        .bindings
        .iter()
        .map(|(id, binding)| BindingReport {
            id: id.0,
            place: binding.place.clone(),
            mode: binding.mode.clone(),
            trigger: binding.trigger.to_string(),
            flow: sched.flows.get(id).map(|flow| flow.name.clone()),
            events: binding.events,
            active: binding.active.contains(&true),
        })
        .collect();
    bindings.sort_by_key(|binding| binding.id);
    Report {
        generation: ctx.generation,
        preview: ctx.simulate,
        mode: ctx.mode.borrow().clone(),
        memory_kib: lua.used_memory() / 1024,
        memory_limit_kib: ctx.limits.memory / 1024,
        items: ctx.items.borrow().len(),
        tasks: sched.tasks.len(),
        packages: ctx
            .packages
            .borrow()
            .iter()
            .map(|package| {
                let mut denied: Vec<String> = package.denied.iter().cloned().collect();
                denied.sort();
                PackageReport {
                    name: package.source.name.clone(),
                    stats: package.stats,
                    denied,
                }
            })
            .collect(),
        processes: sched
            .processes
            .iter()
            .map(|(id, process)| ProcessReport {
                id: *id,
                name: process.name.clone(),
                state: process.state.clone(),
                seconds: now.saturating_sub(process.started_us) as f32 * 1e-6,
            })
            .collect(),
        bindings,
        recognisers: sched
            .recognisers
            .iter()
            .map(|recogniser| RecogniserReport {
                name: recogniser.name.clone(),
                score: recogniser.score.get(),
                disabled: recogniser.disabled,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_a_file_and_a_line() {
        assert!(has_place("init.luau:12: attempt to index nil"));
        assert!(has_place("voice-notes/init.luau:3:x"));
        assert!(!has_place("timeout: the provider did not answer"));
        assert!(!has_place("see init.luau:12: it is wrong"));
        assert!(!has_place("no colon at all"));
    }

    #[test]
    fn values_are_shown_the_way_they_are_written() {
        let lua = Lua::new();
        let shown = |source: &str| show_all(lua.load(source).eval::<MultiValue>().unwrap());
        assert_eq!(shown("return 1, 'two', nil"), "1, two, nil");
        assert_eq!(
            shown("return { 1, 'two', { x = 0.5 } }"),
            "{ 1, \"two\", { x = 0.5 } }"
        );
        assert_eq!(shown("return {}"), "{}");
        assert_eq!(shown("return {{{{{}}}}}"), "{ { { { {…} } } } }");
        assert!(shown("return ('é'):rep(4000)").ends_with('…'));
        assert_eq!(shown("return print"), "a function");
    }
}
