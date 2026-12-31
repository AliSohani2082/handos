//! What the daemon needs from the desktop: an overlay to draw on, a pointer and a keyboard to
//! drive, and the clipboard, windows and pixels scripts may ask for.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod clipboard;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod typing;

use std::{sync::Arc, time::Duration};

use handos_model::{
    command::{Clip, Window},
    item::ImageData,
};
pub use handos_render::{DisplayList, Prim};

/// Stable for as long as the output stays connected; never reused within one run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OutputId(pub u32);

/// A rectangle in the compositor's logical layout coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    pub id: OutputId,
    /// Connector name such as `eDP-1`, as `mapping.target` and `overlay.outputs` name it.
    pub name: String,
    pub logical_rect: Rect,
    /// Fractional on outputs with fractional scaling, which M1 has not tested.
    pub scale: f64,
    /// Physical size in millimetres as the monitor reports it (EDID), in the same orientation
    /// as `logical_rect`; `[0, 0]` when unknown (projectors, some virtual outputs).
    pub physical_mm: [i32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// What a backend can do, reported by `handos doctor` and checked at startup. Scripts ask for
/// them by name (`h.backend.supports`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    /// Pointer motion can be placed at absolute coordinates on a chosen output.
    pub pointer_absolute: bool,
    /// Click-through surfaces above every window are available.
    pub overlay: bool,
    /// Any Unicode text can be typed.
    pub keyboard_unicode: bool,
    pub clipboard: bool,
    pub capture_region: bool,
    /// Windows can be listed with their positions.
    pub windows_geometry: bool,
    pub windows_focus: bool,
}

impl Features {
    /// The names scripts and `doctor` use, with whether this backend has each.
    pub fn names(&self) -> [(&'static str, bool); 7] {
        [
            ("overlay", self.overlay),
            ("pointer.absolute", self.pointer_absolute),
            ("keyboard.unicode", self.keyboard_unicode),
            ("clipboard", self.clipboard),
            ("capture.region", self.capture_region),
            ("windows.geometry", self.windows_geometry),
            ("windows.focus", self.windows_focus),
        ]
    }

    pub fn supports(&self, name: &str) -> bool {
        self.names().contains(&(name, true))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("output {0:?} is not connected")]
    UnknownOutput(OutputId),
    #[error("the compositor does not offer {0}")]
    Unsupported(&'static str),
    #[error("GPU error: {0}")]
    Gpu(String),
    #[error("X11 error: {0}")]
    X11(String),
    #[error("Wayland error: {0}")]
    Wayland(String),
}

pub trait Overlay {
    fn outputs(&self) -> Vec<OutputInfo>;
    /// Draws `list` on `output` at the next frame, replacing whatever was there.
    fn draw(&mut self, output: OutputId, list: &DisplayList) -> Result<(), PlatformError>;
    /// Removes everything from `output` once and stops committing to it until the next `draw`.
    fn clear(&mut self, output: OutputId);
}

/// Requests are queued and sent together; a backend flushes them once per loop iteration.
pub trait Input {
    /// Moves the pointer to `(x, y)` in `output`'s logical pixels.
    fn pointer_abs(&mut self, output: OutputId, x: f64, y: f64);
    fn button(&mut self, btn: Button, pressed: bool);
    /// Scroll in logical pixels; positive moves the content left and up.
    fn axis(&mut self, dx: f64, dy: f64);
    /// Ends a finger scroll so the compositor can start kinetic scrolling.
    fn axis_stop(&mut self);
    /// Sends queued requests now. Shutdown paths call it after releasing buttons, because no
    /// later loop iteration will.
    fn flush(&mut self) -> Result<(), PlatformError> {
        Ok(())
    }

    /// Maximum distinct text keysyms to prepare in one map, if the display borrows keys.
    fn text_keymap_capacity(&self) -> Option<usize> {
        None
    }

    /// Gives the virtual keyboard an XKB keymap; the key codes that follow refer to it. Says
    /// how long the display needs before it can take them.
    fn keymap(&mut self, _map: &typing::Keymap) -> Result<Duration, PlatformError> {
        Err(PlatformError::Unsupported("a virtual keyboard"))
    }
    /// Presses or releases a key by evdev code. Ignored without a keymap.
    fn key(&mut self, _code: u32, _pressed: bool) {}
    /// Tells applications which modifiers are down (XKB real-modifier bits), as a physical
    /// keyboard does beside the key events.
    fn modifiers(&mut self, _depressed: u32) {}
}

/// The clipboard, the windows and the pixels on screen. Answers that come from another client
/// or from the compositor arrive later, through [`System::take_replies`], under the caller's
/// `token`.
pub trait System {
    fn features(&self) -> Features {
        Features::default()
    }

    fn clipboard_get(&mut self, _token: u64) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("the clipboard"))
    }
    /// `None` empties it.
    fn clipboard_set(&mut self, _clip: Option<Clip>) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("the clipboard"))
    }
    /// Remembers what is on the clipboard in all its formats, for
    /// [`System::clipboard_restore`], and answers [`SystemReply::Kept`].
    fn clipboard_keep(&mut self, _token: u64) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("the clipboard"))
    }
    /// Puts back what [`System::clipboard_keep`] remembered, unless another program has copied
    /// something since handOs did.
    fn clipboard_restore(&mut self) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("the clipboard"))
    }
    /// How often other programs have fetched what handOs put on the clipboard. `None` as soon as
    /// another program has taken it over.
    fn clipboard_fetches(&self) -> Option<u64> {
        None
    }
    /// Captures `rect` (logical pixels within `output`), or all of the output. Whatever the
    /// overlay shows at that moment is in the picture; the caller clears it first.
    fn capture(
        &mut self,
        _token: u64,
        _output: OutputId,
        _rect: Option<Rect>,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("screen capture"))
    }
    /// The open windows, the frontmost first; `rect` in compositor layout coordinates.
    fn windows(&mut self) -> Result<Vec<Window>, PlatformError> {
        Err(PlatformError::Unsupported("window queries"))
    }
    fn focus(&mut self, _window: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("window focus"))
    }
    /// The name of the output with the keyboard focus, if the compositor tells.
    fn focused_output(&self) -> Option<String> {
        None
    }
    /// Answers that arrived since the last call. The daemon asks after every dispatch.
    fn take_replies(&mut self) -> Vec<(u64, Result<SystemReply, PlatformError>)> {
        Vec::new()
    }
}

#[derive(Clone, Debug)]
pub enum SystemReply {
    Clipboard(Option<Clip>),
    /// What was on the clipboard can be put back.
    Kept,
    Capture(Arc<ImageData>),
}

/// A whole backend, which is what the daemon holds.
pub trait Desktop: Overlay + Input + System {}

impl<T: Overlay + Input + System> Desktop for T {}

/// A desktop without a screen: nothing is drawn or sent.
#[derive(Debug, Default)]
pub struct Headless;

impl Overlay for Headless {
    fn outputs(&self) -> Vec<OutputInfo> {
        Vec::new()
    }
    fn draw(&mut self, output: OutputId, _: &DisplayList) -> Result<(), PlatformError> {
        Err(PlatformError::UnknownOutput(output))
    }
    fn clear(&mut self, _: OutputId) {}
}

impl Input for Headless {
    fn pointer_abs(&mut self, _: OutputId, _: f64, _: f64) {}
    fn button(&mut self, _: Button, _: bool) {}
    fn axis(&mut self, _: f64, _: f64) {}
    fn axis_stop(&mut self) {}
}

impl System for Headless {}
