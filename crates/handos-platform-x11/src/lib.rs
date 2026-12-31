//! X11 overlays, XTEST input, and desktop services.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod clipboard;
mod desktop_state;
mod input;
mod overlay;
mod picture;
mod windows;

use std::{
    fmt::Display,
    os::fd::{AsFd, BorrowedFd},
    sync::{Arc, Mutex, mpsc},
    time::Instant,
};

use handos_model::command::{Clip, Window};
use handos_platform::{Features, OutputId, PlatformError, Rect, System, SystemReply};
use handos_render::TextEngine;
use x11rb::{
    NONE,
    connection::{Connection, RequestConnection},
    protocol::{
        Event,
        randr::{ConnectionExt as _, NotifyMask},
        render::{self, ConnectionExt as _},
        shape::ConnectionExt as _,
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::{ConnectionExt as _, EventMask, Window as XWindow},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

x11rb::atom_manager! {
    pub(crate) Atoms: AtomCookies {
        CLIPBOARD, CLIPBOARD_MANAGER, TARGETS, UTF8_STRING, TEXT_UTF8: b"text/plain;charset=utf-8",
        TEXT_PLAIN: b"text/plain", PNG: b"image/png", INCR, HANDOS_SELECTION,
        _NET_ACTIVE_WINDOW, _NET_CLIENT_LIST_STACKING, _NET_WM_DESKTOP,
        _NET_CURRENT_DESKTOP, _NET_WM_NAME, _NET_WM_STATE, _NET_WM_STATE_HIDDEN,
        _GTK_FRAME_EXTENTS, _NET_SUPPORTED,
    }
}

/// Which RandR connector names should get an overlay. Every connected output gets a pointer.
#[derive(Clone, Debug)]
pub enum OverlayOutputs {
    All,
    Named(Vec<String>),
}

impl OverlayOutputs {
    fn includes(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Named(names) => names.iter().any(|entry| entry == name),
        }
    }
}

/// The display capabilities checked by `handos doctor`.
#[derive(Debug)]
pub struct Probe {
    pub compositor: bool,
    pub xtest: bool,
    pub input_shape: bool,
    pub free_keycodes: usize,
}

type Reply = (u64, Result<SystemReply, PlatformError>);
type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
struct Replies {
    sender: mpsc::Sender<Reply>,
    wake: Arc<Mutex<Option<Wake>>>,
}

impl Replies {
    fn send(&self, token: u64, reply: Result<SystemReply, PlatformError>) {
        if self.sender.send((token, reply)).is_ok()
            && let Ok(wake) = self.wake.lock()
            && let Some(wake) = &*wake
        {
            wake();
        }
    }
}

/// Owns the overlay and virtual input for one X screen.
pub struct X11 {
    conn: Arc<RustConnection>,
    root: XWindow,

    atoms: Atoms,
    outputs: Vec<overlay::Output>,
    selected: OverlayOutputs,
    next_output: u32,
    visual: u32,
    colormap: u32,
    compositor: bool,
    text: TextEngine,
    input: input::State,
    clipboard: clipboard::Clipboard,
    pictures: mpsc::Sender<picture::Capture>,
    replies: mpsc::Receiver<Reply>,
    wake: Arc<Mutex<Option<Wake>>>,
    raise_after: Option<Instant>,
    last_raise: Option<Instant>,
    overlay_clear: Option<Instant>,
    /// No picture is painted before.
    rests_until: Option<Instant>,
    focused: Option<String>,
    ewmh: bool,
    desktop_state: desktop_state::DesktopState,
}

fn error(e: impl Display) -> PlatformError {
    PlatformError::X11(e.to_string())
}

fn compositor_atom(conn: &RustConnection, screen: usize) -> Result<u32, PlatformError> {
    let name = format!("_NET_WM_CM_S{screen}");
    Ok(conn
        .intern_atom(false, name.as_bytes())
        .map_err(error)?
        .reply()
        .map_err(error)?
        .atom)
}

fn compositor_running(conn: &RustConnection, atom: u32) -> Result<bool, PlatformError> {
    Ok(conn
        .get_selection_owner(atom)
        .map_err(error)?
        .reply()
        .map_err(error)?
        .owner
        != NONE)
}

/// Connects to `DISPLAY`, unless that is only the guest of a Wayland desktop.
fn open() -> Result<(RustConnection, usize), PlatformError> {
    let (conn, screen) = x11rb::connect(None).map_err(error)?;
    if conn
        .extension_information("XWAYLAND")
        .map_err(error)?
        .is_some()
    {
        return Err(PlatformError::X11(
            "this is XWayland, which reaches only the X11 windows of a Wayland desktop".into(),
        ));
    }
    Ok((conn, screen))
}

/// Inspects the X server without creating any windows or injecting input.
pub fn probe() -> Result<Probe, PlatformError> {
    let (conn, screen) = open()?;
    Ok(Probe {
        compositor: compositor_running(&conn, compositor_atom(&conn, screen)?)?,
        xtest: conn
            .xtest_get_version(2, 2)
            .is_ok_and(|c| c.reply().is_ok()),
        input_shape: conn.shape_query_version().is_ok_and(|c| {
            c.reply()
                .is_ok_and(|v| (v.major_version, v.minor_version) >= (1, 1))
        }),
        free_keycodes: input::ServerMap::read(&conn)?.free().count(),
    })
}

/// Connects to `DISPLAY` and creates a click-through surface on each selected output.
pub fn connect(outputs: OverlayOutputs) -> Result<X11, PlatformError> {
    let (conn, screen) = open()?;
    conn.xtest_get_version(2, 2)
        .map_err(error)?
        .reply()
        .map_err(error)?;
    let v = conn
        .shape_query_version()
        .map_err(error)?
        .reply()
        .map_err(error)?;
    if (v.major_version, v.minor_version) < (1, 1) {
        return Err(PlatformError::Unsupported("SHAPE 1.1 input regions"));
    }
    let randr = conn
        .randr_query_version(1, 3)
        .map_err(error)?
        .reply()
        .map_err(error)?;
    if (randr.major_version, randr.minor_version) < (1, 3) {
        return Err(PlatformError::Unsupported("RandR 1.3 outputs"));
    }

    let root = conn.setup().roots[screen].root;
    // Negotiate BIG-REQUESTS before picture uploads or compositor events need it.
    let _ = conn.maximum_request_bytes();
    let formats = conn
        .render_query_pict_formats()
        .map_err(error)?
        .reply()
        .map_err(error)?;
    let argb = formats
        .formats
        .iter()
        .find(|f| {
            let d = f.direct;
            f.type_ == render::PictType::DIRECT
                && f.depth == 32
                && [d.red_mask, d.green_mask, d.blue_mask, d.alpha_mask] == [255; 4]
                && [d.red_shift, d.green_shift, d.blue_shift, d.alpha_shift] == [16, 8, 0, 24]
        })
        .ok_or_else(|| error("no 32-bit ARGB picture format"))?;
    let visual = formats.screens[screen]
        .depths
        .iter()
        .filter(|d| d.depth == 32)
        .flat_map(|d| &d.visuals)
        .find(|v| v.format == argb.id)
        .ok_or_else(|| error("no 32-bit ARGB visual"))?
        .visual;
    let colormap = conn.generate_id().map_err(error)?;
    conn.create_colormap(
        x11rb::protocol::xproto::ColormapAlloc::NONE,
        colormap,
        root,
        visual,
    )
    .map_err(error)?
    .check()
    .map_err(error)?;

    conn.change_window_attributes(
        root,
        &x11rb::protocol::xproto::ChangeWindowAttributesAux::new()
            .event_mask(EventMask::PROPERTY_CHANGE | EventMask::SUBSTRUCTURE_NOTIFY),
    )
    .map_err(error)?
    .check()
    .map_err(error)?;
    conn.randr_select_input(
        root,
        NotifyMask::SCREEN_CHANGE | NotifyMask::CRTC_CHANGE | NotifyMask::OUTPUT_CHANGE,
    )
    .map_err(error)?
    .check()
    .map_err(error)?;
    let atoms = Atoms::new(&conn).map_err(error)?.reply().map_err(error)?;
    let cm = compositor_atom(&conn, screen)?;
    if conn
        .xfixes_query_version(5, 0)
        .is_ok_and(|cookie| cookie.reply().is_ok())
    {
        conn.xfixes_select_selection_input(
            root,
            cm,
            SelectionEventMask::SET_SELECTION_OWNER
                | SelectionEventMask::SELECTION_WINDOW_DESTROY
                | SelectionEventMask::SELECTION_CLIENT_CLOSE,
        )
        .map_err(error)?
        .check()
        .map_err(error)?;
    }
    let compositor = compositor_running(&conn, cm)?;
    if !compositor {
        tracing::warn!("an X11 compositor improves the overlay's transparency");
    }
    let (sender, replies) = mpsc::channel();
    let wake = Arc::new(Mutex::new(None));
    let responder = Replies {
        sender,
        wake: Arc::clone(&wake),
    };
    let clipboard = clipboard::Clipboard::start(responder.clone())?;
    let conn = Arc::new(conn);
    let pictures = picture::start(responder, Arc::clone(&conn))?;
    let desktop_state = desktop_state::DesktopState::start(Arc::clone(&wake))?;
    let ewmh = windows::has_ewmh(&conn, root, &atoms);
    let input = input::State::new(&conn)?;
    let mut backend = X11 {
        conn,
        root,
        atoms,
        outputs: Vec::new(),
        selected: outputs,
        next_output: 0,
        visual,
        colormap,
        compositor,
        text: TextEngine::new(),
        input,
        clipboard,
        pictures,
        replies,
        wake,
        raise_after: None,
        last_raise: None,
        overlay_clear: None,
        rests_until: None,
        focused: None,
        ewmh,
        desktop_state,
    };
    let outputs = overlay::query_outputs(&backend.conn, root)?;
    let active = windows::active_rect(&backend.conn, root, &backend.atoms);
    backend.update_outputs(outputs)?;
    backend.focused = active.and_then(|rect| backend.output_for_rect(rect));
    Ok(backend)
}

impl AsFd for X11 {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.conn.stream().as_fd()
    }
}

