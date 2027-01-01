//! `h.desktop`: the pointer, the keyboard, the clipboard, windows and pictures of the screen.

use handos_model::{
    ApiError, Command, Id, P2, Point,
    command::{Clip, DesktopAction, InsertMethod, MouseButton},
    keys,
};
use mlua::{Table, Value};

use super::{Act, Args, Call, Outcome, Raw};
use crate::{
    sched::Job,
    values::{self, Picture},
};

const POINTER: &str = "input.pointer";
const KEYBOARD: &str = "input.keyboard";
/// The compositor answers questions at once, unless it hangs.
const ANSWER_S: f32 = 5.0;
const PICTURE_S: f32 = 10.0;
/// What needs the keyboard or the clipboard waits until everything before it is typed. The host
/// answers all of it in the end, so this is only for a host that does not.
const TURN_S: f32 = 600.0;
/// Typing a long text takes a while.
const TYPE_CHAR_S: f32 = 0.02;
const MAX_TYPED: usize = 100_000;

const BUTTON: &str = "\"left\", \"right\" or \"middle\"";

pub(super) fn register(raw: &Raw) -> mlua::Result<()> {
    raw.add("pointer_follow", "h.desktop.pointer.follow", |c, a| {
        let point = a.point(0, "point")?;
        let o = a.opts(1)?;
        let mode = super::gesture::mode_option(c, &o)?;
        o.finish()?;
        let id = c.ctx.next_id();
        if c.declare(POINTER, || "move the pointer with the hand".into())? == Act::Really {
            c.ctx
                .sched
                .borrow_mut()
                .follows
                .insert(id, (mode.clone(), c.ctx.running.get().process));
            c.ctx.send(Command::Follow {
                id,
                owner: c.ctx.owner(),
                point,
                mode,
            });
        }
        Ok(id.0 as f64)
    })?;
    raw.add("pointer_move", "h.desktop.pointer.move", |c, a| {
        let to = place(c, &a.value(0), "point")?;
        act(c, POINTER, DesktopAction::Move(to), || {
            "move the pointer".into()
        })
    })?;
    raw.add("pointer_move_by", "h.desktop.pointer.move_by", |c, a| {
        let by = [a.number(0, "dx")?, a.number(1, "dy")?];
        act(c, POINTER, DesktopAction::MoveBy(by), || {
            "move the pointer".into()
        })
    })?;
    raw.add("pointer_down", "h.desktop.pointer.down", |c, a| {
        press(c, a, true)
    })?;
    raw.add("pointer_up", "h.desktop.pointer.up", |c, a| {
        press(c, a, false)
    })?;
    raw.add("click", "h.desktop.click", |c, a| {
        let button = button(a)?;
        let o = a.opts(1)?;
        let at = o.value("at");
        let count = o.positive("count")?.unwrap_or(1.0).clamp(1.0, 3.0) as u8;
        o.finish()?;
        let at = match at {
            Value::Nil => None,
            at => Some(place(c, &at, "at")?),
        };
        let action = DesktopAction::Click { button, at, count };
        act(c, POINTER, action, || {
            format!("click the {} button", button_name(button))
        })
    })?;
    raw.add("scroll", "h.desktop.scroll", |c, a| {
        let by = [a.number(0, "dx")?, a.number(1, "dy")?];
        act(c, POINTER, DesktopAction::Scroll(by), || "scroll".into())
    })?;

    raw.add("key", "h.desktop.key", |c, a| {
        let chord = a.string(0, "chord")?;
        let codes = keys::chord(&chord).map_err(|part| unknown_key(&part))?;
        act(c, KEYBOARD, DesktopAction::Chord(codes), || {
            format!("press {chord}")
        })
    })?;
    raw.add("key_down", "h.desktop.key_down", |c, a| {
        hold_key(c, a, true)
    })?;
    raw.add("key_up", "h.desktop.key_up", |c, a| hold_key(c, a, false))?;
    raw.add("type", "h.desktop.type", |c, a| {
        let text = typed(a.string(0, "text")?)?;
        let seconds = typing_time(&text);
        let what = || format!("type {}", shown(&text));
        if c.act(KEYBOARD, what)? == Act::Really {
            wait_for(c, DesktopAction::Type(text), seconds)?;
        } else {
            pretend(c)?;
        }
        Ok(())
    })?;
    raw.add("insert_text", "h.desktop.insert_text", |c, a| {
        let text = typed(a.string(0, "text")?)?;
        let o = a.opts(1)?;
        let methods = [("type", InsertMethod::Type), ("paste", InsertMethod::Paste)];
        let method = o.choice("method", &methods)?.unwrap_or_default();
        let at = o.value("at");
        o.finish()?;
        let at = match at {
            Value::Nil => None,
            at => Some(place(c, &at, "at")?),
        };
        c.ctx.allow(c.package, KEYBOARD)?;
        if method == InsertMethod::Paste {
            c.ctx.allow(c.package, "clipboard.read")?;
            c.ctx.allow(c.package, "clipboard.write")?;
        }
        let seconds = typing_time(&text);
        let what = || format!("click and type {}", shown(&text));
        // Clicking needs the pointer; without a place, the text goes where the focus is.
        let capability = if at.is_some() { POINTER } else { KEYBOARD };
        if c.act(capability, what)? == Act::Really {
            wait_for(c, DesktopAction::InsertText { text, at, method }, seconds)?;
        } else {
            pretend(c)?;
        }
        Ok(())
    })?;
    raw.add("insert_image", "h.desktop.insert_image", |c, a| {
        let image = a.read(0, "image", "an image", |value| match value {
            Value::UserData(data) => Some(data.borrow::<Picture>().ok()?.0.clone()),
            _ => None,
        })?;
        let o = a.opts(1)?;
        let at = o.value("at");
        o.finish()?;
        let at = match at {
            Value::Nil => None,
            at => Some(place(c, &at, "at")?),
        };
        for capability in [POINTER, "clipboard.read", "clipboard.write"] {
            c.ctx.allow(c.package, capability)?;
        }
        if c.act(KEYBOARD, || "paste a picture".into())? == Act::Really {
            wait_for(c, DesktopAction::InsertImage { image, at }, TURN_S)?;
        } else {
            pretend(c)?;
        }
        Ok(())
    })?;

    raw.add("clipboard_get", "h.desktop.clipboard.get", |c, _| {
        c.ask("clipboard.read")?;
        wait_for(c, DesktopAction::ClipboardGet, TURN_S)
    })?;
    raw.add("clipboard_set", "h.desktop.clipboard.set", |c, a| {
        let clip = a.read(0, "value", "a string or an image", |value| match value {
            Value::String(text) => Some(Clip::Text(text.to_str().ok()?.to_owned())),
            Value::UserData(data) => Some(Clip::Image(data.borrow::<Picture>().ok()?.0.clone())),
            _ => None,
        })?;
        let what = || "put something on the clipboard".to_owned();
        if c.act("clipboard.write", what)? == Act::Really {
            wait_for(c, DesktopAction::ClipboardSet(clip), TURN_S)?;
        } else {
            pretend(c)?;
        }
        Ok(())
    })?;

    raw.add("window_at", "h.desktop.window_at", |c, a| {
        let at = place(c, &a.value(0), "point")?;
        c.ask("windows.read")?;
        wait_for(c, DesktopAction::WindowAt(at), ANSWER_S)
    })?;
    raw.add("active_window", "h.desktop.active_window", |c, _| {
        c.ask("windows.read")?;
        wait_for(c, DesktopAction::ActiveWindow, ANSWER_S)
    })?;
    raw.add("windows", "h.desktop.windows", |c, _| {
        c.ask("windows.read")?;
        wait_for(c, DesktopAction::Windows, ANSWER_S)
    })?;
    raw.add("focus", "h.desktop.focus", |c, a| {
        let window = a.read(0, "window", "a window from h.desktop.windows()", |value| {
            let id = match value {
                Value::Table(window) => window.raw_get::<Value>("id").ok()?,
                other => other.clone(),
            };
            Some(id.as_string()?.to_str().ok()?.to_owned())
        })?;
        if c.act("windows.focus", || "focus a window".into())? == Act::Really {
            wait_for(c, DesktopAction::Focus(window), ANSWER_S)?;
        } else {
            pretend(c)?;
        }
        Ok(())
    })?;
    raw.add("screenshot", "h.desktop.screenshot", |c, a| {
        let o = a.opts(0)?;
        let region = o.region("region")?;
        let output = o.string("output")?;
        o.finish()?;
        c.ask("screen.capture")?;
        wait_for(c, DesktopAction::Screenshot { region, output }, PICTURE_S)
    })?;
    raw.add("outputs", "h.desktop.outputs", |c, _| {
        let world = c.ctx.world.borrow();
        let list = c.lua.create_table_with_capacity(world.outputs.len(), 0)?;
        for (index, output) in world.outputs.iter().enumerate() {
            let table = c.lua.create_table()?;
            table.raw_set("name", output.name.as_str())?;
            table.raw_set("primary", output.primary)?;
            for (name, value) in ["x", "y", "width", "height"].into_iter().zip(output.rect) {
                table.raw_set(name, value)?;
            }
            list.raw_set(index + 1, table)?;
        }
        Ok::<Table, _>(list)
    })
}

