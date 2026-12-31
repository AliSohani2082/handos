//! From hands to gestures: the trigger engine, pinches, the point a hand aims with and how the hand
//! box maps onto the screen. No threads, no clock, no devices.
pub mod aim;
pub mod claims;
pub mod clutch;
pub mod engine;
pub mod mapping;
pub mod modes;
pub mod phase;
pub mod pinch;
pub mod pointer;
pub mod trigger;
