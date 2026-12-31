//! XTEST pointer events, wheel quantisation, and temporary keyboard mappings.

use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

use handos_platform::{Button, Input, OutputId, PlatformError, typing::Keymap};
use x11rb::{
    CURRENT_TIME,
    connection::Connection,
    protocol::{
        xkb::{ConnectionExt as _, Group, ID},
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, KEY_PRESS_EVENT,
            KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT, ModMask, Window,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use crate::{X11, error};

/// Programs need so long to hear of a keycode's new symbol.
const MAP_DELAY: Duration = Duration::from_millis(30);
/// Programs look up a key when they get to it. Until then its keycode has to keep its symbol.
const RESTORE_AFTER: Duration = Duration::from_millis(400);
const WHEEL_PIXELS: f64 = 40.0;

pub(crate) struct ServerMap {
    first: u8,
    width: usize,
    symbols: Vec<u32>,
}

impl ServerMap {
    pub(crate) fn read(conn: &RustConnection) -> Result<Self, PlatformError> {
        let setup = conn.setup();
        let first = setup.min_keycode;
        let count = setup
            .max_keycode
            .checked_sub(first)
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| error("X11 server reported an invalid keycode range"))?;
        let map = conn
            .get_keyboard_mapping(first, count)
            .map_err(error)?
            .reply()
            .map_err(error)?;
        let width = usize::from(map.keysyms_per_keycode);
        if width == 0 {
            return Err(error("X11 server has an empty keyboard map"));
        }
        Ok(Self {
            first,
            width,
            symbols: map.keysyms,
        })
    }

    fn rows(&self) -> impl Iterator<Item = (u8, &[u32])> {
        (self.first..=u8::MAX).zip(self.symbols.chunks_exact(self.width))
    }

    pub(crate) fn free(&self) -> impl Iterator<Item = u8> + '_ {
        self.rows()
            .filter(|(_, row)| row.iter().all(|&s| s == 0))
            .map(|(code, _)| code)
    }

    fn find(&self, symbols: &[u32]) -> Option<u8> {
        self.rows()
            .find(|(_, row)| row.starts_with(symbols))
            .map(|(code, _)| code)
    }
}

/// Caps Lock and the layout.
type Locks = (bool, Group);
const NO_LOCKS: Locks = (false, Group::M1);

struct KeySpec {
    symbols: Vec<u32>,
    code: Option<u8>,
}

/// What a keycode without symbols of its own stands for at the moment.
struct Lent {
    symbols: Vec<u32>,
    used: Instant,
}

enum Next {
    Map(Keymap),
    Press(u32, Option<[u8; 32]>),
    Release(u32),
}

pub(crate) struct State {
    server: ServerMap,
    specs: BTreeMap<u32, KeySpec>,
    /// The keys are for text and not for shortcuts.
    text: bool,
    lent: BTreeMap<u8, Lent>,
    pressed: BTreeMap<u32, (u8, bool)>,
    buttons: [bool; 3],
    pending: VecDeque<Next>,
    map_refresh: bool,
    ready: Option<Instant>,
    restore: Option<Instant>,
    has_xkb: bool,
    /// What the user has set, while text is typed.
    locks: Option<Locks>,
    wheel: [f64; 2],
}

impl State {
    pub(crate) fn new(conn: &RustConnection) -> Result<Self, PlatformError> {
        let xkb = conn.xkb_use_extension(1, 0);
        Ok(Self {
            server: ServerMap::read(conn)?,
            specs: BTreeMap::new(),
            text: false,
            lent: BTreeMap::new(),
            pressed: BTreeMap::new(),
            buttons: [false; 3],
            pending: VecDeque::new(),
            map_refresh: false,
            ready: None,
            restore: None,
            has_xkb: xkb.is_ok_and(|xkb| xkb.reply().is_ok_and(|xkb| xkb.supported)),
            locks: None,
            wheel: [0.0; 2],
        })
    }

    pub(crate) fn text_keymap_capacity(&self) -> usize {
        self.server.free().count()
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.ready.into_iter().chain(self.restore).min()
    }

