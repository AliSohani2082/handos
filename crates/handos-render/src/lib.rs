//! What the overlay draws: display lists, hand skeletons and (feature `gpu`) the wgpu backend.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod display_list;
#[cfg(feature = "gpu")]
pub mod gpu;
pub mod skeleton;
pub mod text;

pub use display_list::{DisplayList, Prim};
#[cfg(feature = "gpu")]
pub use gpu::{Gpu, Presented, RenderError, probe_adapter};
pub use skeleton::{Style, skeleton};
