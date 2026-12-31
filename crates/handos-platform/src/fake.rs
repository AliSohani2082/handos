//! Backends that record every call, for tests that run the daemon without a desktop.

use crate::{
    Button, DisplayList, Features, Input, OutputId, OutputInfo, Overlay, PlatformError, Rect,
    System, SystemReply,
};
use handos_model::{
    command::{Clip, Window},
    item::ImageData,
};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Debug, PartialEq)]
pub enum OverlayCall {
    Draw(OutputId, DisplayList),
    Clear(OutputId),
}

#[derive(Debug, Default)]
pub struct FakeOverlay {
    pub outputs: Vec<OutputInfo>,
    pub calls: Vec<OverlayCall>,
}

impl FakeOverlay {
    pub fn new(outputs: Vec<OutputInfo>) -> Self {
        Self {
            outputs,
            calls: Vec::new(),
        }
    }

    fn check(&self, output: OutputId) -> Result<(), PlatformError> {
        if self.outputs.iter().any(|o| o.id == output) {
            Ok(())
        } else {
            Err(PlatformError::UnknownOutput(output))
        }
    }
}

impl Overlay for FakeOverlay {
    fn outputs(&self) -> Vec<OutputInfo> {
        self.outputs.clone()
    }

    fn draw(&mut self, output: OutputId, list: &DisplayList) -> Result<(), PlatformError> {
        self.check(output)?;
        self.calls.push(OverlayCall::Draw(output, list.clone()));
        Ok(())
    }

