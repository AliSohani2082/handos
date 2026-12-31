//! The Luau runtime: the `handos` API, processes, budgets and generations.
//!
//! [`Runtime`] owns the VM and runs one turn at a time; it never blocks, reads no clock and does
//! no I/O of its own, so tests drive it with virtual time. [`Scripts`] runs one on its own thread
//! for the daemon. What scripts ask for leaves as [`handos_model::Command`]s and what happens
//! comes back as [`handos_model::HostEvent`]s; signals are read from the [`World`] the host
//! publishes once per tracking frame.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod api;
pub mod bundle;
pub mod caps;
mod ctx;
mod generation;
mod opts;
mod report;
mod runtime;
mod sched;
pub mod std_lib;
mod thread;
mod values;
mod vm;

pub use bundle::{Bundle, BundleError, Package};
pub use caps::{Ceilings, Grants};
pub use ctx::{Stats, World};
pub use report::{BindingReport, PackageReport, ProcessReport, RecogniserReport, Report};
pub use runtime::{Checked, Options, Runtime};
pub use sched::Outcome;
pub use thread::Scripts;
pub use vm::Limits;

/// Why a bundle was refused. Nothing of it took effect.
#[derive(Clone, Debug, Default, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct LoadError {
    pub package: String,
    /// Begins with the file and line where there is one: `init.luau:12: …`.
    pub message: String,
    pub traceback: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// What scripts did that belongs in the log and in front of `handos logs -f`.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    Log {
        package: String,
        level: LogLevel,
        text: String,
    },
    Error {
        package: String,
        message: String,
        traceback: String,
    },
    ProcessStarted {
        id: u32,
        name: String,
    },
    ProcessEnded {
        id: u32,
        name: String,
        outcome: Outcome,
        seconds: f32,
    },
    /// The answer to [`Runtime::eval`].
    Evaluated {
        id: u64,
        result: Result<String, String>,
    },
}
