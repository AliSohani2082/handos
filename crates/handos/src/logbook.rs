//! The last lines of the daemon's log, kept in memory for `handos logs`.

use std::{
    collections::VecDeque,
    fmt::{self, Write as _},
    sync::{Mutex, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use tracing::{
    Event, Level, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context};

const KEPT: usize = 1000;
/// Lines that are not a script's.
const OWN: &str = "handos";

static LINES: Mutex<VecDeque<Value>> = Mutex::new(VecDeque::new());

pub struct Logbook;

#[derive(Default)]
struct Line {
    text: String,
    fields: String,
    package: Option<String>,
}

impl Visit for Line {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "package" => self.package = Some(value.to_owned()),
            "message" => self.text = value.to_owned(),
            name => drop(write!(self.fields, " {name}={value:?}")),
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        match field.name() {
            "message" => self.text = format!("{value:?}"),
            name => drop(write!(self.fields, " {name}={value:?}")),
        }
    }
}

impl<S: Subscriber> Layer<S> for Logbook {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let level = match *event.metadata().level() {
            Level::ERROR => "error",
            Level::WARN => "warn",
            Level::INFO => "info",
            _ => return, // there may be some for every frame
        };
        let mut line = Line::default();
        event.record(&mut line);
        let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == KEPT {
            lines.pop_front();
        }
        lines.push_back(json!({
            "t": now(),
            "level": level,
            "package": line.package.as_deref().unwrap_or(OWN),
            "text": line.text + &line.fields,
        }));
    }
}

/// Seconds since 1970.
pub fn now() -> f64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0.0, |d| d.as_secs_f64())
}

/// The newest `count` lines, oldest first.
pub fn last(count: usize) -> Vec<Value> {
    let lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
    let skip = lines.len().saturating_sub(count);
    lines.iter().skip(skip).cloned().collect()
}

#[cfg(test)]
mod tests {
    use tracing_subscriber::layer::SubscriberExt as _;

    use super::*;

    #[test]
    fn it_keeps_the_newest_lines_with_their_fields() {
        let subscriber = tracing_subscriber::registry().with(Logbook);
        tracing::subscriber::with_default(subscriber, || {
            for i in 0..KEPT + 5 {
                tracing::info!(i, "tick");
            }
            tracing::debug!("not kept");
            tracing::error!(package = "notes", "init.luau:3: {}", "oops");
        });
        let lines = last(2);
        assert_eq!(lines[0]["text"], format!("tick i={}", KEPT + 4));
        assert_eq!(lines[0]["package"], OWN);
        assert_eq!(lines[1]["text"], "init.luau:3: oops");
        assert_eq!(lines[1]["package"], "notes");
        assert_eq!(lines[1]["level"], "error");
        assert_eq!(last(usize::MAX).len(), KEPT);
    }
}
