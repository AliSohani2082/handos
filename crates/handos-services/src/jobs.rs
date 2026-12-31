//! The worker threads that run blocking jobs, and the clock that ends the ones that take too long.

use std::{
    collections::{HashMap, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use handos_model::{ApiError, Code, Id, event::Reply, service::Done};

use crate::sync::{Abort, Completion, Threads, lock, wait, wait_timeout};

/// Jobs that run at the same time.
const MAX_RUNNING: usize = 4;
const IDLE: Duration = Duration::from_secs(10);
/// Longer timeouts mean this one; it keeps deadlines representable.
const MAX_TIMEOUT: Duration = Duration::from_secs(24 * 3600);

/// The work of a job. It may block, and must return soon after its [`Abort`] fires; what it
/// returns then is ignored. The instant is its deadline.
pub type Work = Box<dyn FnOnce(&Abort, Instant) -> Result<Reply, ApiError> + Send>;

pub struct Jobs(Arc<Inner>);

struct Inner {
    state: Mutex<State>,
    /// Workers wait here for something to run.
    work: Condvar,
    /// The clock waits here for deadlines.
    deadlines: Condvar,
    threads: Threads,
}

#[derive(Default)]
struct State {
    queue: VecDeque<(Id, Work)>,
    /// Every job whose `done` has not returned yet, queued ones included.
    live: HashMap<Id, Live>,
    active: usize,
    workers: usize,
    clock: bool,
    closed: bool,
}

#[derive(Clone)]
struct Live {
    completion: Arc<Completion>,
    abort: Arc<Abort>,
    deadline: Instant,
    timeout: Duration,
}

impl State {
    /// Takes the job out of the queue, if it is still waiting there.
    fn unqueue(&mut self, id: Id) -> Option<Work> {
        let at = self.queue.iter().position(|(queued, _)| *queued == id)?;
        self.queue.remove(at).map(|(_, work)| work)
    }
}

impl Jobs {
    pub fn new(threads: Threads) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::default(),
            work: Condvar::new(),
            deadlines: Condvar::new(),
            threads,
        }))
    }

    pub fn start(&self, id: Id, timeout: Duration, work: Work, done: Done) {
        let timeout = timeout.min(MAX_TIMEOUT);
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.0.state);
        if state.closed {
            return;
        }
        if state.live.contains_key(&id) {
            drop(state);
            Completion::new(done).finish(Err(ApiError::invalid("a job with this id is running")));
            return;
        }
        if !state.clock {
            let inner = self.0.clone();
            if let Err(err) = self.0.threads.spawn("jobs-clock", move || inner.clock()) {
                drop(state);
                Completion::new(done).finish(Err(ApiError::unsupported(format!(
                    "cannot start a thread: {err}"
                ))));
                return;
            }
            state.clock = true;
        }
        state.live.insert(
            id,
            Live {
                completion: Arc::new(Completion::new(done)),
                abort: Arc::default(),
                deadline,
                timeout,
            },
        );
        state.queue.push_back((id, work));
        self.0.staff(&mut state);
        self.0.deadlines.notify_one();
    }

    pub fn cancel(&self, id: Id) {
        let mut state = lock(&self.0.state);
        let Some(live) = state.live.get(&id).cloned() else {
            return;
        };
        let unused = state.unqueue(id);
        drop(state);
        drop(unused);
        live.completion.cancel();
        live.abort.abort();
        self.0.retire(id, &live.completion);
    }

    /// Cancels everything and lets the threads end.
    pub fn close(&self) {
        let (live, queued) = {
            let mut state = lock(&self.0.state);
            state.closed = true;
            (
                std::mem::take(&mut state.live),
                std::mem::take(&mut state.queue),
            )
        };
        for job in live.values() {
            job.completion.suppress();
            job.abort.abort();
        }
        drop(queued);
        self.0.work.notify_all();
        self.0.deadlines.notify_all();
    }
}

impl Inner {
    /// Counts workers until their actual work ends, even after their last reply timed out.
    fn staff(self: &Arc<Self>, state: &mut State) {
        if state.closed || state.queue.is_empty() {
            return;
        }
        let wanted = (state.active + state.queue.len()).min(MAX_RUNNING);
        for _ in state.workers..wanted {
            let inner = self.clone();
            match self.threads.spawn("jobs-worker", move || inner.worker()) {
                Ok(()) => state.workers += 1,
                Err(err) => {
                    tracing::warn!("cannot start a worker thread: {err}");
                    break;
                }
            }
        }
        self.work.notify_all();
    }

    /// Forgets a job whose completion is over, which makes room for the next one.
    fn retire(self: &Arc<Self>, id: Id, completion: &Arc<Completion>) {
        let mut state = lock(&self.state);
        if state
            .live
            .get(&id)
            .is_some_and(|live| Arc::ptr_eq(&live.completion, completion))
        {
            state.live.remove(&id);
        }
        self.staff(&mut state);
    }

