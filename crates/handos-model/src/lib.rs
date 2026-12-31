//! The contract between scripts and the host: signals, triggers, canvas items, the commands a
//! script sends and the events it gets back.
//!
//! Plain data plus one pure evaluator ([`signal`]). No I/O, no Luau and no rendering, so the
//! gesture engine, the scene and the script runtime depend on this crate and not on each other.
//!
//! **World space.** Every position is in *world pixels*: the logical pixels of the plane the
//! hands map onto (one output, or all outputs arranged on the desk). x grows to the right and y
//! downwards. Times are microseconds of `CLOCK_MONOTONIC`, or of a virtual clock in tests.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod command;
mod describe;
pub mod event;
pub mod item;
pub mod keys;
pub mod service;
pub mod signal;
pub mod snapshot;
pub mod trigger;

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

pub use command::Command;
pub use event::HostEvent;
pub use handos_hands::{Quality, Role, features::Finger};
pub use signal::{Bool, Num, Point, SignalState};
pub use snapshot::{HandView, Snapshot};
pub use trigger::Trigger;

/// A position or an offset in world pixels.
pub type P2 = [f32; 2];
/// Straight (not premultiplied) RGBA, each channel in 0..=1.
pub type Rgba = [f32; 4];

/// Names anything a script or the host creates: an item, a trigger registration, a grab, a drop
/// target, a pushed mode, an async call. All of them come from one counter, so an id is never
/// reused and never means two things.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub u64);

impl Id {
    /// The host's skeleton items (`h.canvas.skeleton(hand)`).
    pub const SKELETON: [Self; 2] = [Self(1), Self(2)];

    pub const fn skeleton(role: Role) -> Self {
        Self::SKELETON[handos_hands::identity::index(role)]
    }
}

/// The shared id counter. Ids below 1000 are reserved for the host.
#[derive(Clone, Debug)]
pub struct Ids(Arc<AtomicU64>);

impl Default for Ids {
    fn default() -> Self {
        Self(Arc::new(AtomicU64::new(1000)))
    }
}

impl Ids {
    pub fn next(&self) -> Id {
        Id(self.0.fetch_add(1, Ordering::Relaxed))
    }
}

/// Who an item, a claim or a registration belongs to, and so what removes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    /// Built-in feedback; never removed by a script's end.
    Host,
    /// Removed when scripts reload.
    Generation(u32),
    /// Removed when the process ends.
    Process { generation: u32, process: u32 },
}

impl Owner {
    /// The generation this belongs to, if a script made it.
    pub fn generation(self) -> Option<u32> {
        match self {
            Self::Host => None,
            Self::Generation(generation) | Self::Process { generation, .. } => Some(generation),
        }
    }
}

/// The stable error codes of the scripting API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Code {
    CapabilityDenied,
    Timeout,
    ProviderError,
    HttpError,
    InvalidArgument,
    LoadPhase,
    Asleep,
    Unsupported,
}

impl Code {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CapabilityDenied => "capability_denied",
            Self::Timeout => "timeout",
            Self::ProviderError => "provider_error",
            Self::HttpError => "http_error",
            Self::InvalidArgument => "invalid_argument",
            Self::LoadPhase => "load_phase",
            Self::Asleep => "asleep",
            Self::Unsupported => "unsupported",
        }
    }
}

/// What a failed API call raises in Luau: `{ code, message }`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{}: {message}", code.as_str())]
pub struct ApiError {
    pub code: Code,
    pub message: String,
}

impl ApiError {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(Code::InvalidArgument, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(Code::Unsupported, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_start_above_the_reserved_range_and_are_shared_between_clones() {
        let ids = Ids::default();
        let other = ids.clone();
        assert_eq!(ids.next(), Id(1000));
        assert_eq!(other.next(), Id(1001));
        assert!(Id::skeleton(Role::Right) < Id(1000));
        assert_ne!(Id::skeleton(Role::Left), Id::skeleton(Role::Right));
    }

    #[test]
    fn errors_print_their_stable_code() {
        let err = ApiError::invalid("`at` must be a Point");
        assert_eq!(err.to_string(), "invalid_argument: `at` must be a Point");
    }
}