    fn clear(&mut self, output: OutputId) {
        // Like a real backend, clearing a disconnected output is a no-op rather than an error.
        if self.check(output).is_ok() {
            self.calls.push(OverlayCall::Clear(output));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputCall {
    PointerAbs(OutputId, f64, f64),
    Button(Button, bool),
    Axis(f64, f64),
    AxisStop,
    Keymap(String),
    Key(u32, bool),
    Modifiers(u32),
}

#[derive(Debug, Default)]
pub struct FakeInput {
    pub calls: Vec<InputCall>,
    /// What [`Input::keymap`] answers.
    pub keymap_takes: Duration,
}

impl FakeInput {
    /// Buttons whose last recorded event was a press.
    pub fn held(&self) -> Vec<Button> {
        let mut held = Vec::new();
        for call in &self.calls {
            if let InputCall::Button(btn, pressed) = *call {
                held.retain(|b| *b != btn);
                if pressed {
                    held.push(btn);
                }
            }
        }
        held
    }
}

impl Input for FakeInput {
    fn keymap(&mut self, map: &crate::typing::Keymap) -> Result<Duration, PlatformError> {
        self.calls.push(InputCall::Keymap(map.xkb.clone()));
        Ok(self.keymap_takes)
    }
    fn key(&mut self, code: u32, pressed: bool) {
        self.calls.push(InputCall::Key(code, pressed));
    }
    fn modifiers(&mut self, mask: u32) {
        self.calls.push(InputCall::Modifiers(mask));
    }

    fn pointer_abs(&mut self, output: OutputId, x: f64, y: f64) {
        self.calls.push(InputCall::PointerAbs(output, x, y));
    }

    fn button(&mut self, btn: Button, pressed: bool) {
        self.calls.push(InputCall::Button(btn, pressed));
    }

    fn axis(&mut self, dx: f64, dy: f64) {
        self.calls.push(InputCall::Axis(dx, dy));
    }

    fn axis_stop(&mut self) {
        self.calls.push(InputCall::AxisStop);
    }
}

/// A fake overlay and a fake input behind one value, for code that takes a [`crate::Desktop`].
#[derive(Debug, Default)]
pub struct FakeDesktop {
    pub overlay: FakeOverlay,
    pub input: FakeInput,
    pub system: FakeSystem,
}

impl FakeDesktop {
    pub fn new(outputs: Vec<OutputInfo>) -> Self {
        Self {
            overlay: FakeOverlay::new(outputs),
            input: FakeInput::default(),
            system: FakeSystem::default(),
        }
    }
}

impl Overlay for FakeDesktop {
    fn outputs(&self) -> Vec<OutputInfo> {
        self.overlay.outputs()
    }

    fn draw(&mut self, output: OutputId, list: &DisplayList) -> Result<(), PlatformError> {
        self.overlay.draw(output, list)
    }

    fn clear(&mut self, output: OutputId) {
        self.overlay.clear(output);
    }
}

impl Input for FakeDesktop {
    fn keymap(&mut self, map: &crate::typing::Keymap) -> Result<Duration, PlatformError> {
        self.input.keymap(map)
    }
    fn key(&mut self, code: u32, pressed: bool) {
        self.input.key(code, pressed);
    }
    fn modifiers(&mut self, mask: u32) {
        self.input.modifiers(mask);
    }

    fn pointer_abs(&mut self, output: OutputId, x: f64, y: f64) {
        self.input.pointer_abs(output, x, y);
    }

    fn button(&mut self, btn: Button, pressed: bool) {
        self.input.button(btn, pressed);
    }

    fn axis(&mut self, dx: f64, dy: f64) {
        self.input.axis(dx, dy);
    }

    fn axis_stop(&mut self) {
        self.input.axis_stop();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SystemCall {
    ClipboardGet(u64),
    ClipboardSet(Option<Clip>),
    ClipboardKeep(u64),
    ClipboardRestore,
    Capture(u64, OutputId, Option<Rect>),
    Windows,
    Focus(String),
}

/// Canned desktop state. Captures return the supplied image as-is, regardless of region.
#[derive(Debug)]
pub struct FakeSystem {
    pub features: Features,
    pub calls: Vec<SystemCall>,
    pub clipboard: Option<Clip>,
    pub kept: Option<Option<Clip>>,
    /// What [`System::clipboard_fetches`] says.
    pub fetches: Option<u64>,
    pub windows: Vec<Window>,
    pub focused_output: Option<String>,
    pub capture: Option<Arc<ImageData>>,
    pub replies: Vec<(u64, Result<SystemReply, PlatformError>)>,
}

impl Default for FakeSystem {
    fn default() -> Self {
        Self {
            features: Features {
                pointer_absolute: true,
                overlay: true,
                keyboard_unicode: true,
                clipboard: true,
                capture_region: true,
                windows_geometry: true,
                windows_focus: true,
            },
            calls: Vec::new(),
            clipboard: None,
            kept: None,
            fetches: Some(0),
            focused_output: None,
            windows: Vec::new(),
            capture: None,
            replies: Vec::new(),
        }
    }
}

impl System for FakeDesktop {
    fn features(&self) -> Features {
        self.system.features
    }
    fn clipboard_get(&mut self, token: u64) -> Result<(), PlatformError> {
        self.system.calls.push(SystemCall::ClipboardGet(token));
        self.system.replies.push((
            token,
            Ok(SystemReply::Clipboard(self.system.clipboard.clone())),
        ));
        Ok(())
    }
    fn clipboard_set(&mut self, clip: Option<Clip>) -> Result<(), PlatformError> {
        self.system
            .calls
            .push(SystemCall::ClipboardSet(clip.clone()));
        self.system.clipboard = clip;
        Ok(())
    }
    fn clipboard_keep(&mut self, token: u64) -> Result<(), PlatformError> {
        self.system.calls.push(SystemCall::ClipboardKeep(token));
        self.system.kept = Some(self.system.clipboard.clone());
        self.system.replies.push((token, Ok(SystemReply::Kept)));
        Ok(())
    }
    fn clipboard_restore(&mut self) -> Result<(), PlatformError> {
        self.system.calls.push(SystemCall::ClipboardRestore);
        if let Some(kept) = self.system.kept.take() {
            self.system.clipboard = kept;
        }
        Ok(())
    }
    fn clipboard_fetches(&self) -> Option<u64> {
        self.system.fetches
    }
    fn capture(
        &mut self,
        token: u64,
        output: OutputId,
        rect: Option<Rect>,
    ) -> Result<(), PlatformError> {
        self.system
            .calls
            .push(SystemCall::Capture(token, output, rect));
        let result = self
            .system
            .capture
            .clone()
            .map(SystemReply::Capture)
            .ok_or(PlatformError::Unsupported("screen capture"));
        self.system.replies.push((token, result));
        Ok(())
    }
    fn windows(&mut self) -> Result<Vec<Window>, PlatformError> {
        self.system.calls.push(SystemCall::Windows);
        Ok(self.system.windows.clone())
    }
    fn focus(&mut self, window: &str) -> Result<(), PlatformError> {
        self.system.calls.push(SystemCall::Focus(window.into()));
        let windows = &mut self.system.windows;
        let index = windows
            .iter()
            .position(|w| w.id == window)
            .ok_or_else(|| PlatformError::Wayland("unknown window".into()))?;
        windows[..=index].rotate_right(1);
        for w in windows {
            w.focused = w.id == window;
        }
        Ok(())
    }
    fn focused_output(&self) -> Option<String> {
        self.system.focused_output.clone()
    }
    fn take_replies(&mut self) -> Vec<(u64, Result<SystemReply, PlatformError>)> {
        std::mem::take(&mut self.system.replies)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Prim, Rect};

    fn output(id: u32) -> OutputInfo {
        OutputInfo {
            id: OutputId(id),
            name: format!("DP-{id}"),
            logical_rect: Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            scale: 1.0,
            physical_mm: [0, 0],
        }
    }

    #[test]
    fn overlay_records_draws_and_clears_on_known_outputs() {
        let mut overlay = FakeOverlay::new(vec![output(1)]);
        let list = DisplayList(vec![Prim::Dot {
            at: [10.0, 20.0],
            radius: 4.0,
            rgba: [0.0, 1.0, 0.0, 1.0],
        }]);
        overlay.draw(OutputId(1), &list).unwrap();
        overlay.clear(OutputId(1));
        assert_eq!(
            overlay.calls,
            vec![
                OverlayCall::Draw(OutputId(1), list),
                OverlayCall::Clear(OutputId(1))
            ]
        );
    }

    #[test]
    fn overlay_rejects_draws_on_unknown_outputs() {
        let mut overlay = FakeOverlay::new(vec![output(1)]);
        let err = overlay
            .draw(OutputId(2), &DisplayList::default())
            .unwrap_err();
        assert!(matches!(err, PlatformError::UnknownOutput(OutputId(2))));
        overlay.clear(OutputId(2));
        assert!(overlay.calls.is_empty());
    }

    #[test]
    fn input_tracks_held_buttons() {
        let mut input = FakeInput::default();
        input.button(Button::Left, true);
        input.button(Button::Right, true);
        input.button(Button::Left, false);
        assert_eq!(input.held(), vec![Button::Right]);
        input.button(Button::Right, false);
        assert!(input.held().is_empty());
    }

    #[test]
    fn input_records_calls_in_order() {
        let mut input = FakeInput::default();
        input.pointer_abs(OutputId(1), 5.0, 6.0);
        input.axis(0.0, -3.0);
        input.axis_stop();
        assert_eq!(
            input.calls,
            vec![
                InputCall::PointerAbs(OutputId(1), 5.0, 6.0),
                InputCall::Axis(0.0, -3.0),
                InputCall::AxisStop
            ]
        );
    }

    #[test]
    fn desktop_records_keys_and_returns_each_answer_once() {
        let mut desktop = FakeDesktop::new(vec![output(1)]);
        desktop
            .keymap(&crate::typing::Keymap {
                xkb: "map".into(),
                ..Default::default()
            })
            .unwrap();
        desktop.key(29, true);
        desktop.modifiers(4);
        assert_eq!(
            desktop.input.calls,
            [
                InputCall::Keymap("map".into()),
                InputCall::Key(29, true),
                InputCall::Modifiers(4)
            ]
        );
        desktop.system.windows.push(Window {
            id: "a".into(),
            ..Window::default()
        });
        desktop.focus("a").unwrap();
        assert!(desktop.windows().unwrap()[0].focused);
        desktop
            .clipboard_set(Some(Clip::Text("hi".into())))
            .unwrap();
        desktop.clipboard_get(7).unwrap();
        desktop.capture(8, OutputId(1), None).unwrap();
        assert!(
            matches!(desktop.take_replies().as_slice(),[(7,Ok(SystemReply::Clipboard(Some(Clip::Text(s))))),(8,Err(_))] if s=="hi")
        );
        assert!(desktop.take_replies().is_empty());
        assert_eq!(
            desktop.system.calls.last(),
            Some(&SystemCall::Capture(8, OutputId(1), None))
        );
    }
}
