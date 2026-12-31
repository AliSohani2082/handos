//! EWMH window order, client rectangles and focus.

use handos_model::command::Window;
use handos_platform::{PlatformError, Rect};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::xproto::{
        Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, MapState,
        Window as XWindow,
    },
    rust_connection::RustConnection,
};

use crate::{Atoms, X11, error};

pub(crate) fn cardinals(
    conn: &RustConnection,
    window: XWindow,
    property: Atom,
    kind: AtomEnum,
    limit: u32,
) -> Result<Vec<u32>, PlatformError> {
    let reply = conn
        .get_property(false, window, property, kind, 0, limit)
        .map_err(error)?
        .reply()
        .map_err(error)?;
    Ok(reply.value32().map(Iterator::collect).unwrap_or_default())
}

pub(crate) fn has_ewmh(conn: &RustConnection, root: XWindow, atoms: &Atoms) -> bool {
    cardinals(conn, root, atoms._NET_SUPPORTED, AtomEnum::ATOM, 4096).is_ok_and(|supported| {
        supported.contains(&atoms._NET_CLIENT_LIST_STACKING)
            && supported.contains(&atoms._NET_ACTIVE_WINDOW)
    })
}

fn active_window(conn: &RustConnection, root: XWindow, atoms: &Atoms) -> Option<XWindow> {
    cardinals(conn, root, atoms._NET_ACTIVE_WINDOW, AtomEnum::WINDOW, 1)
        .ok()?
        .into_iter()
        .next()
        .filter(|&window| window != NONE)
}

fn window_rect(
    conn: &RustConnection,
    root: XWindow,
    atoms: &Atoms,
    window: XWindow,
) -> Result<Rect, PlatformError> {
    let geometry = conn.get_geometry(window).map_err(error)?;
    let location = conn
        .translate_coordinates(window, root, 0, 0)
        .map_err(error)?;
    let gtk = conn
        .get_property(
            false,
            window,
            atoms._GTK_FRAME_EXTENTS,
            AtomEnum::CARDINAL,
            0,
            4,
        )
        .map_err(error)?;
    let geometry = geometry.reply().map_err(error)?;
    let location = location.reply().map_err(error)?;
    let gtk = gtk.reply().map_err(error)?;
    let mut rect = Rect {
        x: i32::from(location.dst_x),
        y: i32::from(location.dst_y),
        width: i32::from(geometry.width),
        height: i32::from(geometry.height),
    };
    // Translation already excludes the WM frame. GTK's invisible shadow and resize
    // handles sit inside its X window, so trim those before measuring its visible area.
    let trim: Option<[u32; 4]> = gtk
        .value32()
        .and_then(|v| v.collect::<Vec<_>>().try_into().ok());
    if let Some([l, r, t, b]) = trim {
        let [l, r, t, b] = [l, r, t, b].map(|n: u32| n.min(i32::MAX as u32) as i32);
        if l.saturating_add(r) < rect.width && t.saturating_add(b) < rect.height {
            rect.x += l;
            rect.y += t;
            rect.width -= l + r;
            rect.height -= t + b;
        }
    }
    Ok(rect)
}

pub(crate) fn active_rect(conn: &RustConnection, root: XWindow, atoms: &Atoms) -> Option<Rect> {
    active_window(conn, root, atoms).and_then(|window| window_rect(conn, root, atoms, window).ok())
}

impl X11 {
    pub(crate) fn output_at(&self, x: i32, y: i32) -> Option<String> {
        self.outputs
            .iter()
            .find(|surface| {
                let r = surface.info.logical_rect;
                (r.x..r.x + r.width).contains(&x) && (r.y..r.y + r.height).contains(&y)
            })
            .map(|surface| surface.info.name.clone())
    }

    pub(crate) fn output_for_rect(&self, rect: Rect) -> Option<String> {
        self.outputs
            .iter()
            .map(|surface| (overlap(rect, surface.info.logical_rect), &surface.info.name))
            .filter(|(area, _)| *area > 0)
            .max_by_key(|(area, _)| *area)
            .map(|(_, name)| name.clone())
    }

    pub(crate) fn list_windows(&self) -> Result<Vec<Window>, PlatformError> {
        let active = active_window(&self.conn, self.root, &self.atoms);
        let desktop = cardinals(
            &self.conn,
            self.root,
            self.atoms._NET_CURRENT_DESKTOP,
            AtomEnum::CARDINAL,
            1,
        )?
        .first()
        .copied()
        .unwrap_or(0);
        let stack = cardinals(
            &self.conn,
            self.root,
            self.atoms._NET_CLIENT_LIST_STACKING,
            AtomEnum::WINDOW,
            65_536,
        )?;
        Ok(stack
            .into_iter()
            .rev()
            .filter_map(|window| self.window(window, desktop, active).ok().flatten())
            .collect())
    }

