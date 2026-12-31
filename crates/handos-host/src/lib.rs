//! The host: everything between the hands and the desktop.
//!
//! [`Host`] takes one [`HandFrame`](handos_proto::HandFrame) at a time. It turns the landmarks into
//! hands in world pixels, runs the trigger engine and the canvas, moves the pointer, types, and
//! draws. Scripts run elsewhere: the host hands out [`HostEvent`](handos_model::HostEvent)s and
//! carries out the [`Command`](handos_model::Command)s that come back. It knows no threads and
//! reads no clock, so the daemon, a replayed trace and the tests run the same code; [`Inline`] is
//! the smallest way to put it together with a script runtime.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod actions;
mod corner;
mod host;
mod inline;
pub mod layout;
mod pressed;
pub mod scenario;
mod stand_in;
mod tracking;

pub use host::{Host, Rate, Status, Step};
pub use inline::Inline;
pub use pressed::Guarded;
pub use stand_in::{Heard, StandIn};
pub use tracking::{Config, DEFAULT_BOX, Target};
