//! What scripts ask of the host. The script thread sends these in batches; the main thread
//! applies them in order and answers with [`crate::HostEvent`]s.

use std::sync::Arc;

use crate::{
    Id, Owner, P2, Point, Trigger,
    item::{Burst, Easing, ImageData, ItemSpec, Prop},
    trigger::{Listen, Region, Resource},
};

#[derive(Clone, Debug)]
pub enum Command {
    /// Replaces the running generation in one step. The host cancels the old one's gestures,
    /// lets go of every claim, button and key, removes its items, then applies `setup` (what the
    /// new one declared while loading) and keeps the current mode if `setup` defines it. Until
    /// the new one says otherwise, it wants no frames and records nothing.
    Swap {
        generation: u32,
        setup: Vec<Command>,
    },
    /// A scope ended: drop its claims, pushed modes, registrations and async desktop calls, and
    /// fade out the items it still owns.
    Release {
        owner: Owner,
        fade: f32,
    },

    Create(ItemSpec),
    Set {
        id: Id,
        props: Vec<Prop>,
    },
    /// Moves numeric and colour properties to these values over time.
    Animate {
        id: Id,
        props: Vec<Prop>,
        seconds: f32,
        easing: Easing,
    },
    Remove {
        id: Id,
        fade: f32,
    },
    /// Hands an item to another scope (`p:detach`).
    Own {
        id: Id,
        owner: Owner,
    },
    /// Ends a stroke: it keeps its shape and stops following its pen.
    Finish {
        id: Id,
    },
    /// Sets a string vibrating: `at` is where along it (0..=1), `strength` 0..=1.
    Pluck {
        id: Id,
        at: f32,
        strength: f32,
    },
    Burst(Burst),

    Listen(Listen),
    Grab(GrabSpec),
    Target(TargetSpec),
    /// The answer to [`crate::event::TargetPhase::Ask`].
    Accept {
        target: Id,
        item: Id,
        ok: bool,
    },
    /// The pointer follows `point` while `mode` is live.
    Follow {
        id: Id,
        owner: Owner,
        point: Point,
        mode: String,
    },
    /// Undoes a `Listen`, `Grab`, `Target`, `Follow` or `PushMode`. Buttons and keys that its
    /// handlers hold down are let go of.
    Drop(Id),

    DefineMode(ModeSpec),
    /// Replaces the base mode.
    SetMode(String),
    PushMode {
        id: Id,
        owner: Owner,
        name: String,
    },
    /// Switches to `sleep`, remembering the base mode…
    Sleep,
    /// …and back to it.
    Wake,
    Claim {
        owner: Owner,
        resources: Vec<Resource>,
    },

