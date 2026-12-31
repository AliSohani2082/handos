//! What the daemon and the command line share: settings, calibration, the monitors' layout,
//! projects and packages.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod calibration;
pub mod calibration_flow;
pub mod configure;
pub mod layout;
pub mod packages;
pub mod paths;
pub mod project;
pub mod settings;
pub mod yaml_edit;