fn send(c: &Call, reply: Option<Id>, action: DesktopAction) {
    c.ctx.send(Command::Desktop {
        owner: c.ctx.owner(),
        handler: c.ctx.running.get().binding,
        reply,
        action,
    });
}

/// An action nobody waits for.
fn act(
    c: &Call,
    capability: &str,
    action: DesktopAction,
    what: impl FnOnce() -> String,
) -> Outcome<()> {
    if c.act(capability, what)? == Act::Really {
        send(c, None, action);
    }
    Ok(())
}

/// Sends the action and suspends the coroutine until the host has answered.
fn wait_for(c: &Call, action: DesktopAction, seconds: f32) -> Outcome<()> {
    c.task()?;
    let id = c.ctx.next_id();
    send(c, Some(id), action);
    c.await_reply(id, Job::Desktop, seconds);
    Ok(())
}

/// In a preview an async action is over at once, but still has to be waited for.
fn pretend(c: &Call) -> Outcome<()> {
    c.task()?;
    c.ctx.resolve_now();
    Ok(())
}

/// Where a Point is right now. An action needs a definite place.
fn place(c: &Call, value: &Value, name: &str) -> Result<P2, ApiError> {
    let point: Point = values::point(value).ok_or_else(|| {
        ApiError::invalid(format!(
            "`{name}` of {} must be a Point or {{ x, y }}, got {}",
            c.name,
            values::describe(value)
        ))
    })?;
    c.ctx.locate(&point).ok_or_else(|| {
        ApiError::invalid(format!(
            "`{name}` of {} is nowhere right now: its hand is out of sight or its item is gone",
            c.name
        ))
    })
}

