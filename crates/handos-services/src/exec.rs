//! Runs a command for a script and collects its output.

use std::{
    io,
    process::Stdio,
    time::{Duration, Instant},
};

use handos_model::{ApiError, event::Reply};
use rustix::{
    event::{PollFd, PollFlags},
    process::Signal,
};

use crate::{
    process::{self, Group, code, poll, read_some, waker},
    sync::Abort,
};

/// Kept of stdout and of stderr; the rest is read and thrown away.
const MAX_OUTPUT: usize = 1024 * 1024;
/// Between SIGTERM and SIGKILL.
const GRACE: Duration = Duration::from_secs(1);
/// How long output is still collected after the command ended, when something it started holds
/// the pipes open.
const DRAIN: Duration = Duration::from_millis(200);

pub fn run(command: &str, args: &[String], abort: &Abort) -> Result<Reply, ApiError> {
    if abort.aborted() {
        return Err(ApiError::unsupported("the command was stopped"));
    }
    let failed = |err: io::Error| ApiError::unsupported(format!("cannot run `{command}`: {err}"));
    let mut group = Group::spawn(
        process::command(command)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => {
            ApiError::invalid(format!("cannot run `{command}`: there is no such program"))
        }
        _ => failed(err),
    })?;
    let (wake, waking) = waker().map_err(failed)?;
    abort.on_abort(move || drop(waking));

    let mut out = group.child().stdout.take();
    let mut err = group.child().stderr.take();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut buffer = vec![0; 64 * 1024];
    let mut ended: Option<Instant> = None;
    while ended.is_none() || out.is_some() || err.is_some() {
        let left = ended.map(|at| DRAIN.saturating_sub(at.elapsed()));
        if left.is_some_and(|left| left.is_zero()) {
            break;
        }
        let mut fds = Vec::with_capacity(4);
        fds.push(PollFd::new(&wake, PollFlags::IN));
        if ended.is_none() {
            fds.push(PollFd::new(group.exit_fd(), PollFlags::IN));
        }
        let first_pipe = fds.len();
        fds.extend(out.as_ref().map(|pipe| PollFd::new(pipe, PollFlags::IN)));
        fds.extend(err.as_ref().map(|pipe| PollFd::new(pipe, PollFlags::IN)));
        poll(&mut fds, left).map_err(failed)?;
        let ready: Vec<bool> = fds.iter().map(|fd| !fd.revents().is_empty()).collect();
        drop(fds);
        if ready[0] {
            group.stop(GRACE);
            return Err(ApiError::unsupported(format!("`{command}` was stopped")));
        }
        if ended.is_none() && ready[1] {
            ended = Some(Instant::now());
        }
        let mut pipes = ready[first_pipe..].iter().copied();
        if out.is_some() && pipes.next() == Some(true) {
            let open = out
                .as_mut()
                .is_some_and(|pipe| read_some(pipe, &mut buffer, |new| keep(&mut stdout, new)));
            if !open {
                out = None;
            }
        }
        if err.is_some() && pipes.next() == Some(true) {
            let open = err
                .as_mut()
                .is_some_and(|pipe| read_some(pipe, &mut buffer, |new| keep(&mut stderr, new)));
            if !open {
                err = None;
            }
        }
    }
    group.signal(Signal::KILL);
    Ok(Reply::Exec {
        code: code(group.reap()),
        stdout,
        stderr,
    })
}

fn keep(kept: &mut Vec<u8>, new: &[u8]) {
    let room = MAX_OUTPUT - kept.len();
    kept.extend_from_slice(&new[..new.len().min(room)]);
}

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc, thread};

    use super::*;
    use crate::process::alive;

    fn sh(script: &str) -> Result<(i32, String, String), ApiError> {
        match run("sh", &["-c".into(), script.into()], &Abort::default())? {
            Reply::Exec {
                code,
                stdout,
                stderr,
            } => Ok((
                code,
                String::from_utf8(stdout).unwrap(),
                String::from_utf8(stderr).unwrap(),
            )),
            other => panic!("{other:?}"),
        }
    }

    fn read_pid(path: &Path) -> i32 {
        for _ in 0..500 {
            if let Some(pid) = std::fs::read_to_string(path)
                .ok()
                .and_then(|text| text.trim().parse().ok())
            {
                return pid;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("no pid in {}", path.display());
    }

    #[test]
    fn output_and_exit_code_come_back() {
        assert_eq!(
            sh("echo out; echo err >&2; exit 3").unwrap(),
            (3, "out\n".into(), "err\n".into())
        );
        assert_eq!(sh("kill -9 $$").unwrap().0, 137);
    }

    #[test]
    fn stdin_is_closed_and_arguments_are_not_a_shell_line() {
        assert_eq!(sh("cat; echo end").unwrap().1, "end\n");
        let reply = run("echo", &["$HOME; ls".into()], &Abort::default()).unwrap();
        assert!(matches!(reply, Reply::Exec { stdout, .. } if stdout == b"$HOME; ls\n"));
    }

    #[test]
    fn a_missing_program_is_named() {
        let err = run("no-such-program-here", &[], &Abort::default()).unwrap_err();
        assert!(err.message.contains("no-such-program-here"), "{err}");
    }

    #[test]
    fn output_beyond_a_mebibyte_is_cut_and_does_not_block_the_command() {
        let (code, out, err) =
            sh("head -c 3000000 /dev/zero; head -c 1200000 /dev/zero >&2").unwrap();
        assert_eq!((code, out.len(), err.len()), (0, MAX_OUTPUT, MAX_OUTPUT));
    }

    #[test]
    fn a_background_process_that_keeps_the_pipes_does_not_hold_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("pid");
        let start = Instant::now();
        let (code, out, _) =
            sh(&format!("sleep 5 & echo $! > {}; echo hi", pid.display())).unwrap();
        assert_eq!((code, out.as_str()), (0, "hi\n"));
        assert!(start.elapsed() < Duration::from_secs(3));
        let pid = read_pid(&pid);
        for _ in 0..200 {
            if !alive(pid) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("the background process survived");
    }

    #[test]
    fn an_abort_kills_grandchildren_that_ignore_sigterm() {
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("pid");
        let script = format!(
            "(trap '' TERM; while :; do sleep 0.05; done) & echo $! > {}; wait",
            pid.display()
        );
        let abort = Arc::new(Abort::default());
        let worker = {
            let abort = abort.clone();
            thread::spawn(move || run("sh", &["-c".into(), script], &abort))
        };
        let grandchild = read_pid(&pid);
        assert!(alive(grandchild));
        abort.abort();
        assert!(worker.join().unwrap().is_err());
        for _ in 0..200 {
            if !alive(grandchild) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("the grandchild survived");
    }
}
