//! `h.audio`, `h.provider`, `h.http`, `h.json`, `h.store`, `h.secret` and `h.desktop.exec`.

use std::time::Duration;

use handos_model::{
    ApiError, Num,
    service::{HttpRequest, Job as Work, Note, ProviderCall, RecordOptions, Sound, Voice},
    signal::NumNode,
};
use mlua::Value;
use serde_json::Value as Json;

use super::{Call, Outcome, Raw, convert};
use crate::{
    opts::Opts,
    sched::{Awaited, Job},
    values::{self, Awaitable, Clip, NumRef},
};

const TIMEOUT_S: f32 = 30.0;
const MAX_TIMEOUT_S: f32 = 600.0;
/// The service keeps the time limit itself; the scheduler only guards against one that forgets.
const GRACE_S: f32 = 5.0;
const MAX_BODY: usize = 16 << 20;

pub(super) fn register(raw: &Raw) -> mlua::Result<()> {
    raw.add("record", "h.audio.record", |c, a| {
        let o = a.opts(0)?;
        let options = RecordOptions {
            max: Duration::from_secs_f32(o.positive("max")?.unwrap_or(15.0).clamp(0.1, 3600.0)),
            sample_rate: o
                .positive("sample_rate")?
                .unwrap_or(16_000.0)
                .clamp(8_000.0, 48_000.0) as u32,
        };
        o.finish()?;
        c.ask("audio.record")?;
        let id = c.ctx.next_id();
        let done = c.ctx.shared.completion(id);
        let meter = c.ctx.shared.services.record(id, options, done)?;
        let process = c.ctx.running.get().process;
        let mut sched = c.ctx.sched.borrow_mut();
        sched.recordings.insert(id, process);
        sched.awaitables.insert(id, (Awaited::Pending, process));
        Ok((
            id.0 as f64,
            NumRef(Num::new(NumNode::Cell(meter.level))),
            NumRef(Num::new(NumNode::Cell(meter.elapsed))),
            Awaitable(id),
        ))
    })?;
    raw.add("recording_stop", "rec:stop", |c, a| {
        let id = a.id(0)?;
        let clip = c.ctx.shared.services.stop_recording(id)?;
        c.ctx.settle(id, Value::Boolean(true));
        Ok(Clip(clip))
    })?;
    raw.add("recording_cancel", "rec:cancel", |c, a| {
        let id = a.id(0)?;
        c.ctx.shared.services.cancel(id);
        c.ctx.settle(id, Value::Boolean(false));
        Ok(())
    })?;
    raw.add("play", "h.audio.play", |c, a| {
        let sound = sound(&a.opts(0)?)?;
        c.running()?;
        c.ctx.allow(c.package, "audio.play")?;
        // Heard in a preview too: a sound changes nothing.
        c.ctx.shared.services.play(sound, c.ctx.owner())?;
        Ok(())
    })?;

    raw.add("provider_call", "provider:call", |c, a| {
        let provider = a.string(0, "provider")?;
        let method = a.string(1, "method")?;
        let mut blobs = Vec::new();
        let params = match a.value(2) {
            Value::Nil => Json::Object(serde_json::Map::new()),
            params => convert::to_json(&params, "`params`", Some(&mut blobs))?,
        };
        let seconds = timeout(&a.opts(3)?)?;
        c.ask(&format!("provider:{provider}"))?;
        let work = Work::Provider(ProviderCall {
            provider,
            method,
            params,
            blobs,
            timeout: Duration::from_secs_f32(seconds),
        });
        start(c, work, seconds)
    })?;
    raw.add("http", "h.http.request", |c, a| {
        let o = a.opts(0)?;
        let url = o.require("url", o.string("url")?)?;
        let method = o.string("method")?.unwrap_or_else(|| "GET".to_owned());
        let headers = headers(&o)?;
        let body = body(&o)?;
        let seconds = timeout(&o)?;
        let host = host_of(&url)?;
        c.ask(&format!("net:{host}"))?;
        let work = Work::Http(HttpRequest {
            url,
            method: method.to_ascii_uppercase(),
            headers,
            body,
            timeout: Duration::from_secs_f32(seconds),
        });
        start(c, work, seconds)
    })?;
    raw.add("exec", "h.desktop.exec", |c, a| {
        let command = a.string(0, "cmd")?;
        let args = match a.value(1) {
            Value::Nil => Vec::new(),
            list => {
                values::strings(&list).ok_or_else(|| a.wrong("args", "a list of strings", &list))?
            }
        };
        let seconds = timeout(&a.opts(2)?)?;
        c.ask(&format!("process.spawn:{command}"))?;
        let work = Work::Exec {
            command,
            args,
            timeout: Duration::from_secs_f32(seconds),
        };
        start(c, work, seconds)
    })?;

    raw.add("json_encode", "h.json.encode", |_, a| {
        let json = convert::to_json(&a.value(0), "the value", None)?;
        Ok(json.to_string())
    })?;
    raw.add("json_decode", "h.json.decode", |c, a| {
        let text = a.string(0, "text")?;
        let json: Json = serde_json::from_str(&text)
            .map_err(|error| ApiError::invalid(format!("this is not JSON: {error}")))?;
        Ok(convert::from_json(c.lua, &json)?)
    })?;

    raw.add("store_get", "h.store.get", |c, a| {
        let key = a.string(0, "key")?;
        let value = c
            .ctx
            .shared
            .services
            .store_get(&c.ctx.package_name(c.package), &key)?;
        Ok(match value {
            Some(json) => convert::from_json(c.lua, &json)?,
            None => Value::Nil,
        })
    })?;
    raw.add("store_set", "h.store.set", |c, a| {
        let key = a.string(0, "key")?;
        let value = match a.value(1) {
            Value::Nil => None,
            value => Some(convert::to_json(&value, "the value", None)?),
        };
        c.running()?;
        if c.ctx.simulate {
            c.ctx.announce(c.package, &format!("store `{key}`"));
            return Ok(());
        }
        let package = c.ctx.package_name(c.package);
        c.ctx.shared.services.store_set(&package, &key, value)?;
        Ok(())
    })?;
    raw.add("secret", "h.secret", |c, a| {
        let name = a.string(0, "name")?;
        c.ctx.allow(c.package, &format!("secret:{name}"))?;
        Ok(c.ctx.shared.services.secret(&name)?)
    })
}

