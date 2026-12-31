//! Queries RandR and window focus without waiting for replies on the event loop.

use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
};

use handos_platform::{OutputInfo, PlatformError, Rect};
use x11rb::connection::Connection as _;

use crate::{Atoms, Wake, error, overlay, windows};

pub(crate) struct Snapshot {
    pub(crate) outputs: Vec<(u32, OutputInfo)>,
    pub(crate) active: Option<Rect>,
    pub(crate) ewmh: bool,
}

pub(crate) struct DesktopState {
    ask: mpsc::Sender<()>,
    read: mpsc::Receiver<Result<Snapshot, PlatformError>>,
    pending: bool,
    changed: bool,
}

impl DesktopState {
    pub(crate) fn start(wake: Arc<Mutex<Option<Wake>>>) -> Result<Self, PlatformError> {
        let (conn, screen) = x11rb::connect(None).map_err(error)?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn).map_err(error)?.reply().map_err(error)?;
        let (ask, requests) = mpsc::channel();
        let (written, read) = mpsc::channel();
        thread::Builder::new()
            .name("handos-x11-desktop".into())
            .spawn(move || {
                while requests.recv().is_ok() {
                    let snapshot = overlay::query_outputs(&conn, root).map(|outputs| Snapshot {
                        outputs,
                        active: windows::active_rect(&conn, root, &atoms),
                        ewmh: windows::has_ewmh(&conn, root, &atoms),
                    });
                    if written.send(snapshot).is_err() {
                        break;
                    }
                    if let Ok(wake) = wake.lock()
                        && let Some(wake) = &*wake
                    {
                        wake();
                    }
                }
            })
            .map_err(error)?;
        Ok(Self {
            ask,
            read,
            pending: false,
            changed: false,
        })
    }

    pub(crate) fn update(&mut self, changed: bool) -> Result<Option<Snapshot>, PlatformError> {
        self.changed |= changed;
        let answer = match self.read.try_recv() {
            Ok(answer) => {
                self.pending = false;
                match answer {
                    Ok(snapshot) => Some(snapshot),
                    Err(error) => {
                        tracing::trace!(%error, "could not query the X11 desktop");
                        None
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(e) => return Err(error(e)),
        };
        if self.changed && !self.pending {
            self.ask.send(()).map_err(error)?;
            self.pending = true;
            self.changed = false;
        }
        Ok(answer)
    }
}
