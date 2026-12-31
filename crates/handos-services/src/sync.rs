//! Small pieces the services share: locks that survive a panic, a one-shot completion, an abort
//! signal and a count of the threads that are running.

use std::{
    cell::Cell,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

use handos_model::{ApiError, event::Reply, service::Done};

/// A panic while a lock was held must not take the services down with it: the data behind these
/// locks is consistent between statements.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn wait<'a, T>(condvar: &Condvar, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    condvar.wait(guard).unwrap_or_else(PoisonError::into_inner)
}

pub fn wait_timeout<'a, T>(
    condvar: &Condvar,
    guard: MutexGuard<'a, T>,
    limit: Duration,
) -> MutexGuard<'a, T> {
    condvar
        .wait_timeout(guard, limit)
        .unwrap_or_else(PoisonError::into_inner)
        .0
}

enum Stage {
    Waiting(Done),
    Calling(ThreadId),
    Over,
}

/// Holds a job's `done` until exactly one of [`finish`](Self::finish) and
/// [`cancel`](Self::cancel) wins it.
pub struct Completion {
    stage: Mutex<Stage>,
    returned: Condvar,
}

impl Completion {
    pub fn new(done: Done) -> Self {
        Self {
            stage: Mutex::new(Stage::Waiting(done)),
            returned: Condvar::new(),
        }
    }

    /// Calls `done`, unless the job already finished or was cancelled.
    pub fn finish(&self, result: Result<Reply, ApiError>) {
        let done = {
            let mut stage = lock(&self.stage);
            match std::mem::replace(&mut *stage, Stage::Over) {
                Stage::Waiting(done) => {
                    *stage = Stage::Calling(thread::current().id());
                    done
                }
                other => {
                    *stage = other;
                    return;
                }
            }
        };
        let _over = Over(self);
        if catch_unwind(AssertUnwindSafe(|| done(result))).is_err() {
            tracing::error!("the receiver of a service result panicked");
        }
    }

    pub fn over(&self) -> bool {
        matches!(*lock(&self.stage), Stage::Over)
    }

    /// During shutdown, suppress work that has not been claimed, then let the thread drain.
    pub fn suppress(&self) {
        let unused = {
            let mut stage = lock(&self.stage);
            match &*stage {
                Stage::Waiting(_) => Some(std::mem::replace(&mut *stage, Stage::Over)),
                _ => None,
            }
        };
        drop(unused);
    }

    /// After this returns, `done` is not running and never will be. A `done` that is running on
    /// another thread right now is waited for; one that cancels itself is not.
    pub fn cancel(&self) {
        let mut stage = lock(&self.stage);
        loop {
            match &*stage {
                Stage::Waiting(_) => {
                    let unused = std::mem::replace(&mut *stage, Stage::Over);
                    drop(stage);
                    drop(unused);
                    return;
                }
                Stage::Calling(thread) if *thread != thread::current().id() => {
                    stage = wait(&self.returned, stage);
                }
                Stage::Calling(_) | Stage::Over => return,
            }
        }
    }
}

/// Marks a completion as over even when `done` panics.
struct Over<'a>(&'a Completion);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        *lock(&self.0.stage) = Stage::Over;
        self.0.returned.notify_all();
    }
}

type Hook = Box<dyn FnOnce() + Send>;

/// Tells a running job to give up, because it was cancelled or its time is up.
#[derive(Default)]
pub struct Abort(Mutex<AbortState>);

#[derive(Default)]
struct AbortState {
    aborted: bool,
    hook: Option<Hook>,
}

impl Abort {
    /// `hook` unblocks whatever the job is about to wait for. It runs at once when the job was
    /// already aborted.
    pub fn on_abort(&self, hook: impl FnOnce() + Send + 'static) {
        let mut state = lock(&self.0);
        if state.aborted {
            drop(state);
            hook();
        } else {
            state.hook = Some(Box::new(hook));
        }
    }

    pub fn abort(&self) {
        let hook = {
            let mut state = lock(&self.0);
            state.aborted = true;
            state.hook.take()
        };
        if let Some(hook) = hook {
            hook();
        }
    }

    pub fn aborted(&self) -> bool {
        lock(&self.0).aborted
    }
}

thread_local! {
    static SERVICE_THREADS: Cell<usize> = const { Cell::new(0) };
}

/// Counts service threads for shutdown.
#[derive(Clone, Default)]
pub struct Threads(Arc<(Mutex<usize>, Condvar)>);

impl Threads {
    pub fn spawn(&self, name: &str, run: impl FnOnce() + Send + 'static) -> io::Result<()> {
        *lock(&self.0.0) += 1;
        let running = Running(self.clone());
        thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                SERVICE_THREADS.set(Arc::as_ptr(&running.0.0) as usize);
                let _running = running;
                run();
            })
            .map(drop)
    }

    /// Waits until every thread has ended, at most `limit`: a name lookup or a connection attempt
    /// cannot be interrupted and may outlast it.
    pub fn wait(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        let mut count = lock(&self.0.0);
        let own = usize::from(SERVICE_THREADS.get() == Arc::as_ptr(&self.0) as usize);
        while *count > own {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            count = wait_timeout(&self.0.1, count, left);
        }
        true
    }
}

struct Running(Threads);

impl Drop for Running {
    fn drop(&mut self) {
        *lock(&self.0.0.0) -= 1;
        self.0.0.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[test]
    fn done_runs_once_however_often_it_finishes() {
        let calls = Arc::new(AtomicU32::new(0));
        let seen = calls.clone();
        let completion = Completion::new(Box::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        }));
        completion.finish(Ok(Reply::Done));
        completion.finish(Ok(Reply::Done));
        completion.cancel();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn done_never_runs_once_cancel_has_returned() {
        for _ in 0..2000 {
            let cancelled = Arc::new(Mutex::new(false));
            let seen = cancelled.clone();
            let completion = Arc::new(Completion::new(Box::new(move |_| {
                assert!(!*lock(&seen), "done ran after cancel returned");
            })));
            let other = completion.clone();
            let finisher = thread::spawn(move || other.finish(Ok(Reply::Done)));
            completion.cancel();
            *lock(&cancelled) = true;
            finisher.join().unwrap();
        }
    }

    #[test]
    fn a_done_that_cancels_itself_does_not_deadlock() {
        let slot: Arc<Mutex<Option<Arc<Completion>>>> = Arc::default();
        let inner = slot.clone();
        let completion = Arc::new(Completion::new(Box::new(move |_| {
            let me = lock(&inner).take().unwrap();
            me.cancel();
        })));
        *lock(&slot) = Some(completion.clone());
        completion.finish(Ok(Reply::Done));
    }

    #[test]
    fn a_hook_set_after_the_abort_runs_at_once() {
        let abort = Abort::default();
        abort.abort();
        let ran = Arc::new(AtomicU32::new(0));
        let seen = ran.clone();
        abort.on_abort(move || {
            seen.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(ran.load(Ordering::SeqCst), 1);
        assert!(abort.aborted());
    }

    #[test]
    fn waiting_for_threads_ends_with_the_last_one() {
        let threads = Threads::default();
        threads
            .spawn("short", || thread::sleep(Duration::from_millis(20)))
            .unwrap();
        assert!(!threads.wait(Duration::ZERO));
        assert!(threads.wait(Duration::from_secs(5)));
    }
}
