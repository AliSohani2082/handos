//! The control socket's wire format and connections (Task D3): JSON-RPC 2.0 over
//! `$XDG_RUNTIME_DIR/handos/control.sock`, one JSON object per line. The methods themselves are
//! in `daemon.rs`.

use std::{
    fs,
    io::{self, Read, Write},
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use calloop::RegistrationToken;
use serde_json::{Value, json};

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
/// Application errors (a capture timed out, a recording already runs, …).
pub const FAILED: i64 = -32000;

/// A line longer than this is not a request; the connection is dropped.
const MAX_LINE: usize = 64 * 1024;
/// A client that stops reading is dropped rather than buffered without bound.
const MAX_PENDING: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    /// More about the error, for programs: where a script failed to load, for example.
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(FAILED, message)
    }

    pub fn params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }
}

#[derive(Debug, PartialEq)]
pub struct Request {
    /// `None` for a notification, which gets no response.
    pub id: Option<Value>,
    pub method: String,
    pub params: Value,
}

/// Parses one line. On error, also returns the id to answer with (null if unknown).
pub fn parse(line: &[u8]) -> Result<Request, (Value, RpcError)> {
    let value: Value = serde_json::from_slice(line)
        .map_err(|e| (Value::Null, RpcError::new(PARSE_ERROR, e.to_string())))?;
    let id = value.get("id").cloned();
    let invalid = |message: &str| {
        (
            id.clone().unwrap_or(Value::Null),
            RpcError::new(INVALID_REQUEST, message),
        )
    };
    if value.get("jsonrpc") != Some(&json!("2.0")) {
        return Err(invalid("expected \"jsonrpc\": \"2.0\""));
    }
    let Some(method) = value.get("method").and_then(Value::as_str) else {
        return Err(invalid("expected a string \"method\""));
    };
    let params = value.get("params").cloned().unwrap_or(Value::Null);
    if !(params.is_null() || params.is_object()) {
        return Err(invalid("\"params\" must be an object"));
    }
    Ok(Request {
        id,
        method: method.to_owned(),
        params,
    })
}

pub fn response(id: &Value, result: Result<Value, RpcError>) -> Vec<u8> {
    let message = match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => {
            let mut body = json!({ "code": error.code, "message": error.message });
            if let Some(data) = error.data {
                body["data"] = data;
            }
            json!({ "jsonrpc": "2.0", "id": id, "error": body })
        }
    };
    line(&message)
}

pub fn notification(method: &str, params: Value) -> Vec<u8> {
    line(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
}

fn line(value: &Value) -> Vec<u8> {
    let mut bytes = value.to_string().into_bytes();
    bytes.push(b'\n');
    bytes
}

/// One client: what it sent that is not a full line yet, and what it has not read yet.
pub struct Conn {
    writer: UnixStream,
    input: Vec<u8>,
    output: Vec<u8>,
    pub token: Option<RegistrationToken>,
    pub topics: Vec<String>,
}

pub enum Incoming {
    Lines(Vec<Vec<u8>>),
    Closed,
}

impl Conn {
    pub fn new(writer: UnixStream) -> Self {
        Self {
            writer,
            input: Vec::new(),
            output: Vec::new(),
            token: None,
            topics: Vec::new(),
        }
    }

    /// Reads what is available and returns the complete lines.
    pub fn read(&mut self, mut stream: &UnixStream) -> io::Result<Incoming> {
        let mut buf = [0u8; 4096];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => return Ok(Incoming::Closed),
                Ok(n) => self.input.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        let mut lines = Vec::new();
        while let Some(end) = self.input.iter().position(|&b| b == b'\n') {
            let rest = self.input.split_off(end + 1);
            let mut line = std::mem::replace(&mut self.input, rest);
            line.pop();
            if !line.iter().all(u8::is_ascii_whitespace) {
                lines.push(line);
            }
        }
        if self.input.len() > MAX_LINE {
            return Err(io::Error::other("request line too long"));
        }
        Ok(Incoming::Lines(lines))
    }

    /// Queues `bytes` and writes as much as the socket takes now.
    pub fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.output.extend_from_slice(bytes);
        self.flush()
    }

    pub fn flush(&mut self) -> io::Result<()> {
        while !self.output.is_empty() {
            match self.writer.write(&self.output) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    self.output.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        if self.output.len() > MAX_PENDING {
            return Err(io::Error::other("client is not reading its responses"));
        }
        Ok(())
    }
}

/// The bound control socket; removes its file when dropped.
pub struct ControlListener {
    pub listener: UnixListener,
    pub path: PathBuf,
}

impl ControlListener {
    /// Binds `path` with mode 0600. The caller holds the daemon lock, so a socket file left
    /// there belongs to a daemon that died and is removed.
    pub fn bind(path: &Path) -> Result<Self> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_socket() => fs::remove_file(path)?,
            Ok(_) => bail!("{} exists and is not a socket", path.display()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let listener =
            UnixListener::bind(path).with_context(|| format!("bind {}", path.display()))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            path: path.to_owned(),
        })
    }
}

impl std::os::fd::AsFd for ControlListener {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.listener.as_fd()
    }
}

impl Drop for ControlListener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_parse_and_bad_ones_get_the_right_code() {
        let req = parse(br#"{"jsonrpc":"2.0","id":1,"method":"status"}"#).unwrap();
        assert_eq!(
            req,
            Request {
                id: Some(json!(1)),
                method: "status".into(),
                params: Value::Null
            }
        );
        let req = parse(br#"{"jsonrpc":"2.0","method":"clutch.toggle","params":{}}"#).unwrap();
        assert_eq!(req.id, None);
        assert_eq!(parse(b"{nope").unwrap_err().1.code, PARSE_ERROR);
        let (id, err) = parse(br#"{"id":7,"method":"status"}"#).unwrap_err();
        assert_eq!((id, err.code), (json!(7), INVALID_REQUEST));
        let (_, err) = parse(br#"{"jsonrpc":"2.0","id":1,"method":"x","params":[1]}"#).unwrap_err();
        assert_eq!(err.code, INVALID_REQUEST);
    }

    #[test]
    fn responses_are_single_lines() {
        let ok = response(&json!(3), Ok(json!({"mode": "sleep"})));
        assert_eq!(ok.iter().filter(|&&b| b == b'\n').count(), 1);
        let v: Value = serde_json::from_slice(&ok).unwrap();
        assert_eq!(v["result"]["mode"], "sleep");
        let err = response(&json!(3), Err(RpcError::new(METHOD_NOT_FOUND, "no")));
        let v: Value = serde_json::from_slice(&err).unwrap();
        assert_eq!(v["error"]["code"], METHOD_NOT_FOUND);
    }

    #[test]
    fn a_connection_splits_lines_across_reads() {
        let (a, b) = UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let mut conn = Conn::new(a.try_clone().unwrap());
        (&b).write_all(b"{\"a\":1}\n{\"b\"").unwrap();
        let Incoming::Lines(lines) = conn.read(&a).unwrap() else {
            panic!("closed")
        };
        assert_eq!(lines, [b"{\"a\":1}".to_vec()]);
        (&b).write_all(b":2}\n\n").unwrap();
        let Incoming::Lines(lines) = conn.read(&a).unwrap() else {
            panic!("closed")
        };
        assert_eq!(lines, [b"{\"b\":2}".to_vec()]);
        drop(b);
        assert!(matches!(conn.read(&a).unwrap(), Incoming::Closed));
    }
}
