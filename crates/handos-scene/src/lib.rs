//! The canvas: items, anchors, springs, hit-testing and the grab, pluck and drop interactions.
//!
//! [`Scene`] is a pure state machine. It is told the time, knows nothing of threads, Luau or the
//! GPU, and turns commands and snapshots of the hands into host events and a display list.
//! [`Feedback`] draws what belongs to handOs rather than to a script, on top of everything.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod draw;
mod feedback;
mod geometry;
mod interact;
mod item;
mod particles;
mod pen;
mod scene;
mod value;
mod vibration;

pub use feedback::{Badge, Feedback, Switches, Tone};
pub use scene::Scene;
