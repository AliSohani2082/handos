//! Child processes that lead their own process group and are stopped as a whole, so nothing a
//! command started outlives it by accident.

use std::{
    io::{self, PipeReader, Read},
    os::{
        fd::{AsFd, OwnedFd},
        unix::process::{CommandExt, ExitStatusExt},
    },
    process::{Child, Command, ExitStatus},
    time::Duration,
};

use rustix::{
    event::{PollFd, PollFlags, Timespec},
    process::{Pid, PidfdFlags, Signal, kill_process_group, pidfd_open},
};

use crate::secrets::ENV_PREFIX;

/// How long processes that outlive their leader get to end after SIGTERM.
const STRAGGLERS: Duration = Duration::from_millis(50);

pub struct Group {
    /// Reaped only after the last signal was sent: until then its id cannot be given to an
    /// unrelated process.
    child: Child,
    exit: OwnedFd,
    reaped: bool,
}

/// Child commands inherit the regular environment, with handOs credentials removed. A provider
/// can then explicitly add the secrets granted in its own settings.
pub fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with(ENV_PREFIX) {
            command.env_remove(name);
        }
    }
    command
}

impl Group {
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        let mut child = command.process_group(0).spawn()?;
        match pidfd_open(Pid::from_child(&child), PidfdFlags::empty()) {
            Ok(exit) => Ok(Self {
                child,
                exit,
                reaped: false,
            }),
            Err(err) => {
                let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
                let _ = child.wait();
                Err(err.into())
            }
        }
    }

    pub fn child(&mut self) -> &mut Child {
        &mut self.child
    }

    /// Becomes readable when the leader ends.
    pub fn exit_fd(&self) -> &OwnedFd {
        &self.exit
    }

    pub fn exited(&self, limit: Duration) -> bool {
        let mut fds = [PollFd::new(&self.exit, PollFlags::IN)];
        poll(&mut fds, Some(limit)).is_ok() && !fds[0].revents().is_empty()
    }

    pub fn signal(&self, signal: Signal) {
        if !self.reaped {
            let _ = kill_process_group(Pid::from_child(&self.child), signal);
        }
    }

    /// SIGTERM for the whole group, and SIGKILL for what is left of it after `grace`.
    pub fn stop(&mut self, grace: Duration) {
        self.signal(Signal::TERM);
        if self.exited(grace) {
            std::thread::sleep(STRAGGLERS.min(grace));
        }
        self.signal(Signal::KILL);
        self.reap();
    }

    /// Collects the exit status after the last group signal.
    pub fn reap(&mut self) -> Option<ExitStatus> {
        self.reaped = true;
        self.child.wait().ok()
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if !self.reaped {
            self.signal(Signal::KILL);
            self.reap();
        }
    }
}

/// The exit code as a shell reports it: 128 + the signal for a process that was killed.
pub fn code(status: Option<ExitStatus>) -> i32 {
    status
        .and_then(|status| status.code().or_else(|| status.signal().map(|s| 128 + s)))
        .unwrap_or(-1)
}

pub fn nonblocking(fd: impl AsFd) -> io::Result<()> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    let flags = fcntl_getfl(&fd)?;
    fcntl_setfl(&fd, flags | OFlags::NONBLOCK)?;
    Ok(())
}

/// Waits for the first event on `fds`; `None` waits for ever. Interruptions count as no event.
pub fn poll(fds: &mut [PollFd<'_>], limit: Option<Duration>) -> io::Result<()> {
    let limit = limit.and_then(|limit| Timespec::try_from(limit).ok());
    match rustix::event::poll(fds, limit.as_ref()) {
        Ok(_) | Err(rustix::io::Errno::INTR) => Ok(()),
        Err(err) => Err(err.into()),
    }
}

/// A pipe whose reading end becomes readable when the writing end is dropped, to end a poll.
pub fn waker() -> io::Result<(PipeReader, io::PipeWriter)> {
    io::pipe()
}

/// Reads what is there once. `false`: the other end is closed.
pub fn read_some(source: &mut impl Read, buffer: &mut [u8], mut take: impl FnMut(&[u8])) -> bool {
    match source.read(buffer) {
        Ok(0) => false,
        Ok(len) => {
            take(&buffer[..len]);
            true
        }
        Err(err) => matches!(
            err.kind(),
            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
        ),
    }
}

/// Whether a process exists and has not ended (a zombie has).
#[cfg(test)]
pub fn alive(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
    })
}