fn button(a: &Args) -> Result<MouseButton, ApiError> {
    if !a.given(0) {
        return Ok(MouseButton::Left);
    }
    a.read(0, "button", BUTTON, |value| {
        MouseButton::parse(&value.as_string()?.to_str().ok()?)
    })
}

fn button_name(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
    }
}

fn press(c: &Call, a: &Args, pressed: bool) -> Outcome<()> {
    let button = button(a)?;
    act(
        c,
        POINTER,
        DesktopAction::Button { button, pressed },
        || {
            let verb = if pressed { "press" } else { "release" };
            format!("{verb} the {} button", button_name(button))
        },
    )
}

fn unknown_key(name: &str) -> ApiError {
    ApiError::invalid(format!(
        "there is no key named `{name}`; write chords like \"ctrl+shift+t\" and use h.desktop.type \
         for text"
    ))
}

fn hold_key(c: &Call, a: &Args, pressed: bool) -> Outcome<()> {
    let name = a.string(0, "key")?;
    let code = keys::code(&name).ok_or_else(|| unknown_key(&name))?;
    act(c, KEYBOARD, DesktopAction::Key { code, pressed }, || {
        format!("{} {name}", if pressed { "hold" } else { "release" })
    })
}

fn typed(text: String) -> Result<String, ApiError> {
    if text.len() > MAX_TYPED {
        return Err(ApiError::invalid(format!(
            "that is more than handOs will type at once ({MAX_TYPED} bytes)"
        )));
    }
    Ok(text)
}

fn typing_time(text: &str) -> f32 {
    TURN_S + TYPE_CHAR_S * text.chars().count() as f32
}

/// The beginning of a text, for a toast.
fn shown(text: &str) -> String {
    const LENGTH: usize = 40;
    if text.chars().count() <= LENGTH {
        return format!("\"{text}\"");
    }
    let start: String = text.chars().take(LENGTH).collect();
    format!("\"{start}…\"")
}
