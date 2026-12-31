//! Overlay display lists, hand skeletons, text layout and software and wgpu renderers.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod display_list;
#[cfg(feature = "gpu")]
pub mod gpu;
pub mod skeleton;
pub mod text;

pub use display_list::{DisplayList, Measure, Panel, Prim, TextRun};
#[cfg(feature = "gpu")]
pub use gpu::{Gpu, Presented, RenderError, probe_adapter};
pub use skeleton::{Style, skeleton};

#[cfg(feature = "text")]
mod bitmap;
#[cfg(feature = "text")]
mod instance;
#[cfg(feature = "text")]
pub mod soft;
#[cfg(feature = "text")]
mod type_engine;

#[cfg(feature = "text")]
pub use soft::Canvas;
#[cfg(feature = "text")]
pub use type_engine::{TextEngine, load_fonts};

#[cfg(all(test, feature = "text"))]
mod showcase;
#[cfg(all(test, feature = "text"))]
mod tests;