    Desktop {
        owner: Owner,
        /// The registration whose handler asks for it, if one does.
        handler: Option<Id>,
        /// Where to send the result of an async action.
        reply: Option<Id>,
        action: DesktopAction,
    },
    /// A handler failed, so nobody knows whether it would have let go of what it, or an earlier
    /// call of it, holds down. The host does.
    LetGo {
        owner: Owner,
        handler: Option<Id>,
    },
    Toast {
        text: String,
        level: Level,
    },
    Feedback(Feedback),
    /// Whether any script watches signals or runs a custom recogniser: only then does the host
    /// send [`crate::HostEvent::Frame`].
    WantFrames(bool),
    /// The microphone is on: the host shows an indicator scripts cannot hide.
    Recording(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    #[default]
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeSpec {
    pub name: String,
    pub owner: Owner,
    /// Hides the bindings of the modes beneath it.
    pub exclusive: bool,
    /// What the badge shows; the name by default.
    pub badge: Option<String>,
}

/// The two modes that always exist.
pub const DEFAULT_MODE: &str = "default";
pub const SLEEP_MODE: &str = "sleep";
/// Not a mode of its own: a binding in it is live in every mode but `sleep`.
pub const ANY_MODE: &str = "any";

/// `h.interact.grab`. The host runs the whole interaction (see `handos-scene`).
#[derive(Clone, Debug)]
pub struct GrabSpec {
    /// Also the id of the trigger `by` is registered under.
    pub id: Id,
    pub owner: Owner,
    pub item: Id,
    pub by: Trigger,
    /// Hand units.
    pub hover_radius: f32,
    pub grab_radius: f32,
    /// `None`: the item is carried as soon as it is grabbed.
    pub detach: Option<Detach>,
    /// How much of the pull a tethered item follows, 0..=1.
    pub compliance: f32,
    pub tether: Tether,
    /// Seconds a held item waits for a lost hand.
    pub grace: f32,
    /// Which callbacks the script has; the host only sends events for these.
    pub wants: GrabWants,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detach {
    /// Hand units of pull.
    pub distance: f32,
    /// Hand units per second.
    pub speed: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tether {
    #[default]
    Slime,
    Line,
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GrabWants {
    pub hover: bool,
    pub grab: bool,
    pub detach: bool,
    pub drop: bool,
    pub cancel: bool,
}

/// `h.interact.target`.
#[derive(Clone, Debug)]
pub struct TargetSpec {
    pub id: Id,
    pub owner: Owner,
    pub region: Region,
    pub accepts: Accepts,
    /// Send `Enter` and `Leave`.
    pub wants_hover: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Accepts {
    Everything,
    /// Items with any of these tags.
    Tags(Vec<String>),
    /// A Luau function decides: the host asks when an item is grabbed.
    Ask,
}

/// Built-in feedback a script can turn off or back on; `None` leaves it as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Feedback {
    pub pinch_dot: Option<bool>,
    pub hold_ring: Option<bool>,
    pub hover: Option<bool>,
    /// The small upright hands in the top corners.
    pub hands: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "left" => Self::Left,
            "right" => Self::Right,
            "middle" => Self::Middle,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub enum DesktopAction {
    Move(P2),
    MoveBy(P2),
    Button {
        button: MouseButton,
        pressed: bool,
    },
    Click {
        button: MouseButton,
        /// Moves there first; otherwise clicks where the pointer is.
        at: Option<P2>,
        count: u8,
    },
    /// Pixels the content moves by; `[0, 0]` ends the scroll, so it can glide on.
    Scroll(P2),
    /// Presses the keys in order and releases them in reverse. Evdev codes ([`crate::keys`]).
    Chord(Vec<u32>),
    Key {
        code: u32,
        pressed: bool,
    },

    // These answer with a `Reply`.
    Type(String),
    InsertText {
        text: String,
        at: Option<P2>,
        method: InsertMethod,
    },
    InsertImage {
        image: Arc<ImageData>,
        at: Option<P2>,
    },
    ClipboardGet,
    ClipboardSet(Clip),
    WindowAt(P2),
    ActiveWindow,
    Windows,
    /// By [`Window::id`].
    Focus(String),
    Screenshot {
        region: Option<Region>,
        output: Option<String>,
    },
}

impl DesktopAction {
    /// Whether it uses the mouse or the keyboard, which nobody may while handOs is asleep.
    pub fn is_input(&self) -> bool {
        match self {
            Self::Move(_)
            | Self::MoveBy(_)
            | Self::Button { .. }
            | Self::Click { .. }
            | Self::Scroll(_)
            | Self::Chord(_)
            | Self::Key { .. }
            | Self::Type(_)
            | Self::InsertText { .. }
            | Self::InsertImage { .. } => true,
            Self::ClipboardGet
            | Self::ClipboardSet(_)
            | Self::WindowAt(_)
            | Self::ActiveWindow
            | Self::Windows
            | Self::Focus(_)
            | Self::Screenshot { .. } => false,
        }
    }

    /// Whether it only lets go of something.
    pub fn is_release(&self) -> bool {
        matches!(
            self,
            Self::Button { pressed: false, .. } | Self::Key { pressed: false, .. }
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InsertMethod {
    #[default]
    Type,
    Paste,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Clip {
    Text(String),
    Image(Arc<ImageData>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    /// The compositor's own handle for it.
    pub id: String,
    pub title: String,
    pub app: String,
    /// `[x, y, width, height]` in world pixels.
    pub rect: [f32; 4],
    pub output: String,
    pub focused: bool,
}
