//! Route worker answers back to the event loop, even if the compositor stops responding.

use std::{
    collections::BTreeMap,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use handos_platform::{PlatformError, SystemReply};

use crate::wayland_error;

pub(crate) type Answer = Result<SystemReply, PlatformError>;
pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub(crate) struct ReplySender {
    tx: mpsc::Sender<(u64, Answer)>,
    wake: Wake,
}

impl ReplySender {
    pub(crate) fn send(&self, id: u64, answer: Answer) {
        if self.tx.send((id, answer)).is_ok() {
            (self.wake)();
        }
    }
}

pub(crate) struct Replies {
    pub(crate) sender: ReplySender,
    rx: mpsc::Receiver<(u64, Answer)>,
    // Each request has a private serial so a late answer cannot consume a reused host token.
    next: u64,
    pending: BTreeMap<u64, (u64, Instant)>,
    timer: Option<mpsc::Sender<Option<Instant>>>,
}

impl Replies {
    pub(crate) fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            sender: ReplySender {
                tx,
                wake: Arc::new(|| {}),
            },
            rx,
            next: 0,
            pending: BTreeMap::new(),
            timer: None,
        }
    }

    pub(crate) fn set_waker(&mut self, wake: Wake) {
        self.sender.wake = wake;
        self.timer = None;
        if !self.pending.is_empty() {
            let _ = self.arm();
        }
    }

    pub(crate) fn start(&mut self, token: u64) -> Result<u64, PlatformError> {
        self.next = self.next.wrapping_add(1);
        let id = self.next;
        self.pending
            .insert(id, (token, Instant::now() + Duration::from_secs(4)));
        if self.pending.len() == 1
            && let Err(e) = self.arm()
        {
            self.pending.remove(&id);
            return Err(e);
        }
        Ok(id)
    }

    pub(crate) fn cancel(&mut self, id: u64) {
        if self.pending.remove(&id).is_some() {
            let _ = self.arm();
        }
    }

    // One sleeping timer for all requests, armed for the oldest still pending.
    fn arm(&mut self) -> Result<(), PlatformError> {
        if self.timer.is_none() {
            let (tx, rx) = mpsc::channel::<Option<Instant>>();
            let wake = self.sender.wake.clone();
            thread::Builder::new()
                .spawn(move || {
                    let mut next = None;
                    loop {
                        next = match next {
                            None => match rx.recv() {
                                Ok(next) => next,
                                Err(_) => break,
                            },
                            Some(end) => match rx
                                .recv_timeout(end.saturating_duration_since(Instant::now()))
                            {
                                Ok(next) => next,
                                Err(mpsc::RecvTimeoutError::Timeout) => {
                                    wake();
                                    None
                                }
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            },
                        };
                    }
                })
                .map_err(wayland_error)?;
            self.timer = Some(tx);
        }
        if let Some(tx) = &self.timer {
            let _ = tx.send(self.pending.values().next().map(|&(_, end)| end));
        }
        Ok(())
    }

    pub(crate) fn take(
        &mut self,
        disconnected: bool,
        mut cancel: impl FnMut(u64),
    ) -> Vec<(u64, Answer)> {
        let before = self.pending.len();
        let mut answers = Vec::new();
        for (id, result) in self.rx.try_iter() {
            if let Some((token, _)) = self.pending.remove(&id) {
                answers.push((token, result));
            }
        }
        let now = Instant::now();
        while let Some((&id, &(token, end))) = self.pending.first_key_value() {
            if !disconnected && now < end {
                break;
            }
            self.pending.remove(&id);
            cancel(id);
            let reason = if disconnected {
                "compositor disconnected"
            } else {
                "desktop request timed out"
            };
            answers.push((token, Err(wayland_error(reason))));
        }
        if before != self.pending.len() {
            let _ = self.arm();
        }
        answers
    }
}
