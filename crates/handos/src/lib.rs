//! The handOs daemon library: the per-frame pipeline, settings, calibration and the pressed-set
//! guard that the binary, trace replay and tests share.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod calibration;
pub mod calibration_flow;
pub mod layout;
pub mod paths;
pub mod pipeline;
pub mod pressed;
pub mod settings;
pub mod widget;