impl X11 {
    /// Wakes the host when a clipboard or capture answer arrives on a worker.
    pub fn set_waker(&self, wake: Wake) {
        if let Ok(mut slot) = self.wake.lock() {
            *slot = Some(wake);
        }
    }

    /// The next time the host should dispatch even when the X socket stays idle.
    pub fn deadline(&self) -> Option<Instant> {
        let paint = self.rests_until.filter(|_| self.pending());
        self.raise_after
            .into_iter()
            .chain(self.input.deadline())
            .chain(paint)
            .min()
    }

    /// Drains the socket and x11rb's already buffered events.
    pub fn dispatch(&mut self) -> Result<(), PlatformError> {
        let mut desktop_changed = false;
        let mut invalid_map = false;
        while let Some(event) = self.conn.poll_for_event().map_err(error)? {
            match event {
                Event::RandrNotify(_) | Event::RandrScreenChangeNotify(_) => desktop_changed = true,
                Event::MappingNotify(_) => invalid_map = true,
                Event::PropertyNotify(e)
                    if e.window == self.root
                        && matches!(e.atom, a if a == self.atoms._NET_ACTIVE_WINDOW
                        || a == self.atoms._NET_CURRENT_DESKTOP
                        || a == self.atoms._NET_SUPPORTED) =>
                {
                    desktop_changed = true
                }
                Event::VisibilityNotify(e) => self.observe_visibility(e),
                Event::Expose(e) if e.count == 0 => self.expose(e.window)?,
                Event::MapNotify(e) if e.event == self.root => {
                    desktop_changed |= self.observe_stack(e.window, true);
                }
                Event::ConfigureNotify(e) if e.event == self.root => {
                    desktop_changed |= self.observe_stack(e.window, false);
                }
                Event::XfixesSelectionNotify(e) => self.compositor_changed(e.owner != NONE)?,
                Event::Error(e) => tracing::trace!(?e, "X11 request failed"),
                _ => {}
            }
        }
        if let Some(snapshot) = self.desktop_state.update(desktop_changed)? {
            self.update_outputs(snapshot.outputs)?;
            self.focused = snapshot.active.and_then(|rect| self.output_for_rect(rect));
            self.ewmh = snapshot.ewmh;
        }
        self.input.dispatch(&self.conn, self.root, invalid_map)?;
        let now = Instant::now();
        if self.raise_after.is_some_and(|due| now >= due) {
            self.raise_overlays(now)?;
        }
        self.conn.flush().map_err(error)
    }
}