/// Queues work and suspends the coroutine until it is done.
fn start(c: &Call, work: Work, seconds: f32) -> Outcome<()> {
    c.task()?;
    let id = c.ctx.next_id();
    let done = c.ctx.shared.completion(id);
    // First the wait, then the work: it may be done before this returns.
    c.await_reply(id, Job::Service, seconds + GRACE_S);
    c.ctx.shared.services.start(id, work, done);
    Ok(())
}

fn timeout(o: &Opts) -> Result<f32, ApiError> {
    let seconds = o.positive("timeout")?.unwrap_or(TIMEOUT_S);
    o.finish()?;
    Ok(seconds.clamp(0.01, MAX_TIMEOUT_S))
}

fn headers(o: &Opts) -> Result<Vec<(String, String)>, ApiError> {
    let Some(table) = o.table("headers")? else {
        return Ok(Vec::new());
    };
    table
        .pairs::<Value, Value>()
        .map(|pair| {
            let (name, value) = pair.ok()?;
            let text = |value: &Value| match value {
                Value::String(text) => Some(text.to_str().ok()?.to_owned()),
                Value::Integer(n) => Some(n.to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            };
            Some((name.as_string()?.to_str().ok()?.to_owned(), text(&value)?))
        })
        .collect::<Option<_>>()
        .ok_or_else(|| ApiError::invalid("`headers` maps names to strings"))
}

fn body(o: &Opts) -> Result<Vec<u8>, ApiError> {
    let body = match o.value("body") {
        Value::Nil => Vec::new(),
        Value::String(text) => text.as_bytes().to_vec(),
        other => {
            return Err(o.wrong("body", "a string (see h.json.encode)", &other));
        }
    };
    if body.len() > MAX_BODY {
        return Err(ApiError::invalid("`body` is larger than 16 MiB"));
    }
    Ok(body)
}

/// The host a request would go to, read by the same parser the HTTP client uses, so that the
/// capability that is checked is the one that is used.
fn host_of(url: &str) -> Result<String, ApiError> {
    // The address is not repeated: it may carry a password or a key.
    let invalid =
        || ApiError::invalid("`url` must be a web address such as https://api.example.com/v1");
    let uri: http::Uri = url.parse().map_err(|_| invalid())?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return Err(invalid());
    }
    let host = uri
        .host()
        .filter(|host| !host.is_empty())
        .ok_or_else(invalid)?;
    Ok(host.to_ascii_lowercase())
}

