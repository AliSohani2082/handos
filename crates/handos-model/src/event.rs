//! What the host tells scripts.

use std::sync::Arc;

use handos_hands::{Role, features::Finger};
use serde_json::Value;

use crate::{
    ApiError, Id, P2,
    command::{Clip, Window},
    item::ImageData,
    trigger::Direction,
};

#[derive(Clone, Debug)]
pub enum HostEvent {
    Trigger(TriggerEvent),
    /// A grab made with `h.interact.grab` moved on.
    Grab(GrabEvent),
    Target(TargetEvent),
    /// The topmost mode changed.
    Mode {
        name: String,
        previous: String,
    },
    /// The host removed an item by itself, because its anchor's hand was lost.
    Removed(Id),
    /// An item left its group, because a hand took it.
    Loose(Id),
    /// An async desktop action finished.
    Reply {
        id: Id,
        result: Result<Reply, ApiError>,
    },
    /// A new snapshot was published (only while [`crate::Command::WantFrames`] is on).
    Frame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    Began,
    Changed,
    Ended,
    Cancelled,
    /// The only event of one-shot triggers: taps, shakes, swipes, crossings.
    Fired,
}

impl Phase {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Began => "began",
            Self::Changed => "changed",
            Self::Ended => "ended",
            Self::Cancelled => "cancelled",
            Self::Fired => "fired",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::Began,
            Self::Changed,
            Self::Ended,
            Self::Cancelled,
            Self::Fired,
        ]
        .into_iter()
        .find(|phase| phase.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TriggerEvent {
    /// The registration ([`crate::trigger::Listen::id`]).
    pub id: Id,
    pub phase: Phase,
    /// The hand that made the gesture: the bound one for `hand = any`.
    pub hand: Option<Role>,
    /// Where it happened ([`Trigger::anchor`](crate::Trigger::anchor)), in world pixels. The
    /// last known position when the hand was lost.
    pub point: P2,
    /// `point` when the gesture underneath began: where a drag started.
    pub origin: P2,
    pub score: f32,
    /// Capture time of the frame.
    pub t_us: u64,
    /// Seconds since the gesture underneath began.
    pub duration: f32,
    pub detail: Option<Detail>,
}

/// What only some primitives can tell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Detail {
    Swipe(Direction),
    Cross {
        finger: Finger,
        /// Where along the line, 0 at `a` and 1 at `b`.
        along: f32,
        /// Hand units per second across the line.
        speed: f32,
        /// Which side it came from: +1 when it moved to the right of the direction a → b.
        side: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrabPhase {
    /// The item became the candidate, or stopped being it.
    Hover(bool),
    Grabbed,
    Detached,
    Dropped,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GrabEvent {
    /// [`crate::command::GrabSpec::id`].
    pub id: Id,
    pub item: Id,
    pub hand: Role,
    pub phase: GrabPhase,
    /// The item's position.
    pub at: P2,
    /// The drop target that took it.
    pub target: Option<Id>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetPhase {
    /// Does it take this item? Answer with [`crate::Command::Accept`].
    Ask,
    Enter,
    Leave,
    Drop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TargetEvent {
    /// [`crate::command::TargetSpec::id`].
    pub id: Id,
    pub item: Id,
    pub hand: Role,
    pub phase: TargetPhase,
    pub at: P2,
}

/// The result of an async call.
#[derive(Clone, Debug)]
pub enum Reply {
    Done,
    Json(Value),
    Clip(Option<Clip>),
    Image(Arc<ImageData>),
    Window(Option<Window>),
    Windows(Vec<Window>),
    Http {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Exec {
        code: i32,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
}
