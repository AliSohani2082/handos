//! Provider processes: long-lived children that answer JSON-RPC 2.0, one object per line.
//!
//! Every process has two threads. One reads its output and is the only one that decides about its
//! life: idle time, crashes, stopping. The other writes its input, so a provider that does not
//! read can never block a caller.

use std::{
    collections::{BTreeMap, HashMap},
    io::{self, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    process::{ChildStderr, ChildStdin, ChildStdout, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

use handos_model::{ApiError, Code, event::Reply, service::ProviderCall};
use rustix::{
    event::{PollFd, PollFlags},
    process::Signal,
};
use serde_json::{Value, json};

use crate::{
    Provider,
    files::Blobs,
    process::{self, Group, code, poll, read_some},
    secrets::Secrets,
    sync::{Abort, Threads, lock},
};

/// A longer line from a provider can only be a mistake.
const MAX_LINE: usize = 32 * 1024 * 1024;
const MAX_LOG_LINE: usize = 2000;
/// Input a provider has not read yet; beyond this it counts as stuck.
const MAX_BACKLOG: usize = 64 * 1024 * 1024;
/// How often one call tries to start its provider.
const STARTS: usize = 3;
/// The id of the first request to every process.
const INITIALIZE: u64 = 0;

/// How long things may take. Tests use shorter ones.
#[derive(Clone, Copy)]
pub struct Limits {
    pub initialize: Duration,
    pub idle: Duration,
    /// Between `shutdown` and SIGTERM.
    pub shutdown: Duration,
    /// Between SIGTERM and SIGKILL.
    pub terminate: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            initialize: Duration::from_secs(10),
            idle: Duration::from_secs(60),
            shutdown: Duration::from_secs(1),
            terminate: Duration::from_secs(2),
        }
    }
}

pub struct Providers {
    state: Mutex<State>,
    launch: Mutex<()>,
    secrets: Arc<Secrets>,
    limits: Limits,
    threads: Threads,
}

struct State {
    configured: BTreeMap<String, Provider>,
    blob_dir: PathBuf,
    running: HashMap<String, Arc<Process>>,
    closed: bool,
    revision: u64,
}

type Answer = Result<Value, ApiError>;

/// What a waiting call hears.
enum Heard {
    Answer(Answer),
    Aborted,
}

struct Process {
    name: String,
    secrets: Vec<(String, String)>,
    ids: AtomicU64,
    link: Mutex<Link>,
    /// Bytes given to the writer and not written yet.
    backlog: AtomicUsize,
}

struct Link {
    phase: Phase,
    /// Calls waiting for an answer.
    calls: HashMap<u64, Sender<Heard>>,
    /// Lines that wait for the answer to `initialize`.
    held: Vec<(u64, Vec<u8>)>,
    /// `None` once the process is being stopped; dropping it closes the process' stdin.
    input: Option<Sender<Vec<u8>>>,
    /// Wakes the reading thread.
    wake: UnixStream,
    idle_since: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Ready,
    /// Asked to stop; takes no more calls.
    Stopping,
    Gone,
}

fn error(message: impl Into<String>) -> ApiError {
    ApiError::new(Code::ProviderError, message)
}

impl Providers {
    pub fn new(
        configured: BTreeMap<String, Provider>,
        blob_dir: PathBuf,
        secrets: Arc<Secrets>,
        limits: Limits,
        threads: Threads,
    ) -> Self {
        Self {
            state: Mutex::new(State {
                configured,
                blob_dir,
                running: HashMap::new(),
                closed: false,
                revision: 0,
            }),
            launch: Mutex::new(()),
            secrets,
            limits,
            threads,
        }
    }

    /// Stops the providers whose entry or whose secrets are not what they were started with.
    pub fn reconfigure(&self, configured: BTreeMap<String, Provider>, blob_dir: PathBuf) {
        let (revision, running) = {
            let mut state = lock(&self.state);
            let previous = std::mem::replace(&mut state.configured, configured);
            state.blob_dir = blob_dir;
            state.revision = state.revision.wrapping_add(1);
            let State {
                configured,
                running,
                ..
            } = &mut *state;
            running.retain(|name, process| {
                let same = configured.get(name) == previous.get(name);
                if !same {
                    process.stop();
                }
                same
            });
            (
                state.revision,
                state.running.values().cloned().collect::<Vec<_>>(),
            )
        };
        for process in running {
            let changed = process
                .secrets
                .iter()
                .any(|(key, value)| self.secrets.get(key).ok().flatten().as_ref() != Some(value));
            if changed {
                let mut state = lock(&self.state);
                if state.revision == revision
                    && state
                        .running
                        .get(&process.name)
                        .is_some_and(|p| Arc::ptr_eq(p, &process))
                {
                    state.running.remove(&process.name);
                    process.stop();
                }
            }
        }
    }

    /// Stops every provider. The threads end once the processes have.
    pub fn close(&self) {
        let mut state = lock(&self.state);
        state.closed = true;
        for (_, process) in state.running.drain() {
            process.stop();
        }
    }

    pub fn call(&self, call: ProviderCall, abort: &Abort) -> Result<Reply, ApiError> {
        let ProviderCall {
            provider,
            method,
            mut params,
            blobs,
            ..
        } = call;
        let dir = {
            let state = lock(&self.state);
            if !state.configured.contains_key(&provider) {
                return Err(not_configured(&provider));
            }
            state.blob_dir.clone()
        };
        if abort.aborted() {
            return Err(error("the call was cancelled"));
        }
        let mut blobs_on_disk = Blobs::default();
        blobs_on_disk.place(&dir, &mut params, &blobs)?;
        let blobs_on_disk = Arc::new(Mutex::new(Some(blobs_on_disk)));
        let (heard, hearing) = mpsc::channel();
        let hook = heard.clone();
        let cleanup = blobs_on_disk.clone();
        abort.on_abort(move || {
            drop(lock(&cleanup).take());
            let _ = hook.send(Heard::Aborted);
        });

        let result = (|| {
            // A process that is being stopped refuses the call; start a new one in that case.
            for _ in 0..STARTS {
                if abort.aborted() {
                    return Err(error("the call was cancelled"));
                }
                let Some(process) = self.process(&provider, abort)? else {
                    continue;
                };
                if abort.aborted() {
                    return Err(error("the call was cancelled"));
                }
                let Some(id) = process.submit(&method, &params, heard.clone())? else {
                    continue;
                };
                return match hearing.recv() {
                    Ok(Heard::Answer(answer)) => answer.map(Reply::Json),
                    Ok(Heard::Aborted) | Err(_) => {
                        process.cancel(id);
                        Err(error("the call was cancelled"))
                    }
                };
            }
            Err(error(format!("the provider `{provider}` keeps ending")))
        })();
        drop(lock(&blobs_on_disk).take());
        result
    }

    /// The running process of a provider, started if need be. Settings and shutdown can
    /// proceed while a worker is opening the secrets file or spawning the program.
    fn process(&self, name: &str, abort: &Abort) -> Result<Option<Arc<Process>>, ApiError> {
        let _launch = lock(&self.launch);
        let (entry, revision) = {
            let state = lock(&self.state);
            if state.closed || abort.aborted() {
                return Err(error("the call was cancelled"));
            }
            if let Some(process) = state.running.get(name)
                && process.takes_calls()
            {
                return Ok(Some(process.clone()));
            }
            let entry = state
                .configured
                .get(name)
                .ok_or_else(|| not_configured(name))?;
            (entry.clone(), state.revision)
        };
        let process = self.start(name, &entry)?;
        let mut state = lock(&self.state);
        if state.closed || state.revision != revision {
            process.stop();
            return Ok(None);
        }
        state.running.insert(name.to_owned(), process.clone());
        Ok(Some(process))
    }

    fn start(&self, name: &str, entry: &Provider) -> Result<Arc<Process>, ApiError> {
        let Some((program, args)) = entry.command.split_first() else {
            return Err(error(format!(
                "the provider `{name}` has an empty `command` in handos.yaml"
            )));
        };
        let mut secrets = Vec::new();
        for key in &entry.secrets {
            match self.secrets.get(key)? {
                Some(value) => secrets.push((key.clone(), value)),
                None => {
                    return Err(error(format!(
                        "the provider `{name}` needs the secret `{key}`; add it to secrets.yaml or \
                         set HANDOS_SECRET_{key}"
                    )));
                }
            }
        }
        let mut group = Group::spawn(
            process::command(program)
                .args(args)
                .envs(secrets.iter().map(|(key, value)| (key, value)))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )
        .map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => error(format!(
                "the provider `{name}` cannot start: there is no program `{program}`; install it \
                 or correct `providers.{name}.command` in handos.yaml"
            )),
            _ => error(format!("the provider `{name}` cannot start: {err}")),
        })?;
        let failed = |err: io::Error| error(format!("the provider `{name}` cannot start: {err}"));
        let child = group.child();
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(error(format!("the provider `{name}` has no pipes")));
        };
        process::nonblocking(&stdin).map_err(failed)?;
        let (woken, wake) = UnixStream::pair().map_err(failed)?;
        wake.set_nonblocking(true).map_err(failed)?;
        let (input, lines) = mpsc::channel();
        let process = Arc::new(Process {
            name: name.to_owned(),
            secrets,
            ids: AtomicU64::new(INITIALIZE + 1),
            link: Mutex::new(Link {
                phase: Phase::Starting,
                calls: HashMap::new(),
                held: Vec::new(),
                input: Some(input),
                wake,
                idle_since: Instant::now(),
            }),
            backlog: AtomicUsize::new(0),
        });
        let hello = json!({
            "client": {"name": "handos", "version": env!("CARGO_PKG_VERSION")},
        });
        process.write(
            &lock(&process.link),
            request(INITIALIZE, "initialize", hello),
        );

        let writer = process.clone();
        self.threads
            .spawn("provider-in", move || write_lines(&writer, stdin, &lines))
            .map_err(failed)?;
        let reader = Reader {
            process: process.clone(),
            group,
            stdout: Some(Lines::new(stdout)),
            stderr: Some(Lines::new(stderr)),
            woken,
            started: Instant::now(),
            limits: self.limits,
            last_words: String::new(),
        };
        self.threads
            .spawn("provider-out", move || reader.run())
            .map_err(|err| {
                // Without its reader the process is gone; this lets the writer end.
                process.end(Phase::Gone, &error("the provider has no reader"));
                failed(err)
            })?;
        tracing::info!("started the provider `{name}`");
        Ok(process)
    }
}

