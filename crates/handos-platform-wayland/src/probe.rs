//! What `handos doctor` asks the compositor: which globals it offers, at which versions.

use handos_platform::PlatformError;
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};

struct Probe;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Probe {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// Connects to `$WAYLAND_DISPLAY` and lists every global as `(interface, version)`.
pub fn globals() -> Result<Vec<(String, u32)>, PlatformError> {
    let conn = Connection::connect_to_env().map_err(crate::wayland_error)?;
    let (globals, _queue) = registry_queue_init::<Probe>(&conn).map_err(crate::wayland_error)?;
    Ok(globals.contents().with_list(|list| {
        list.iter()
            .map(|global| (global.interface.clone(), global.version))
            .collect()
    }))
}
