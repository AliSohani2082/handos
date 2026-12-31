//! The CLI side of the control socket (Task D3): one request, one response.

use std::{
    io::{self, BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

use handos::paths;
use serde_json::{Value, json};

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// Exit code 3.
    #[error("the daemon is not running (no {0}); start it with `handos daemon`")]
    NotRunning(PathBuf),
    #[error("set XDG_RUNTIME_DIR")]
    NoRuntimeDir,
    #[error("control socket: {0}")]
    Io(#[from] io::Error),
    #[error("{message}")]
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    #[error("unexpected reply from the daemon: {0}")]
    Protocol(String),
}

pub struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_id: u64,
}

impl Client {
    pub fn connect() -> Result<Self, ClientError> {
        let path = paths::control_socket().ok_or(ClientError::NoRuntimeDir)?;
        let stream = match UnixStream::connect(&path) {
            Ok(stream) => stream,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Err(ClientError::NotRunning(path));
            }
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            reader: BufReader::new(stream.try_clone()?),
            writer: stream,
            next_id: 1,
        })
    }

    /// Calls `method` and waits up to `timeout` for its response, skipping notifications.
    pub fn call_with_timeout(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, ClientError> {
        self.call_streaming(method, params, timeout, |_, _| {})
    }

    /// Calls `method` and waits up to `timeout` for its response, handing every notification
    /// that arrives meanwhile to `on_note(method, params)`. The timeout applies per read, so a
    /// steady stream of notifications keeps a long call alive.
    pub fn call_streaming(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        mut on_note: impl FnMut(&str, &Value),
    ) -> Result<Value, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        let mut line =
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        line.push('\n');
        self.writer.write_all(line.as_bytes())?;
        self.reader.get_ref().set_read_timeout(Some(timeout))?;
        loop {
            let mut reply = String::new();
            let read = self.reader.read_line(&mut reply).map_err(|e| {
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) {
                    ClientError::Protocol(format!("no reply to {method} within {timeout:?}"))
                } else {
                    e.into()
                }
            })?;
            if read == 0 {
                return Err(ClientError::Protocol(
                    "the daemon closed the connection".into(),
                ));
            }
            let value: Value =
                serde_json::from_str(&reply).map_err(|e| ClientError::Protocol(e.to_string()))?;
            if value.get("id") != Some(&json!(id)) {
                if let Some(note) = value.get("method").and_then(Value::as_str) {
                    on_note(note, value.get("params").unwrap_or(&Value::Null));
                }
                continue; // a notification or a stale reply
            }
            if let Some(error) = value.get("error") {
                return Err(ClientError::Rpc {
                    code: error["code"].as_i64().unwrap_or(0),
                    message: error["message"].as_str().unwrap_or("error").to_owned(),
                    data: error.get("data").cloned(),
                });
            }
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, ClientError> {
        self.call_with_timeout(method, params, Duration::from_secs(5))
    }
}

/// Connects, calls `method` once, and disconnects.
pub fn call(method: &str, params: Value) -> Result<Value, ClientError> {
    Client::connect()?.call(method, params)
}