fn sound(o: &Opts) -> Result<Sound, ApiError> {
    let gain = o.positive("gain")?.map(|gain| gain.min(1.0));
    let clip = o.read("clip", "a recording from rec:stop()", |value| match value {
        Value::UserData(data) => Some(data.borrow::<Clip>().ok()?.0.clone()),
        _ => None,
    })?;
    if let Some(clip) = clip {
        o.finish()?;
        return Ok(Sound::Clip {
            clip,
            gain: gain.unwrap_or(1.0),
        });
    }
    let note = o.read(
        "note",
        "a note such as \"C4\", \"E♭5\" or 60",
        |value| match value {
            Value::String(name) => note_to_hz(&name.to_str().ok()?),
            value => values::finite(value).map(midi_to_hz),
        },
    )?;
    let pitch = o.positive("pitch")?;
    let voices = [
        ("string", Voice::String),
        ("bell", Voice::Bell),
        ("sine", Voice::Sine),
    ];
    let sound = Note {
        voice: o.choice("voice", &voices)?.unwrap_or_default(),
        pitch: o.require("note", note.or(pitch))?.clamp(16.0, 12_000.0),
        gain: gain.unwrap_or(0.7),
        pan: o.number("pan")?.unwrap_or(0.0).clamp(-1.0, 1.0),
        decay: o.positive("decay")?.unwrap_or(2.5).clamp(0.05, 20.0),
        bright: o.positive("bright")?.unwrap_or(0.5).min(1.0),
    };
    o.finish()?;
    Ok(Sound::Note(sound))
}

fn midi_to_hz(number: f32) -> f32 {
    440.0 * ((number - 69.0) / 12.0).exp2()
}

/// `C4` is middle C; sharps are `#` or `♯`, flats `b` or `♭`.
pub(crate) fn note_to_hz(name: &str) -> Option<f32> {
    let mut chars = name.trim().chars();
    let step = match chars.next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest = chars.as_str();
    let (accidental, octave) = match rest.chars().next()? {
        sign @ ('#' | '♯') => (1, &rest[sign.len_utf8()..]),
        sign @ ('b' | '♭') => (-1, &rest[sign.len_utf8()..]),
        _ => (0, rest),
    };
    let octave: i32 = octave.parse().ok().filter(|o| (-1..=10).contains(o))?;
    Some(midi_to_hz(((octave + 1) * 12 + step + accidental) as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_have_their_usual_pitches() {
        for (name, hz) in [
            ("A4", 440.0),
            ("C4", 261.63),
            ("E♭5", 622.25),
            ("Eb5", 622.25),
            ("d#5", 622.25),
            ("F♯3", 185.0),
            ("B-1", 15.434),
        ] {
            let found = note_to_hz(name).unwrap();
            assert!((found - hz).abs() < hz * 1e-4, "{name}: {found}");
        }
        for wrong in ["", "H4", "C", "C99", "4C", "Cbb4", "♭", "C4x"] {
            assert_eq!(note_to_hz(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_host_is_the_one_the_request_would_go_to() {
        let host = |url| host_of(url).ok();
        assert_eq!(
            host("https://API.example.com/v1?x=1"),
            Some("api.example.com".into())
        );
        assert_eq!(host("http://localhost:8080"), Some("localhost".into()));
        assert_eq!(
            host("https://user:pw@evil.com/@good.com"),
            Some("evil.com".into())
        );
        assert_eq!(host("https://good.com@evil.com/"), Some("evil.com".into()));
        for wrong in [
            "example.com",
            "ftp://example.com",
            "file:///etc/passwd",
            "https://",
            "https://good.com\\@evil.com/",
            "",
        ] {
            assert_eq!(host(wrong), None, "{wrong}");
        }
    }
}
