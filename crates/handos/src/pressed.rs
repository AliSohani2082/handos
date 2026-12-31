//! Pressed-set safety at the input boundary (Task D2).
//!
//! The pointer gesture keeps its own pressed set; this is the second line: every button press
//! that reaches the desktop is recorded here, and [`Guarded::release_all`] lifts each one. The
//! daemon calls it on cancel, sleep, pause, tracker loss, `shutdown`, SIGTERM/SIGINT and after a
//! caught panic; `Drop` does it too. Only SIGKILL escapes (see `docs/m1-results.md`).

use handos_platform::{
    Button, DisplayList, Input, OutputId, OutputInfo, Overlay, PlatformError, System,
};

const BUTTONS: [Button; 3] = [Button::Left, Button::Right, Button::Middle];

pub struct Guarded<D: Input> {
    inner: D,
    down: [bool; 3],
}

impl<D: Input> Guarded<D> {
    pub fn new(inner: D) -> Self {
        Self {
            inner,
            down: [false; 3],
        }
    }

    pub fn inner(&self) -> &D {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut D {
        &mut self.inner
    }

    pub fn is_clear(&self) -> bool {
        !self.down.iter().any(|&d| d)
    }

    /// Lifts every button still down and flushes, so the release reaches the compositor even
    /// when no loop iteration follows.
    pub fn release_all(&mut self) {
        let mut released = false;
        for (i, btn) in BUTTONS.into_iter().enumerate() {
            if std::mem::take(&mut self.down[i]) {
                tracing::debug!(?btn, "releasing a held button");
                self.inner.button(btn, false);
                released = true;
            }
        }
        if released && let Err(err) = self.inner.flush() {
            tracing::warn!(%err, "could not flush the button release");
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
        self.down[slot(btn)] = pressed;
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

impl<D: Input> System for Guarded<D> {}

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