    pub(crate) fn dispatch(
        &mut self,
        conn: &RustConnection,
        root: Window,
        invalid: bool,
    ) -> Result<(), PlatformError> {
        self.map_refresh |= invalid;
        let now = Instant::now();
        if self.ready.is_some_and(|t| t > now) {
            return Ok(());
        }
        self.ready = None;
        while let Some(step) = self.pending.pop_front() {
            match step {
                Next::Map(map) => {
                    let wait = self.install(conn, &map, now)?;
                    if wait.is_some() {
                        self.pending.push_front(Next::Map(map));
                    }
                    self.ready = wait.or(Some(now + MAP_DELAY));
                    break;
                }
                Next::Press(code, physical) => {
                    let Some(spec) = self.specs.get(&code) else {
                        continue;
                    };
                    if self.pressed.contains_key(&code) {
                        continue;
                    }
                    let Some(key) = spec.code else {
                        let Some(&(from, key)) = self.spare(&[]).first() else {
                            tracing::warn!(code, "the keyboard has no such key and none to spare");
                            continue;
                        };
                        let wait = from.filter(|&from| from > now);
                        if wait.is_none() {
                            self.lend(conn, key, code, now)?;
                        }
                        self.pending.push_front(Next::Press(code, physical));
                        self.ready = wait.or(Some(now + MAP_DELAY));
                        break;
                    };
                    // A physically held Control key already contributes its modifier to Ctrl+V.
                    // Only release keys that handOs actually pressed.
                    let already_down = physical
                        .is_some_and(|map| map[usize::from(key / 8)] & (1 << (key % 8)) != 0);
                    if self.text {
                        self.lock(conn)?;
                    }
                    if !already_down {
                        fake(conn, root, KEY_PRESS_EVENT, key, 0, 0)?;
                    }
                    self.pressed.insert(code, (key, !already_down));
                    self.restore = None;
                }
                Next::Release(code) => {
                    if let Some((key, owned)) = self.pressed.remove(&code) {
                        if owned {
                            fake(conn, root, KEY_RELEASE_EVENT, key, 0, 0)?;
                        }
                        if let Some(lent) = self.lent.get_mut(&key) {
                            lent.used = now;
                        }
                        if self.pressed.is_empty() {
                            self.restore = Some(now + RESTORE_AFTER);
                        }
                    }
                }
            }
        }
        if self.restore.is_some_and(|due| now >= due) && self.ready.is_none() {
            self.give_back(conn)?;
        }
        Ok(())
    }

    fn refresh(&mut self, conn: &RustConnection) -> Result<(), PlatformError> {
        if self.map_refresh && self.lent.is_empty() {
            self.server = ServerMap::read(conn)?;
            self.map_refresh = false;
        }
        Ok(())
    }

    /// Gives the keys of `map` their keycodes. When a text needs some that the last one used, this
    /// does nothing yet but says from when on it can have them.
    fn install(
        &mut self,
        conn: &RustConnection,
        map: &Keymap,
        now: Instant,
    ) -> Result<Option<Instant>, PlatformError> {
        self.refresh(conn)?;
        let keycode = |symbols: &[u32]| {
            let lent = || self.lent.iter().find(|(_, lent)| lent.symbols == symbols);
            self.server
                .find(symbols)
                .or_else(|| lent().map(|(&key, _)| key))
        };
        let specs: BTreeMap<u32, KeySpec> = map
            .keys
            .iter()
            .map(|(code, names)| (*code, symbols(names)))
            .filter(|(_, symbols)| symbols.first().is_some_and(|&s| s != 0))
            .map(|(code, symbols)| {
                let key = keycode(&symbols);
                (code, KeySpec { code: key, symbols })
            })
            .collect();
        if !map.text {
            (self.specs, self.text) = (specs, false);
            self.unlock(conn)?;
            return Ok(None);
        }
        let missing = specs.iter().filter(|(_, spec)| spec.code.is_none());
        let missing: Vec<u32> = missing.map(|(&code, _)| code).collect();
        let wanted: Vec<u8> = specs.values().filter_map(|spec| spec.code).collect();
        let mut spare = self.spare(&wanted);
        spare.truncate(missing.len());
        if let Some(&(Some(from), _)) = spare.last()
            && from > now
        {
            return Ok(Some(from));
        }
        (self.specs, self.text) = (specs, true);
        for (code, (_, key)) in missing.into_iter().zip(spare) {
            self.lend(conn, key, code, now)?;
        }
        self.restore = Some(now + RESTORE_AFTER);
        Ok(None)
    }

    /// The keycodes that can get other symbols, and from when on, the soonest first. Programs
    /// look up a key when they get to it, so the ones that were just used have to wait.
    fn spare(&self, wanted: &[u8]) -> Vec<(Option<Instant>, u8)> {
        let held = |key| self.pressed.values().any(|&(held, _)| held == key);
        let from = |key| Some(self.lent.get(&key)?.used + RESTORE_AFTER);
        let mut spare: Vec<_> = self
            .server
            .free()
            .filter(|key| !held(*key) && !wanted.contains(key))
            .map(|key| (from(key), key))
            .collect();
        spare.sort();
        spare
    }