    fn worker(self: Arc<Self>) {
        while let Some((id, live, work)) = self.next() {
            let mut result = Err(timed_out(live.timeout));
            if Instant::now() < live.deadline && !live.abort.aborted() {
                result = catch_unwind(AssertUnwindSafe(|| work(&live.abort, live.deadline)))
                    .unwrap_or_else(|_| {
                        Err(ApiError::unsupported("the service failed; see the log"))
                    });
            }
            if Instant::now() >= live.deadline {
                live.abort.abort();
                result = Err(timed_out(live.timeout));
            }
            // Before retiring: `cancel` must find the job for as long as `done` may run.
            live.completion.finish(result);
            lock(&self.state).active -= 1;
            self.retire(id, &live.completion);
        }
    }

    /// Waits for a job to run. `None` ends the worker.
    fn next(&self) -> Option<(Id, Live, Work)> {
        let mut state = lock(&self.state);
        let give_up = Instant::now() + IDLE;
        loop {
            if !state.closed
                && let Some((id, work)) = state.queue.pop_front()
            {
                if let Some(live) = state.live.get(&id).cloned() {
                    state.active += 1;
                    return Some((id, live, work));
                }
                continue;
            }
            let left = give_up.saturating_duration_since(Instant::now());
            if state.closed || left.is_zero() {
                state.workers -= 1;
                return None;
            }
            state = wait_timeout(&self.work, state, left);
        }
    }

    /// Ends jobs at their deadline, whether they are running or still queued.
    fn clock(self: Arc<Self>) {
        let mut state = lock(&self.state);
        while !state.closed {
            let now = Instant::now();
            let due = state
                .live
                .iter()
                .find(|(_, live)| live.deadline <= now)
                .map(|(id, live)| (*id, live.clone()));
            if let Some((id, live)) = due {
                let unused = state.unqueue(id);
                drop(state);
                drop(unused);
                live.abort.abort();
                live.completion.finish(Err(timed_out(live.timeout)));
                self.retire(id, &live.completion);
                state = lock(&self.state);
                continue;
            }
            state = match state.live.values().map(|live| live.deadline).min() {
                Some(next) => {
                    wait_timeout(&self.deadlines, state, next.saturating_duration_since(now))
                }
                None => wait(&self.deadlines, state),
            };
        }
    }
}

