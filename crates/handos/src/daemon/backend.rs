//! The desktop the daemon drives.

use std::time::{Duration, Instant};

use handos_model::command::{Clip, Window};
use handos_platform::{
    Button, Desktop, DisplayList, Features, Headless, Input, OutputId, OutputInfo, Overlay,
    PlatformError, Rect, System, SystemReply,
};
use handos_platform_wayland::Wayland;

pub enum Kind {
    Wayland(Box<Wayland>),
    /// `--headless`: hands and scripts, but no screen.
    Headless(Headless),
}

pub struct Backend {
    pub kind: Kind,
    /// Spent drawing since somebody last looked, for `handos inspect`.
    pub drawing: Duration,
}

impl Backend {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            drawing: Duration::ZERO,
        }
    }

    fn get(&self) -> &dyn Desktop {
        match &self.kind {
            Kind::Wayland(wayland) => wayland.as_ref(),
            Kind::Headless(headless) => headless,
        }
    }

    fn get_mut(&mut self) -> &mut dyn Desktop {
        match &mut self.kind {
            Kind::Wayland(wayland) => wayland.as_mut(),
            Kind::Headless(headless) => headless,
        }
    }
}

impl Overlay for Backend {
    fn outputs(&self) -> Vec<OutputInfo> {
        self.get().outputs()
    }
    fn draw(&mut self, output: OutputId, list: &DisplayList) -> Result<(), PlatformError> {
        let started = Instant::now();
        let drawn = self.get_mut().draw(output, list);
        self.drawing += started.elapsed();
        drawn
    }
    fn clear(&mut self, output: OutputId) {
        self.get_mut().clear(output);
    }
}

impl Input for Backend {
    fn pointer_abs(&mut self, output: OutputId, x: f64, y: f64) {
        self.get_mut().pointer_abs(output, x, y);
    }
    fn button(&mut self, btn: Button, pressed: bool) {
        self.get_mut().button(btn, pressed);
    }
    fn axis(&mut self, dx: f64, dy: f64) {
        self.get_mut().axis(dx, dy);
    }
    fn axis_stop(&mut self) {
        self.get_mut().axis_stop();
    }
    fn flush(&mut self) -> Result<(), PlatformError> {
        self.get_mut().flush()
    }
    fn text_keymap_capacity(&self) -> Option<usize> {
        self.get().text_keymap_capacity()
    }
    fn keymap(&mut self, map: &handos_platform::typing::Keymap) -> Result<Duration, PlatformError> {
        self.get_mut().keymap(map)
    }
    fn key(&mut self, code: u32, pressed: bool) {
        self.get_mut().key(code, pressed);
    }
    fn modifiers(&mut self, depressed: u32) {
        self.get_mut().modifiers(depressed);
    }
}

impl System for Backend {
    fn features(&self) -> Features {
        self.get().features()
    }
    fn clipboard_get(&mut self, token: u64) -> Result<(), PlatformError> {
        self.get_mut().clipboard_get(token)
    }
    fn clipboard_set(&mut self, clip: Option<Clip>) -> Result<(), PlatformError> {
        self.get_mut().clipboard_set(clip)
    }
    fn capture(
        &mut self,
        token: u64,
        output: OutputId,
        rect: Option<Rect>,
    ) -> Result<(), PlatformError> {
        self.get_mut().capture(token, output, rect)
    }
    fn windows(&mut self) -> Result<Vec<Window>, PlatformError> {
        self.get_mut().windows()
    }
    fn focus(&mut self, window: &str) -> Result<(), PlatformError> {
        self.get_mut().focus(window)
    }
    fn focused_output(&self) -> Option<String> {
        self.get().focused_output()
    }
    fn take_replies(&mut self) -> Vec<(u64, Result<SystemReply, PlatformError>)> {
        self.get_mut().take_replies()
    }
}