    fn window(
        &self,
        window: XWindow,
        desktop: u32,
        active: Option<XWindow>,
    ) -> Result<Option<Window>, PlatformError> {
        let attributes = self.conn.get_window_attributes(window).map_err(error)?;
        let on = self
            .conn
            .get_property(
                false,
                window,
                self.atoms._NET_WM_DESKTOP,
                AtomEnum::CARDINAL,
                0,
                1,
            )
            .map_err(error)?;
        let state = self
            .conn
            .get_property(
                false,
                window,
                self.atoms._NET_WM_STATE,
                AtomEnum::ATOM,
                0,
                128,
            )
            .map_err(error)?;
        let attributes = attributes.reply().map_err(error)?;
        let on = on
            .reply()
            .map_err(error)?
            .value32()
            .and_then(|mut it| it.next());
        let state = state.reply().map_err(error)?;
        let hidden = state
            .value32()
            .is_some_and(|mut items| items.any(|a| a == self.atoms._NET_WM_STATE_HIDDEN));
        if attributes.map_state != MapState::VIEWABLE || !visible(on, desktop, hidden) {
            return Ok(None);
        }

        let name = self
            .conn
            .get_property(
                false,
                window,
                self.atoms._NET_WM_NAME,
                self.atoms.UTF8_STRING,
                0,
                4096,
            )
            .map_err(error)?;
        let class = self
            .conn
            .get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 1024)
            .map_err(error)?;
        let rect = window_rect(&self.conn, self.root, &self.atoms, window)?;
        let mut name = name.reply().map_err(error)?.value;
        if name.is_empty() {
            name = self
                .conn
                .get_property(false, window, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 4096)
                .map_err(error)?
                .reply()
                .map_err(error)?
                .value;
        }
        let class = class.reply().map_err(error)?.value;
        let mut names = class.split(|b| *b == 0).filter(|name| !name.is_empty());
        let instance = names.next().unwrap_or_default();
        let app = names.next().unwrap_or(instance);
        Ok(Some(Window {
            id: format!("0x{window:x}"),
            title: String::from_utf8_lossy(&name).into_owned(),
            app: String::from_utf8_lossy(app).into_owned(),
            rect: [
                rect.x as f32,
                rect.y as f32,
                rect.width as f32,
                rect.height as f32,
            ],
            output: self.output_for_rect(rect).unwrap_or_default(),
            focused: active == Some(window),
        }))
    }

    pub(crate) fn focus_window(&self, id: &str) -> Result<(), PlatformError> {
        let window = id
            .strip_prefix("0x")
            .and_then(|id| u32::from_str_radix(id, 16).ok())
            .filter(|&w| w != NONE)
            .ok_or_else(|| error("invalid X11 window ID"))?;
        self.conn
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT,
                ClientMessageEvent::new(
                    32,
                    window,
                    self.atoms._NET_ACTIVE_WINDOW,
                    [
                        2,
                        CURRENT_TIME,
                        active_window(&self.conn, self.root, &self.atoms).unwrap_or(NONE),
                        0,
                        0,
                    ],
                ),
            )
            .map_err(error)?;
        self.conn.flush().map_err(error)
    }
}

fn visible(on: Option<u32>, desktop: u32, hidden: bool) -> bool {
    !hidden && on.is_none_or(|id| id == desktop || id == u32::MAX)
}

fn overlap(a: Rect, b: Rect) -> i64 {
    let w = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
    let h = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
    i64::from(w.max(0)) * i64::from(h.max(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticky_windows_are_visible_but_minimized_windows_are_not() {
        assert!(visible(Some(u32::MAX), 3, false));
        assert!(visible(Some(3), 3, false));
        assert!(!visible(Some(3), 3, true));
        assert!(!visible(Some(1), 3, false));
    }

    #[test]
    fn output_choice_is_based_on_intersection_area() {
        let left = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let right = Rect { x: 100, ..left };
        let window = Rect {
            x: 85,
            y: 10,
            width: 55,
            height: 30,
        };
        assert_eq!(overlap(left, window), 450);
        assert_eq!(overlap(right, window), 1200);
    }
}