pub fn timed_out(timeout: Duration) -> ApiError {
    ApiError::new(
        Code::Timeout,
        format!("no answer within {} s", timeout.as_secs_f32()),
    )
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            mpsc::{self, Receiver},
        },
        thread,
    };

    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    fn jobs() -> (Jobs, Threads) {
        let threads = Threads::default();
        (Jobs::new(threads.clone()), threads)
    }

    fn answer() -> (Done, Receiver<Result<Reply, ApiError>>) {
        let (tx, rx) = mpsc::channel();
        let done: Done = Box::new(move |result| {
            let _ = tx.send(result);
        });
        (done, rx)
    }

    /// Runs until it is aborted.
    fn stuck() -> Work {
        Box::new(|abort, _| {
            let (tx, rx) = mpsc::channel::<()>();
            abort.on_abort(move || drop(tx));
            let _ = rx.recv();
            Ok(Reply::Done)
        })
    }

    #[test]
    fn a_job_answers_once() {
        let (jobs, _) = jobs();
        let (done, rx) = answer();
        jobs.start(Id(1), LONG, Box::new(|_, _| Ok(Reply::Done)), done);
        assert!(matches!(rx.recv_timeout(LONG).unwrap(), Ok(Reply::Done)));
        assert!(rx.recv().is_err(), "done was dropped after its only call");
        jobs.close();
    }

    #[test]
    fn done_is_never_called_after_cancel_even_when_the_job_ends_at_that_moment() {
        let (jobs, threads) = jobs();
        let violation = Arc::new(AtomicBool::new(false));
        for round in 0..1500_u64 {
            let calls = Arc::new(AtomicUsize::new(0));
            let cancelled = Arc::new(AtomicBool::new(false));
            let (seen, gone) = (calls.clone(), cancelled.clone());
            let late = violation.clone();
            let done: Done = Box::new(move |_| {
                if gone.load(Ordering::SeqCst) {
                    late.store(true, Ordering::SeqCst);
                }
                seen.fetch_add(1, Ordering::SeqCst);
            });
            let id = Id(round);
            jobs.start(id, LONG, Box::new(|_, _| Ok(Reply::Done)), done);
            for _ in 0..(round % 40) * 20 {
                std::hint::spin_loop();
            }
            jobs.cancel(id);
            cancelled.store(true, Ordering::SeqCst);
            assert!(calls.load(Ordering::SeqCst) <= 1);
        }
        jobs.close();
        assert!(threads.wait(Duration::from_secs(5)));
        assert!(!violation.load(Ordering::SeqCst), "done after cancel");
    }

    #[test]
    fn a_job_that_ends_at_its_deadline_still_answers_exactly_once() {
        let (jobs, _) = jobs();
        for round in 0..60 {
            let (done, rx) = answer();
            let work: Work = Box::new(|_, deadline| {
                thread::sleep(deadline.saturating_duration_since(Instant::now()));
                Ok(Reply::Done)
            });
            jobs.start(Id(round), Duration::from_millis(3), work, done);
            assert_eq!(
                rx.recv_timeout(LONG).unwrap().unwrap_err().code,
                Code::Timeout
            );
            assert!(rx.recv_timeout(LONG).is_err());
        }
        jobs.close();
    }

    #[test]
    fn a_job_that_takes_too_long_times_out_and_is_aborted() {
        let (jobs, threads) = jobs();
        let (done, rx) = answer();
        jobs.start(Id(1), Duration::from_millis(30), stuck(), done);
        let err = rx.recv_timeout(LONG).unwrap().unwrap_err();
        assert_eq!(err.code, Code::Timeout);
        jobs.close();
        assert!(threads.wait(Duration::from_secs(5)));
    }

    #[test]
    fn waiting_in_the_queue_counts_against_the_timeout() {
        let (jobs, _) = jobs();
        for id in 0..4 {
            jobs.start(Id(id), LONG, stuck(), answer().0);
        }
        let ran = Arc::new(AtomicBool::new(false));
        let seen = ran.clone();
        let (done, rx) = answer();
        let work: Work = Box::new(move |_, _| {
            seen.store(true, Ordering::SeqCst);
            Ok(Reply::Done)
        });
        jobs.start(Id(9), Duration::from_millis(30), work, done);
        let err = rx.recv_timeout(LONG).unwrap().unwrap_err();
        assert_eq!(err.code, Code::Timeout);
        for id in 0..4 {
            jobs.cancel(Id(id));
        }
        jobs.close();
        assert!(!ran.load(Ordering::SeqCst));
    }

    #[test]
    fn at_most_four_jobs_run_at_once_and_all_of_them_finish() {
        let (jobs, _) = jobs();
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();
        for id in 0..24 {
            let (running, most, tx) = (running.clone(), most.clone(), tx.clone());
            let work: Work = Box::new(move |_, _| {
                most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(5));
                running.fetch_sub(1, Ordering::SeqCst);
                Ok(Reply::Done)
            });
            let done: Done = Box::new(move |result| {
                let _ = tx.send(result.is_ok());
            });
            jobs.start(Id(id), LONG, work, done);
        }
        for _ in 0..24 {
            assert!(rx.recv_timeout(LONG).unwrap());
        }
        assert!((2..=4).contains(&most.load(Ordering::SeqCst)));
        jobs.close();
    }

    #[test]
    fn cancelled_work_still_counts_toward_the_worker_limit_until_it_ends() {
        let (jobs, _) = jobs();
        let (release, held) = mpsc::channel::<()>();
        let held = Arc::new(Mutex::new(held));
        let (started, running) = mpsc::channel();
        for id in 0..4 {
            let held = held.clone();
            let started = started.clone();
            // Ignores its abort, like a connection attempt.
            let work: Work = Box::new(move |_, _| {
                started.send(()).unwrap();
                let _ = lock(&held).recv();
                Ok(Reply::Done)
            });
            jobs.start(Id(id), LONG, work, answer().0);
        }
        for _ in 0..4 {
            running.recv_timeout(LONG).unwrap();
        }
        let (done, rx) = answer();
        jobs.start(Id(9), LONG, Box::new(|_, _| Ok(Reply::Done)), done);
        for id in 0..4 {
            jobs.cancel(Id(id));
        }
        assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
        drop(release);
        assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().is_ok());
        jobs.close();
    }

    #[test]
    fn a_job_that_panics_fails_and_the_worker_lives_on() {
        let (jobs, _) = jobs();
        let (done, rx) = answer();
        jobs.start(Id(1), LONG, Box::new(|_, _| panic!("on purpose")), done);
        assert!(rx.recv_timeout(LONG).unwrap().is_err());
        let (done, rx) = answer();
        jobs.start(Id(2), LONG, Box::new(|_, _| Ok(Reply::Done)), done);
        assert!(rx.recv_timeout(LONG).unwrap().is_ok());
        jobs.close();
    }

    #[test]
    fn an_endless_timeout_is_not_an_overflow() {
        let (jobs, _) = jobs();
        let (done, rx) = answer();
        jobs.start(Id(1), Duration::MAX, Box::new(|_, _| Ok(Reply::Done)), done);
        assert!(rx.recv_timeout(LONG).unwrap().is_ok());
        jobs.close();
    }
}