fn not_configured(name: &str) -> ApiError {
    error(format!(
        "no provider `{name}` is configured; add it to `providers:` in handos.yaml, for example \
         `{name}: {{ command: [the-program] }}`"
    ))
}

fn request(id: u64, method: &str, params: Value) -> Vec<u8> {
    line(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
}

fn line(message: &Value) -> Vec<u8> {
    let mut line = message.to_string().into_bytes();
    line.push(b'\n');
    line
}

fn write_lines(process: &Process, mut stdin: ChildStdin, lines: &Receiver<Vec<u8>>) {
    while let Ok(line) = lines.recv() {
        let written = write_line(process, &mut stdin, &line);
        process.backlog.fetch_sub(line.len(), Ordering::Relaxed);
        if written.is_err() {
            return;
        }
    }
}

fn write_line(process: &Process, stdin: &mut ChildStdin, mut line: &[u8]) -> io::Result<()> {
    while !line.is_empty() {
        if lock(&process.link).phase == Phase::Gone {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        match stdin.write(line) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(len) => line = &line[len..],
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                let mut fd = [PollFd::new(stdin, PollFlags::OUT)];
                poll(&mut fd, Some(Duration::from_millis(50)))?;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

impl Process {
    fn takes_calls(&self) -> bool {
        matches!(lock(&self.link).phase, Phase::Starting | Phase::Ready)
    }

    fn write(&self, link: &Link, line: Vec<u8>) {
        if let Some(input) = &link.input {
            self.backlog.fetch_add(line.len(), Ordering::Relaxed);
            let _ = input.send(line);
        }
    }

    /// Sends a call. `None`: this process takes no more calls.
    fn submit(
        &self,
        method: &str,
        params: &Value,
        heard: Sender<Heard>,
    ) -> Result<Option<u64>, ApiError> {
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        // An empty table from Luau is not a list, and JSON-RPC wants structured parameters.
        let params = match params {
            Value::Null => json!({}),
            params => params.clone(),
        };
        let line = request(id, method, params);
        let mut link = lock(&self.link);
        let pending = self.backlog.load(Ordering::Relaxed)
            + link.held.iter().map(|(_, line)| line.len()).sum::<usize>();
        if line.len() > MAX_LINE || pending.saturating_add(line.len()) > MAX_BACKLOG {
            return Err(error(format!(
                "the provider `{}` has too much pending input",
                self.name
            )));
        }
        match link.phase {
            Phase::Starting => link.held.push((id, line)),
            Phase::Ready => self.write(&link, line),
            Phase::Stopping | Phase::Gone => return Ok(None),
        }
        link.calls.insert(id, heard);
        Ok(Some(id))
    }

    fn cancel(&self, id: u64) {
        let mut link = lock(&self.link);
        if link.calls.remove(&id).is_none() {
            return;
        }
        let held = link.held.len();
        link.held.retain(|(waiting, _)| *waiting != id);
        if link.held.len() == held {
            let cancel = json!({"jsonrpc": "2.0", "method": "$/cancel", "params": {"id": id}});
            self.write(&link, line(&cancel));
        }
        if link.calls.is_empty() {
            link.idle_since = Instant::now();
            // The reader has to work out anew how long it may sleep.
            let _ = link.wake.write_all(b".");
        }
    }

    /// The answer to `initialize` came: what waited for it can go out.
    fn ready(&self) {
        let mut link = lock(&self.link);
        if link.phase != Phase::Starting {
            return;
        }
        link.phase = Phase::Ready;
        link.idle_since = Instant::now();
        for (_, line) in std::mem::take(&mut link.held) {
            self.write(&link, line);
        }
    }

    fn answer(&self, id: u64, answer: Answer) {
        let mut link = lock(&self.link);
        // The answer to a cancelled call is not awaited any more.
        if let Some(heard) = link.calls.remove(&id) {
            let _ = heard.send(Heard::Answer(answer));
            if link.calls.is_empty() {
                link.idle_since = Instant::now();
            }
        }
    }

    fn stop(&self) {
        let stopped = error(format!("the provider `{}` was stopped", self.name));
        self.end(Phase::Stopping, &stopped);
    }

    /// Fails the calls in flight and closes the input, after asking for a shutdown if the
    /// process is still there to read it.
    fn end(&self, phase: Phase, reason: &ApiError) {
        let mut link = lock(&self.link);
        if matches!(link.phase, Phase::Starting | Phase::Ready) && phase == Phase::Stopping {
            let id = self.ids.fetch_add(1, Ordering::Relaxed);
            self.write(&link, request(id, "shutdown", json!({})));
        }
        if link.phase != Phase::Gone {
            link.phase = phase;
        }
        link.input = None;
        link.held.clear();
        for (_, heard) in link.calls.drain() {
            let _ = heard.send(Heard::Answer(Err(reason.clone())));
        }
        let _ = link.wake.write_all(b".");
    }

    /// `text` without the secrets this process was given.
    fn redact(&self, text: &str) -> String {
        let mut patterns: Vec<_> = self
            .secrets
            .iter()
            .flat_map(|(_, value)| value.lines())
            .filter(|value| !value.is_empty())
            .collect();
        patterns.sort_unstable_by_key(|value| std::cmp::Reverse(value.len()));
        patterns
            .into_iter()
            .fold(text.to_owned(), |text, value| text.replace(value, "***"))
    }
}

/// Splits what a pipe delivers into lines.
struct Lines<T> {
    source: T,
    partial: Vec<u8>,
}

impl<T: io::Read> Lines<T> {
    fn new(source: T) -> Self {
        Self {
            source,
            partial: Vec::new(),
        }
    }

    /// Reads once. `Ok(false)`: the pipe is closed. `Err`: a line has no end.
    fn read(&mut self, buffer: &mut [u8], mut each: impl FnMut(&[u8])) -> Result<bool, ()> {
        let partial = &mut self.partial;
        let mut oversized = false;
        let open = read_some(&mut self.source, buffer, |new| {
            for part in new.split_inclusive(|byte| *byte == b'\n') {
                let line = part.strip_suffix(b"\n");
                let bytes = line.unwrap_or(part);
                if bytes.len() > MAX_LINE - partial.len() {
                    oversized = true;
                    break;
                }
                partial.extend_from_slice(bytes);
                if line.is_some() {
                    each(partial);
                    partial.clear();
                }
            }
        });
        if oversized {
            self.partial = Vec::new();
            return Err(());
        }
        if !open && !self.partial.is_empty() {
            each(&std::mem::take(&mut self.partial));
        }
        Ok(open)
    }
}

struct Reader {
    process: Arc<Process>,
    group: Group,
    stdout: Option<Lines<ChildStdout>>,
    stderr: Option<Lines<ChildStderr>>,
    woken: UnixStream,
    started: Instant,
    limits: Limits,
    /// The last line on stderr: usually why a provider died.
    last_words: String,
}

impl Reader {
    fn run(mut self) {
        let mut buffer = vec![0; 64 * 1024];
        while let Some(limit) = self.patience() {
            if self.pump(limit, &mut buffer) {
                self.died(&mut buffer);
                return;
            }
        }
        // Stopping: keep reading, or a provider that says goodbye blocks on a full pipe.
        for (limit, then) in [
            (self.limits.shutdown, Signal::TERM),
            (self.limits.terminate, Signal::KILL),
        ] {
            let deadline = Instant::now() + limit;
            let mut ended = false;
            while !ended && Instant::now() < deadline {
                ended = self.pump(
                    Some(deadline.saturating_duration_since(Instant::now())),
                    &mut buffer,
                );
            }
            if ended {
                break;
            }
            self.group.signal(then);
        }
        self.group.signal(Signal::KILL);
        self.group.reap();
        self.process.end(Phase::Gone, &error("the provider ended"));
        tracing::info!("stopped the provider `{}`", self.process.name);
    }

    /// How long to wait for the process, `Some(None)` for ever. `None`: it is time to stop it.
    fn patience(&mut self) -> Option<Option<Duration>> {
        let (phase, idle_since) = {
            let link = lock(&self.process.link);
            let idle = link.calls.is_empty().then_some(link.idle_since);
            (link.phase, idle)
        };
        let name = &self.process.name;
        match (phase, idle_since) {
            (Phase::Starting, _) => {
                let left = self
                    .limits
                    .initialize
                    .saturating_sub(self.started.elapsed());
                if left.is_zero() {
                    let late = error(format!(
                        "the provider `{name}` did not answer `initialize` within {} s",
                        self.limits.initialize.as_secs_f32()
                    ));
                    self.process.end(Phase::Stopping, &late);
                    return None;
                }
                Some(Some(left))
            }
            (Phase::Ready, None) => Some(None),
            (Phase::Ready, Some(since)) => {
                let left = self.limits.idle.saturating_sub(since.elapsed());
                if left.is_zero() {
                    // Decided under the lock: a call may have come in since.
                    let mut link = lock(&self.process.link);
                    if link.calls.is_empty() && link.phase == Phase::Ready {
                        let id = self.process.ids.fetch_add(1, Ordering::Relaxed);
                        self.process
                            .write(&link, request(id, "shutdown", json!({})));
                        link.phase = Phase::Stopping;
                        link.input = None;
                        return None;
                    }
                    return Some(None);
                }
                Some(Some(left))
            }
            (Phase::Stopping | Phase::Gone, _) => None,
        }
    }

    /// Waits for output once and handles it. `true`: the process has ended.
    fn pump(&mut self, limit: Option<Duration>, buffer: &mut [u8]) -> bool {
        let mut fds = Vec::with_capacity(4);
        fds.push(PollFd::new(&self.woken, PollFlags::IN));
        fds.push(PollFd::new(self.group.exit_fd(), PollFlags::IN));
        let out = self.stdout.as_ref().map(|lines| &lines.source);
        let err = self.stderr.as_ref().map(|lines| &lines.source);
        fds.extend(out.map(|pipe| PollFd::new(pipe, PollFlags::IN)));
        fds.extend(err.map(|pipe| PollFd::new(pipe, PollFlags::IN)));
        if let Err(err) = poll(&mut fds, limit) {
            tracing::warn!("cannot watch the provider `{}`: {err}", self.process.name);
            return true;
        }
        let ready: Vec<bool> = fds.iter().map(|fd| !fd.revents().is_empty()).collect();
        drop(fds);
        if ready[0] {
            read_some(&mut self.woken, &mut [0; 64], |_| {});
        }
        let mut pipes = ready[2..].iter().copied();
        if self.stdout.is_some() && pipes.next() == Some(true) {
            self.read_stdout(buffer);
        }
        if self.stderr.is_some() && pipes.next() == Some(true) {
            self.read_stderr(buffer);
        }
        ready[1]
    }

    fn read_stdout(&mut self, buffer: &mut [u8]) {
        let Some(mut lines) = self.stdout.take() else {
            return;
        };
        let read = lines.read(buffer, |line| handle(&self.process, line));
        match read {
            Ok(true) => self.stdout = Some(lines),
            Ok(false) => {
                let name = &self.process.name;
                let closed = error(format!("the provider `{name}` closed its output"));
                // Usually it has just ended; if not, it is of no use any more.
                if !self.group.exited(Duration::from_millis(100)) {
                    self.process.end(Phase::Stopping, &closed);
                }
            }
            Err(()) => {
                let name = &self.process.name;
                let endless = error(format!("the provider `{name}` sent a line without an end"));
                self.process.end(Phase::Stopping, &endless);
            }
        }
    }

    fn read_stderr(&mut self, buffer: &mut [u8]) {
        let Some(mut lines) = self.stderr.take() else {
            return;
        };
        let last_words = &mut self.last_words;
        let process = &self.process;
        let read = lines.read(buffer, |line| {
            let text = process.redact(&String::from_utf8_lossy(line));
            if !text.is_empty() {
                let text: String = text.trim_end().chars().take(MAX_LOG_LINE).collect();
                tracing::info!(provider = process.name, "{text}");
                *last_words = text;
            }
        });
        match read {
            Ok(true) => self.stderr = Some(lines),
            Ok(false) => {}
            Err(()) => self.process.end(
                Phase::Stopping,
                &error(format!(
                    "the provider `{}` sent too much stderr",
                    self.process.name
                )),
            ),
        }
    }

    /// The process ended by itself: take the answers it still gave, and fail the other calls.
    fn died(&mut self, buffer: &mut [u8]) {
        self.group.signal(Signal::KILL);
        // Drain output already written by the leader, even if an inherited pipe is still open.
        let deadline = Instant::now() + Duration::from_millis(100);
        while Instant::now() < deadline {
            let has_input = |fd: PollFd<'_>| {
                let mut fds = [fd];
                poll(&mut fds, Some(Duration::ZERO)).is_ok() && !fds[0].revents().is_empty()
            };
            let out = self.stdout.as_ref();
            let err = self.stderr.as_ref();
            if out.is_some_and(|out| has_input(PollFd::new(&out.source, PollFlags::IN))) {
                self.read_stdout(buffer);
            } else if err.is_some_and(|err| has_input(PollFd::new(&err.source, PollFlags::IN))) {
                self.read_stderr(buffer);
            } else {
                break;
            }
        }
        let code = code(self.group.reap());
        let name = &self.process.name;
        let last_words = match self.last_words.as_str() {
            "" => String::new(),
            words => format!(": {words}"),
        };
        let reason = error(format!(
            "the provider `{name}` ended with exit code {code}{last_words}"
        ));
        tracing::warn!("{}", reason.message);
        self.process.end(Phase::Gone, &reason);
    }
}

fn handle(process: &Process, line: &[u8]) {
    if line.iter().all(u8::is_ascii_whitespace) {
        return;
    }
    let name = &process.name;
    let Ok(Value::Object(mut message)) = serde_json::from_slice::<Value>(line) else {
        tracing::warn!(
            "the provider `{name}` wrote something else than a JSON object to stdout; logs belong \
             on stderr"
        );
        return;
    };
    // Notifications: `$/partial` and whatever comes later.
    if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || message.contains_key("method")
    {
        return;
    }
    let id = message.get("id").and_then(Value::as_u64);
    let answer = match (message.remove("error"), message.remove("result")) {
        (Some(problem), _) if !problem.is_null() => {
            let text = problem
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("it gave no message");
            Err(error(format!("{name}: {}", process.redact(text))))
        }
        (_, Some(result)) => Ok(result),
        (_, None) => Err(error(format!("{name}: the answer has no result"))),
    };
    match (id, answer) {
        (Some(INITIALIZE), Ok(about)) if about.is_object() => process.ready(),
        (Some(INITIALIZE), Ok(_)) => process.end(
            Phase::Stopping,
            &error(format!(
                "the provider `{name}` sent an invalid initialize result"
            )),
        ),
        (Some(INITIALIZE), Err(reason)) => process.end(Phase::Stopping, &reason),
        (Some(id), answer) => process.answer(id, answer),
        (None, _) => tracing::warn!("the provider `{name}` sent an answer without a valid id"),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::Path,
        sync::Arc,
        thread::{self, JoinHandle},
    };

    use handos_model::service::{AudioClip, Blob};

    use super::*;
    use crate::process::alive;

    /// Answers by method; keeps a diary of what it was sent.
    const SCRIPT: &str = r#"
import json, os, sys, threading, time
diary = open(sys.argv[1], "a", buffering=1)
print("up", os.getpid(), file=diary)
lock = threading.Lock()
def say(message):
    with lock:
        print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)
def work(id, method, params):
    if method == "slow":
        time.sleep(params["seconds"])
        say({"id": id, "result": params["seconds"]})
    elif method == "look":
        path = params["audio"]["path"]
        say({"id": id, "result": {"mode": os.stat(path).st_mode & 0o777, "path": path,
             "size": os.path.getsize(path), "rate": params["audio"]["sample_rate"]}})
for line in sys.stdin:
    message = json.loads(line)
    method, id, params = message["method"], message.get("id"), message.get("params")
    print(method, json.dumps(params), file=diary)
    if method == "initialize":
        if "--mute" in sys.argv: continue
        say({"id": id, "result": {"name": "test", "version": "1", "methods": []}})
    elif method == "echo":
        print("not json")
        say({"method": "$/partial", "params": {"id": id, "chunk": 1}})
        say({"id": id, "result": params})
    elif method == "env":
        say({"id": id, "result": [os.environ.get(name) for name in params]})
    elif method == "fail":
        say({"id": id, "error": {"code": 1, "message": "no luck with " + os.environ.get("KEY", "")}})
    elif method == "crash":
        print("out of memory", file=sys.stderr, flush=True)
        os._exit(3)
    elif method == "shutdown":
        if "--stubborn" not in sys.argv: break
    elif id is not None:
        threading.Thread(target=work, args=(id, method, params), daemon=True).start()
if "--stubborn" in sys.argv:
    import signal
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    print("stubborn", file=diary)
    time.sleep(60)
"#;

    struct Bench {
        dir: tempfile::TempDir,
        providers: Arc<Providers>,
        threads: Threads,
    }

    impl Bench {
        fn new(limits: Limits, flags: &[&str], secrets: &[&str]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("provider.py"), SCRIPT).unwrap();
            let threads = Threads::default();
            let providers = Arc::new(Providers::new(
                BTreeMap::from([("p".into(), entry(dir.path(), flags, secrets))]),
                dir.path().join("blobs"),
                Arc::new(Secrets::new(dir.path().join("secrets.yaml"))),
                limits,
                threads.clone(),
            ));
            Self {
                dir,
                providers,
                threads,
            }
        }

        fn call(&self, method: &str, params: Value) -> Result<Value, ApiError> {
            json_of(self.providers.call(call(method, params), &Abort::default()))
        }

        fn diary(&self) -> String {
            fs::read_to_string(self.dir.path().join("diary")).unwrap_or_default()
        }

        fn until(&self, what: &str, done: impl Fn(&str) -> bool) -> String {
            for _ in 0..1000 {
                let diary = self.diary();
                if done(&diary) {
                    return diary;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("never {what}: {}", self.diary());
        }

        fn background(
            &self,
            method: &str,
            params: Value,
        ) -> (Arc<Abort>, JoinHandle<Result<Value, ApiError>>) {
            let abort = Arc::new(Abort::default());
            let (providers, inner) = (self.providers.clone(), abort.clone());
            let call = call(method, params);
            let worker = thread::spawn(move || json_of(providers.call(call, &inner)));
            (abort, worker)
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            self.providers.close();
            let ended = self.threads.wait(Duration::from_secs(10));
            if !thread::panicking() {
                assert!(ended, "a provider thread is still running");
            }
        }
    }

    fn entry(dir: &Path, flags: &[&str], secrets: &[&str]) -> Provider {
        let path = |name: &str| dir.join(name).to_str().unwrap().to_owned();
        let mut command = vec![
            "python3".into(),
            "-I".into(),
            path("provider.py"),
            path("diary"),
        ];
        command.extend(flags.iter().map(|flag| (*flag).to_owned()));
        Provider {
            command,
            secrets: secrets.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    fn call(method: &str, params: Value) -> ProviderCall {
        ProviderCall {
            provider: "p".into(),
            method: method.into(),
            params,
            blobs: Vec::new(),
            timeout: Duration::from_secs(30),
        }
    }

    fn json_of(reply: Result<Reply, ApiError>) -> Result<Value, ApiError> {
        match reply? {
            Reply::Json(value) => Ok(value),
            other => panic!("{other:?}"),
        }
    }

    fn quick() -> Limits {
        Limits {
            initialize: Duration::from_secs(10),
            idle: Duration::from_millis(300),
            // A busy computer needs that long to get to the test provider's last lines.
            shutdown: Duration::from_secs(1),
            terminate: Duration::from_millis(200),
        }
    }

    fn pids(diary: &str) -> Vec<i32> {
        diary
            .lines()
            .filter_map(|line| line.strip_prefix("up ")?.parse().ok())
            .collect()
    }

    fn wait_for_end(pid: i32) {
        for _ in 0..1000 {
            if !alive(pid) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("{pid} is still running");
    }

    #[test]
    fn a_call_is_answered_by_one_process_started_on_first_use() {
        let bench = Bench::new(Limits::default(), &[], &[]);
        assert_eq!(bench.diary(), "");
        let params = json!({"text": "é\n", "n": [1, 2.5]});
        assert_eq!(bench.call("echo", params.clone()).unwrap(), params);
        assert_eq!(bench.call("echo", json!(null)).unwrap(), json!({}));
        let diary = bench.diary();
        assert_eq!(pids(&diary).len(), 1);
        assert!(diary.lines().nth(1).unwrap().starts_with("initialize"));
    }

    #[test]
    fn concurrent_calls_get_their_own_answers() {
        let bench = Bench::new(Limits::default(), &[], &[]);
        let calls: Vec<_> = [0.4, 0.2, 0.0]
            .map(|seconds| {
                (
                    seconds,
                    bench.background("slow", json!({"seconds": seconds})),
                )
            })
            .into_iter()
            .collect();
        for (seconds, (_, worker)) in calls {
            assert_eq!(worker.join().unwrap().unwrap(), json!(seconds));
        }
        assert_eq!(pids(&bench.diary()).len(), 1);
    }

    #[test]
    fn a_crash_fails_the_calls_in_flight_and_the_next_call_starts_it_again() {
        let bench = Bench::new(Limits::default(), &[], &[]);
        let (_, slow) = bench.background("slow", json!({"seconds": 30}));
        bench.until("asked", |diary| diary.contains("slow"));
        let err = bench.call("crash", json!({})).unwrap_err();
        assert_eq!(err.code, Code::ProviderError);
        assert!(err.message.contains("exit code 3"), "{err}");
        assert!(err.message.contains("out of memory"), "{err}");
        assert_eq!(slow.join().unwrap().unwrap_err().code, Code::ProviderError);
        assert_eq!(bench.call("echo", json!([1])).unwrap(), json!([1]));
        assert_eq!(pids(&bench.diary()).len(), 2);
    }

    #[test]
    fn a_cancelled_call_tells_the_provider_and_leaves_the_others_alone() {
        let bench = Bench::new(Limits::default(), &[], &[]);
        let (abort, slow) = bench.background("slow", json!({"seconds": 30}));
        bench.until("asked", |diary| diary.contains("slow"));
        abort.abort();
        assert!(slow.join().unwrap().is_err());
        bench.until("told", |diary| diary.contains("$/cancel {\"id\": 1}"));
        assert_eq!(bench.call("echo", json!([1])).unwrap(), json!([1]));
        assert_eq!(pids(&bench.diary()).len(), 1);
    }

    #[test]
    fn a_json_rpc_error_carries_its_message_but_not_the_secret() {
        let bench = Bench::new(Limits::default(), &[], &["KEY"]);
        write_secrets(&bench, "KEY: hunter2\n");
        let err = bench.call("fail", json!({})).unwrap_err();
        assert_eq!(err.code, Code::ProviderError);
        assert!(err.message.contains("no luck with ***"), "{err}");
    }

    fn write_secrets(bench: &Bench, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = bench.dir.path().join("secrets.yaml");
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn a_provider_gets_the_secrets_named_for_it_and_no_others() {
        let bench = Bench::new(Limits::default(), &[], &["KEY"]);
        let err = bench.call("env", json!(["KEY"])).unwrap_err();
        assert!(err.message.contains("needs the secret `KEY`"), "{err}");
        write_secrets(&bench, "KEY: one\nOTHER: two\n");
        let seen = bench.call("env", json!(["KEY", "OTHER"])).unwrap();
        assert_eq!(seen, json!(["one", null]));
    }

    #[test]
    fn a_blob_is_there_during_the_call_and_gone_after_it() {
        let bench = Bench::new(Limits::default(), &[], &[]);
        let with_blob = |method: &str| ProviderCall {
            blobs: vec![Blob::Audio(Arc::new(AudioClip {
                sample_rate: 16_000,
                samples: vec![0.1; 100],
            }))],
            ..call(method, json!({"audio": {"$blob": 0}}))
        };
        let blobs = || {
            fs::read_dir(bench.dir.path().join("blobs"))
                .unwrap()
                .count()
        };
        let seen = json_of(bench.providers.call(with_blob("look"), &Abort::default())).unwrap();
        assert_eq!(seen["mode"], 0o600);
        assert_eq!(seen["size"], 244);
        assert_eq!(seen["rate"], 16_000);
        assert_eq!(blobs(), 0);
        assert!(
            bench
                .providers
                .call(with_blob("crash"), &Abort::default())
                .is_err()
        );
        assert_eq!(blobs(), 0);
        let abort = Abort::default();
        abort.abort();
        assert!(bench.providers.call(with_blob("look"), &abort).is_err());
        assert_eq!(blobs(), 0);
    }

    #[test]
    fn a_timed_out_call_removes_its_blob_and_notifies_the_provider() {
        use crate::jobs::Jobs;
        use handos_model::Id;

        let bench = Bench::new(Limits::default(), &[], &[]);
        bench.call("echo", json!({})).unwrap();
        let jobs = Jobs::new(bench.threads.clone());
        let (reply, received) = mpsc::channel();
        let providers = bench.providers.clone();
        let work = ProviderCall {
            blobs: vec![Blob::Audio(Arc::new(AudioClip {
                sample_rate: 16_000,
                samples: vec![0.1; 100],
            }))],
            ..call("slow", json!({"audio": {"$blob": 0}, "seconds": 30}))
        };
        let dir = bench.dir.path().join("blobs");
        jobs.start(
            Id(1),
            Duration::from_secs(1),
            Box::new(move |abort, _| providers.call(work, abort)),
            Box::new(move |answer| {
                let _ = reply.send(answer);
            }),
        );
        bench.until("called with a blob", |diary| diary.contains("slow"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let answer = received
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err();
        assert_eq!(answer.code, Code::Timeout);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        bench.until("cancelled", |diary| diary.contains("$/cancel {\"id\": 2}"));
        jobs.close();
    }

    #[test]
    fn an_idle_provider_is_shut_down_and_a_stubborn_one_is_killed() {
        for flags in [&[][..], &["--stubborn"][..]] {
            let bench = Bench::new(quick(), flags, &[]);
            bench.call("echo", json!({})).unwrap();
            let pid = pids(&bench.diary())[0];
            assert!(alive(pid));
            wait_for_end(pid);
            assert!(bench.diary().contains("shutdown"));
            assert_eq!(bench.diary().contains("stubborn"), !flags.is_empty());
            bench.call("echo", json!({})).unwrap();
            assert_eq!(pids(&bench.diary()).len(), 2);
        }
    }

    #[test]
    fn a_working_provider_is_not_idle() {
        let bench = Bench::new(quick(), &[], &[]);
        let answer = bench.call("slow", json!({"seconds": 1.0}));
        assert_eq!(answer.unwrap(), json!(1.0));
    }

    #[test]
    fn a_provider_that_never_answers_initialize_is_given_up() {
        let limits = Limits {
            initialize: Duration::from_millis(500),
            ..quick()
        };
        let bench = Bench::new(limits, &["--mute"], &[]);
        let err = bench.call("echo", json!({})).unwrap_err();
        assert!(err.message.contains("initialize"), "{err}");
    }

    #[test]
    fn a_missing_provider_or_program_says_what_to_do() {
        let bench = Bench::new(Limits::default(), &[], &[]);
        let missing = ProviderCall {
            provider: "stt".into(),
            ..call("transcribe", json!({}))
        };
        let err = bench
            .providers
            .call(missing, &Abort::default())
            .unwrap_err();
        assert_eq!(err.code, Code::ProviderError);
        assert!(err.message.contains("handos.yaml"), "{err}");
        let gone = Provider {
            command: vec!["no-such-provider".into()],
            secrets: Vec::new(),
        };
        bench.providers.reconfigure(
            BTreeMap::from([("p".into(), gone)]),
            bench.dir.path().into(),
        );
        let err = bench.call("echo", json!({})).unwrap_err();
        assert!(err.message.contains("no-such-provider"), "{err}");
        assert!(err.message.contains("providers.p.command"), "{err}");
    }

    #[test]
    fn new_settings_stop_only_the_providers_they_change() {
        let bench = Bench::new(quick_but_patient(), &[], &["KEY"]);
        write_secrets(&bench, "KEY: one\n");
        bench.call("echo", json!({})).unwrap();
        let pid = pids(&bench.diary())[0];
        let same = BTreeMap::from([("p".into(), entry(bench.dir.path(), &[], &["KEY"]))]);
        let blobs = bench.dir.path().join("blobs");
        bench.providers.reconfigure(same.clone(), blobs.clone());
        bench.call("echo", json!({})).unwrap();
        assert_eq!(pids(&bench.diary()), [pid]);
        write_secrets(&bench, "KEY: two\n");
        bench.providers.reconfigure(same, blobs.clone());
        wait_for_end(pid);
        assert_eq!(bench.call("env", json!(["KEY"])).unwrap(), json!(["two"]));
        let pid = pids(&bench.diary())[1];
        bench.providers.reconfigure(BTreeMap::new(), blobs);
        wait_for_end(pid);
    }

    fn quick_but_patient() -> Limits {
        Limits {
            idle: Duration::from_secs(60),
            ..quick()
        }
    }

    #[test]
    fn closing_ends_every_process_and_fails_its_calls() {
        let bench = Bench::new(quick_but_patient(), &["--stubborn"], &[]);
        let (_, slow) = bench.background("slow", json!({"seconds": 30}));
        bench.until("asked", |diary| diary.contains("slow"));
        let pid = pids(&bench.diary())[0];
        bench.providers.close();
        assert!(slow.join().unwrap().is_err());
        assert!(bench.threads.wait(Duration::from_secs(10)));
        assert!(!alive(pid));
        assert!(bench.call("echo", json!({})).is_err());
    }
}
