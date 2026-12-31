//! Nothing stays pressed.
//!
//! Every button and key press that reaches the desktop is recorded here, and
//! [`Guarded::release_all`] lifts each one. The daemon calls it on sleep, pause, reload, tracker
//! loss, `shutdown`, SIGTERM/SIGINT and after a caught panic; `Drop` does it too. Only SIGKILL
//! escapes (see `docs/m1-results.md`).

use std::{collections::BTreeSet, time::Duration};

use handos_model::command::{Clip, Window};
use handos_platform::{
    Button, DisplayList, Features, Input, OutputId, OutputInfo, Overlay, PlatformError, Rect,
    System, SystemReply,
};

const BUTTONS: [Button; 3] = [Button::Left, Button::Right, Button::Middle];

pub struct Guarded<D: Input> {
    inner: D,
    buttons: [bool; 3],
    keys: BTreeSet<u32>,
}

impl<D: Input> Guarded<D> {
    pub fn new(inner: D) -> Self {
        Self {
            inner,
            buttons: [false; 3],
            keys: BTreeSet::new(),
        }
    }

    pub fn inner(&self) -> &D {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut D {
        &mut self.inner
    }

    pub fn is_clear(&self) -> bool {
        self.buttons == [false; 3] && self.keys.is_empty()
    }

    /// Lifts every button and key still down and flushes, so the release reaches the compositor
    /// even when no loop iteration follows.
    pub fn release_all(&mut self) {
        if self.is_clear() {
            return;
        }
        for (i, btn) in BUTTONS.into_iter().enumerate() {
            if std::mem::take(&mut self.buttons[i]) {
                tracing::debug!(?btn, "releasing a held button");
                self.inner.button(btn, false);
            }
        }
        if !self.keys.is_empty() {
            for code in std::mem::take(&mut self.keys) {
                tracing::debug!(code, "releasing a held key");
                self.inner.key(code, false);
            }
            self.inner.modifiers(0);
        }
        if let Err(err) = self.inner.flush() {
            tracing::warn!(%err, "could not flush the release");
        }
    }
}

fn slot(btn: Button) -> usize {
    match btn {
        Button::Left => 0,
        Button::Right => 1,
        Button::Middle => 2,
    }
}

impl<D: Input> Input for Guarded<D> {
    fn pointer_abs(&mut self, output: OutputId, x: f64, y: f64) {
        self.inner.pointer_abs(output, x, y);
    }

    fn button(&mut self, btn: Button, pressed: bool) {
        self.buttons[slot(btn)] = pressed;
        self.inner.button(btn, pressed);
    }

    fn axis(&mut self, dx: f64, dy: f64) {
        self.inner.axis(dx, dy);
    }

    fn axis_stop(&mut self) {
        self.inner.axis_stop();
    }

    fn flush(&mut self) -> Result<(), PlatformError> {
        self.inner.flush()
    }

    fn text_keymap_capacity(&self) -> Option<usize> {
        self.inner.text_keymap_capacity()
    }

    fn keymap(&mut self, map: &handos_platform::typing::Keymap) -> Result<Duration, PlatformError> {
        self.inner.keymap(map)
    }

    fn key(&mut self, code: u32, pressed: bool) {
        if pressed {
            self.keys.insert(code);
        } else {
            self.keys.remove(&code);
        }
        self.inner.key(code, pressed);
    }

    fn modifiers(&mut self, depressed: u32) {
        self.inner.modifiers(depressed);
    }
}

impl<D: Input + Overlay> Overlay for Guarded<D> {
    fn outputs(&self) -> Vec<OutputInfo> {
        self.inner.outputs()
    }

    fn draw(&mut self, output: OutputId, list: &DisplayList) -> Result<(), PlatformError> {
        self.inner.draw(output, list)
    }

    fn clear(&mut self, output: OutputId) {
        self.inner.clear(output);
    }
}

impl<D: Input + System> System for Guarded<D> {
    fn features(&self) -> Features {
        self.inner.features()
    }

    fn clipboard_get(&mut self, token: u64) -> Result<(), PlatformError> {
        self.inner.clipboard_get(token)
    }

    fn clipboard_set(&mut self, clip: Option<Clip>) -> Result<(), PlatformError> {
        self.inner.clipboard_set(clip)
    }

    fn clipboard_keep(&mut self, token: u64) -> Result<(), PlatformError> {
        self.inner.clipboard_keep(token)
    }

    fn clipboard_restore(&mut self) -> Result<(), PlatformError> {
        self.inner.clipboard_restore()
    }

    fn clipboard_fetches(&self) -> Option<u64> {
        self.inner.clipboard_fetches()
    }

    fn capture(
        &mut self,
        token: u64,
        output: OutputId,
        rect: Option<Rect>,
    ) -> Result<(), PlatformError> {
        self.inner.capture(token, output, rect)
    }

    fn windows(&mut self) -> Result<Vec<Window>, PlatformError> {
        self.inner.windows()
    }

    fn focus(&mut self, window: &str) -> Result<(), PlatformError> {
        self.inner.focus(window)
    }

    fn focused_output(&self) -> Option<String> {
        self.inner.focused_output()
    }

    fn take_replies(&mut self) -> Vec<(u64, Result<SystemReply, PlatformError>)> {
        self.inner.take_replies()
    }
}

impl<D: Input> Drop for Guarded<D> {
    fn drop(&mut self) {
        self.release_all();
    }
}

#[cfg(test)]
mod tests {
    use handos_platform::fake::{FakeInput, InputCall};

    use super::*;

    /// Records into a shared log so the calls stay visible after `Drop`.
    #[derive(Default, Clone)]
    struct Shared(std::rc::Rc<std::cell::RefCell<FakeInput>>);

    impl Input for Shared {
        fn pointer_abs(&mut self, output: OutputId, x: f64, y: f64) {
            self.0.borrow_mut().pointer_abs(output, x, y);
        }
        fn button(&mut self, btn: Button, pressed: bool) {
            self.0.borrow_mut().button(btn, pressed);
        }
        fn axis(&mut self, dx: f64, dy: f64) {
            self.0.borrow_mut().axis(dx, dy);
        }
        fn axis_stop(&mut self) {
            self.0.borrow_mut().axis_stop();
        }
    }

    #[test]
    fn release_all_lifts_only_what_is_down() {
        let mut guard = Guarded::new(FakeInput::default());
        guard.button(Button::Left, true);
        guard.button(Button::Right, true);
        guard.button(Button::Right, false);
        assert!(!guard.is_clear());
        guard.release_all();
        assert!(guard.is_clear());
        assert!(guard.inner().held().is_empty());
        let n = guard.inner().calls.len();
        guard.release_all();
        assert_eq!(guard.inner().calls.len(), n, "nothing more to release");
    }

    #[test]
    fn dropping_the_guard_releases_a_held_button() {
        let log = Shared::default();
        {
            let mut guard = Guarded::new(log.clone());
            guard.button(Button::Left, true);
        }
        assert_eq!(
            log.0.borrow().calls.last(),
            Some(&InputCall::Button(Button::Left, false))
        );
        assert!(log.0.borrow().held().is_empty());
    }
}