    fn lend(
        &mut self,
        conn: &RustConnection,
        key: u8,
        code: u32,
        now: Instant,
    ) -> Result<(), PlatformError> {
        self.forget(key);
        let Some(spec) = self.specs.get_mut(&code) else {
            return Ok(());
        };
        spec.code = Some(key);
        let mut symbols = spec.symbols.clone();
        if symbols.len() == 1 {
            symbols.push(symbols[0]);
        }
        symbols.resize(self.server.width.max(symbols.len()), 0);
        conn.change_keyboard_mapping(1, key, symbols.len() as u8, &symbols)
            .map_err(error)?;
        let symbols = spec.symbols.clone();
        self.lent.insert(key, Lent { symbols, used: now });
        Ok(())
    }

    fn forget(&mut self, key: u8) {
        for spec in self.specs.values_mut() {
            spec.code = spec.code.filter(|&code| code != key);
        }
    }

    fn give_back(&mut self, conn: &RustConnection) -> Result<(), PlatformError> {
        let empty = vec![0; self.server.width];
        for key in std::mem::take(&mut self.lent).into_keys() {
            conn.change_keyboard_mapping(1, key, self.server.width as u8, &empty)
                .map_err(error)?;
            self.forget(key);
        }
        self.restore = None;
        self.unlock(conn)
    }

    /// Text is typed on the first layout and without Caps Lock, or other letters would arrive.
    fn lock(&mut self, conn: &RustConnection) -> Result<(), PlatformError> {
        if !self.has_xkb || self.locks.is_some() {
            return Ok(());
        }
        let state = conn.xkb_get_state(ID::USE_CORE_KBD.into()).map_err(error)?;
        let state = state.reply().map_err(error)?;
        let locks = (
            state.locked_mods.contains(ModMask::LOCK),
            state.locked_group,
        );
        self.locks = Some(locks);
        if locks != NO_LOCKS {
            set_locks(conn, NO_LOCKS)?;
        }
        Ok(())
    }

    fn unlock(&mut self, conn: &RustConnection) -> Result<(), PlatformError> {
        match self.locks.take() {
            Some(locks) if locks != NO_LOCKS => set_locks(conn, locks),
            _ => Ok(()),
        }
    }

    pub(crate) fn shutdown(&mut self, conn: &RustConnection, root: Window) {
        for (_, (key, owned)) in std::mem::take(&mut self.pressed) {
            if owned {
                let _ = fake(conn, root, KEY_RELEASE_EVENT, key, 0, 0);
            }
        }
        for (i, pressed) in self.buttons.into_iter().enumerate() {
            if pressed {
                let _ = fake(conn, root, BUTTON_RELEASE_EVENT, i as u8 + 1, 0, 0);
            }
        }
        let _ = self.give_back(conn);
        // Wait for the server to process releases before this connection closes.
        let _ = x11rb::wrapper::ConnectionExt::sync(conn);
    }
}

fn symbols(names: &[String]) -> Vec<u32> {
    let named = |name: &String| {
        xkbcommon::xkb::keysym_from_name(name, xkbcommon::xkb::KEYSYM_NO_FLAGS).raw()
    };
    names.iter().map(named).collect()
}

fn set_locks(conn: &RustConnection, (caps, layout): Locks) -> Result<(), PlatformError> {
    let (keyboard, none) = (ID::USE_CORE_KBD.into(), ModMask::default());
    let caps = if caps { ModMask::LOCK } else { none };
    conn.xkb_latch_lock_state(keyboard, ModMask::LOCK, caps, true, layout, none, false, 0)
        .map_err(error)?;
    Ok(())
}

fn fake(
    conn: &RustConnection,
    root: Window,
    event: u8,
    detail: u8,
    x: i16,
    y: i16,
) -> Result<(), PlatformError> {
    conn.xtest_fake_input(event, detail, CURRENT_TIME, root, x, y, 0)
        .map_err(error)?;
    Ok(())
}

fn wheel(remainder: &mut f64, distance: f64) -> i32 {
    if !distance.is_finite() {
        return 0;
    }
    let distance = *remainder + distance;
    *remainder = distance % WHEEL_PIXELS;
    (distance / WHEEL_PIXELS).clamp(-100.0, 100.0) as i32
}

