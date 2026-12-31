//! Sway uses the i3 IPC header and keeps the connection open after each reply.

use std::{
    io::{self, Read, Write},
    path::Path,
    time::Instant,
};

use handos_model::command::Window;
use handos_platform::PlatformError;
use serde_json::Value;

use crate::{
    hyprland::{TIMEOUT, connect, geometry, remaining},
    wayland_error,
};

fn query(path: &Path, kind: u32, command: &str) -> io::Result<Value> {
    let end = Instant::now() + TIMEOUT;
    let mut stream = connect(path, end)?;
    let mut bytes = b"i3-ipc".to_vec();
    bytes.extend((command.len() as u32).to_ne_bytes());
    bytes.extend(kind.to_ne_bytes());
    bytes.extend(command.as_bytes());
    stream.set_write_timeout(Some(remaining(end)?))?;
    stream.write_all(&bytes)?;
    let mut read = |mut dst: &mut [u8]| -> io::Result<()> {
        while !dst.is_empty() {
            stream.set_read_timeout(Some(remaining(end)?))?;
            let n = stream.read(dst)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            dst = &mut dst[n..];
        }
        Ok(())
    };
    let mut header = [0; 14];
    read(&mut header)?;
    let len = u32::from_ne_bytes([header[6], header[7], header[8], header[9]]) as usize;
    if header[..6] != *b"i3-ipc" || header[10..] != kind.to_ne_bytes() || len > 4 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut reply = vec![0; len];
    read(&mut reply)?;
    Ok(serde_json::from_slice(&reply)?)
}

pub(crate) fn focus(path: &Path, id: &str) -> Result<(), PlatformError> {
    let id = id.parse::<u64>().map_err(wayland_error)?;
    let result = query(path, 0, &format!("[con_id={id}] focus")).map_err(wayland_error)?;
    if result[0]["success"] != true {
        return Err(wayland_error("sway rejected window focus"));
    }
    Ok(())
}

pub(crate) fn windows(path: &Path) -> Result<Vec<Window>, PlatformError> {
    let tree = query(path, 4, "").map_err(wayland_error)?;
    Ok(visible_windows(&tree))
}

fn visible_windows(tree: &Value) -> Vec<Window> {
    fn visit(node: &Value, output: &str, floating: bool, windows: &mut Vec<(bool, Window)>) {
        let output = if node["type"] == "output" {
            node["name"].as_str().unwrap_or_default()
        } else {
            output
        };
        if node["visible"] == true
            && let Some(id) = node["id"].as_u64()
            && let Some(app) = node["app_id"]
                .as_str()
                .or_else(|| node["window_properties"]["class"].as_str())
        {
            let r = &node["rect"];
            if let Some(rect) = geometry([&r["x"], &r["y"], &r["width"], &r["height"]]) {
                windows.push((
                    floating,
                    Window {
                        id: id.to_string(),
                        title: node["name"].as_str().unwrap_or_default().into(),
                        app: app.into(),
                        rect,
                        output: output.into(),
                        focused: node["focused"] == true,
                    },
                ));
            }
        }
        for field in ["floating_nodes", "nodes"] {
            if let Some(children) = node[field].as_array() {
                for child in children.iter().rev() {
                    visit(
                        child,
                        output,
                        floating || field == "floating_nodes",
                        windows,
                    );
                }
            }
        }
    }
    let mut windows = Vec::new();
    visit(tree, "", false, &mut windows);
    windows.sort_by_key(|(floating, w)| (!floating, !w.focused));
    windows.into_iter().map(|(_, w)| w).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_floating_xwayland_window_is_above_the_focused_tile() {
        let rect = serde_json::json!({"x":2,"y":3,"width":20,"height":10});
        let tree = serde_json::json!({"type":"output","name":"DP","nodes":[
            {"id":1,"visible":true,"focused":true,"app_id":"a","rect":rect},
            {"id":2,"visible":false,"app_id":"b","rect":rect}
        ],"floating_nodes":[{"id":3,"visible":true,"window_properties":{"class":"x"},"rect":rect}]});
        let windows = visible_windows(&tree);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].app, "x");
        assert_eq!(windows[1].output, "DP");
        assert!(windows[1].focused);
    }
}