impl System for X11 {
    fn features(&self) -> Features {
        Features {
            pointer_absolute: true,
            overlay: true,
            keyboard_unicode: self.input.text_keymap_capacity() > 0,
            clipboard: true,
            capture_region: true,
            windows_geometry: self.ewmh,
            windows_focus: self.ewmh,
        }
    }

    fn clipboard_get(&mut self, token: u64) -> Result<(), PlatformError> {
        self.clipboard.get(token)
    }

    fn clipboard_set(&mut self, clip: Option<Clip>) -> Result<(), PlatformError> {
        self.clipboard.set(clip)
    }

    fn clipboard_keep(&mut self, token: u64) -> Result<(), PlatformError> {
        self.clipboard.keep(token)
    }

    fn clipboard_restore(&mut self) -> Result<(), PlatformError> {
        self.clipboard.restore()
    }

    fn clipboard_fetches(&self) -> Option<u64> {
        self.clipboard.fetches()
    }

    fn capture(
        &mut self,
        token: u64,
        output: OutputId,
        rect: Option<Rect>,
    ) -> Result<(), PlatformError> {
        self.capture_region(token, output, rect)
    }

    fn windows(&mut self) -> Result<Vec<Window>, PlatformError> {
        self.list_windows()
    }

    fn focus(&mut self, id: &str) -> Result<(), PlatformError> {
        self.focus_window(id)
    }

    fn focused_output(&self) -> Option<String> {
        if let Some(output) = &self.focused {
            return Some(output.clone());
        }
        let p = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        p.same_screen
            .then(|| self.output_at(i32::from(p.root_x), i32::from(p.root_y)))
            .flatten()
    }

    fn take_replies(&mut self) -> Vec<Reply> {
        self.replies.try_iter().collect()
    }
}

impl Drop for X11 {
    fn drop(&mut self) {
        self.input.shutdown(&self.conn, self.root);
    }
}
