//! What scripts report, for the log and for whoever listens.

use handos_script::{LogLevel, Notice};
use serde_json::{Value, json};

use crate::logbook;

pub fn log(notice: &Notice) {
    match notice {
        Notice::Log {
            package,
            level,
            text,
        } => match level {
            LogLevel::Debug => tracing::debug!(target: "script", package, "{text}"),
            LogLevel::Info => tracing::info!(target: "script", package, "{text}"),
            LogLevel::Warn => tracing::warn!(target: "script", package, "{text}"),
            LogLevel::Error => tracing::error!(target: "script", package, "{text}"),
        },
        Notice::Error {
            package,
            message,
            traceback,
        } => tracing::error!(target: "script", package, "{message}\n{traceback}"),
        _ => {}
    }
}

/// The topic it belongs to and what its subscribers get.
pub fn announcement(notice: &Notice) -> Option<(&'static str, Value)> {
    Some(match notice {
        Notice::Log {
            package,
            level,
            text,
        } => (
            "script.log",
            json!({ "t": logbook::now(), "level": level, "package": package, "text": text }),
        ),
        Notice::Error {
            package,
            message,
            traceback,
        } => (
            "script.error",
            json!({ "package": package, "message": message, "traceback": traceback }),
        ),
        Notice::ProcessStarted { id, name } => {
            ("process.started", json!({ "id": id, "name": name }))
        }
        Notice::ProcessEnded {
            id,
            name,
            outcome,
            seconds,
        } => (
            "process.ended",
            json!({ "id": id, "name": name, "outcome": outcome.name(), "seconds": seconds }),
        ),
        Notice::Evaluated { .. } => return None,
    })
}