impl Input for X11 {
    fn pointer_abs(&mut self, output: OutputId, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let Some(surface) = self.outputs.iter().find(|s| s.info.id == output) else {
            return;
        };
        let r = surface.info.logical_rect;
        let x = f64::from(r.x) + x.round().clamp(0.0, f64::from(r.width - 1));
        let y = f64::from(r.y) + y.round().clamp(0.0, f64::from(r.height - 1));
        if let Err(e) = fake(
            &self.conn,
            self.root,
            MOTION_NOTIFY_EVENT,
            0,
            x as i16,
            y as i16,
        ) {
            tracing::trace!(%e, "could not move the X11 pointer");
        }
    }

    fn button(&mut self, btn: Button, pressed: bool) {
        let key = match btn {
            Button::Left => 1,
            Button::Middle => 2,
            Button::Right => 3,
        };
        let state = &mut self.input.buttons[key as usize - 1];
        if pressed == *state {
            return;
        }
        let event = if pressed {
            BUTTON_PRESS_EVENT
        } else {
            BUTTON_RELEASE_EVENT
        };
        match fake(&self.conn, self.root, event, key, 0, 0) {
            Ok(()) => *state = pressed,
            Err(e) => tracing::trace!(%e, "could not send an X11 button"),
        }
    }

    fn axis(&mut self, dx: f64, dy: f64) {
        for (axis, distance) in [dy, dx].into_iter().enumerate() {
            let clicks = wheel(&mut self.input.wheel[axis], distance);
            let button = 4 + 2 * axis as u8 + u8::from(clicks > 0);
            for _ in 0..clicks.abs() {
                for event in [BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT] {
                    if let Err(e) = fake(&self.conn, self.root, event, button, 0, 0) {
                        tracing::trace!(%e, "could not send an X11 wheel click");
                        return;
                    }
                }
            }
        }
    }

    fn axis_stop(&mut self) {
        self.input.wheel = [0.0; 2];
    }

    fn flush(&mut self) -> Result<(), PlatformError> {
        self.conn.flush().map_err(error)
    }

    fn text_keymap_capacity(&self) -> Option<usize> {
        Some(self.input.text_keymap_capacity())
    }

    fn keymap(&mut self, map: &Keymap) -> Result<Duration, PlatformError> {
        let input = &mut self.input;
        input.refresh(&self.conn)?;
        let known = |names: &[String]| input.server.find(&symbols(names)).is_some();
        if map.text
            && input.text_keymap_capacity() == 0
            && !map.keys.iter().all(|(_, names)| known(names))
        {
            return Err(error("no keycode is free for letters the keyboard lacks"));
        }
        input.pending.push_back(Next::Map(map.clone()));
        input.dispatch(&self.conn, self.root, false)?;
        let waits = matches!(input.pending.back(), Some(Next::Map(_)));
        Ok(input.ready.filter(|_| waits).map_or(Duration::ZERO, |due| {
            due.saturating_duration_since(Instant::now())
        }))
    }

    fn key(&mut self, code: u32, pressed: bool) {
        let event = if pressed {
            let physical = handos_model::keys::modifier(code).and_then(|_| {
                self.conn
                    .query_keymap()
                    .ok()?
                    .reply()
                    .ok()
                    .map(|map| map.keys)
            });
            Next::Press(code, physical)
        } else {
            Next::Release(code)
        };
        self.input.pending.push_back(event);
        if let Err(e) = self.input.dispatch(&self.conn, self.root, false) {
            tracing::trace!(%e, "could not send an X11 key");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_accumulates_and_cancels_fractional_clicks() {
        let mut remainder = 0.0;
        assert_eq!(wheel(&mut remainder, 28.0), 0);
        assert_eq!(wheel(&mut remainder, -10.0), 0);
        assert_eq!(wheel(&mut remainder, 64.0), 2);
        assert_eq!(wheel(&mut remainder, f64::NAN), 0);
        assert_eq!(remainder, 2.0);
    }

    #[test]
    fn keysyms_match_in_level_order() {
        let map = ServerMap {
            first: 8,
            width: 2,
            symbols: vec![0, 0, 65, 97, 97, 65],
        };
        assert_eq!(map.find(&[97, 65]), Some(10));
        assert_eq!(map.find(&[65, 97]), Some(9));
        assert_eq!(map.find(&[97, 97]), None);
        assert_eq!(map.free().collect::<Vec<_>>(), [8]);
    }
}
