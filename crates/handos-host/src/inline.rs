//! A host and its scripts on one thread, with the time given from outside: for tests, and to
//! render a recording without a desktop.

use std::sync::Arc;

use handos_model::Ids;
use handos_platform::{Desktop, System};
use handos_proto::HandFrame;
use handos_script::{Bundle, Ceilings, Limits, LoadError, Notice, Options, Runtime, World};

use crate::{Config, Host, StandIn, Step};

/// Scripts that always have something more to do give way to the next frame after this many turns.
const TURNS: usize = 200;

pub struct Inline<D> {
    pub host: Host,
    pub runtime: Runtime,
    pub services: Arc<StandIn>,
    pub desktop: D,
    /// What the scripts printed and where they failed.
    pub notices: Vec<Notice>,
    now_us: u64,
}

impl<D: Desktop> Inline<D> {
    /// `settings` is what scripts read as `h.config`.
    pub fn new(
        config: Config,
        settings: serde_json::Value,
        services: StandIn,
        desktop: D,
        now_us: u64,
    ) -> Self {
        let world = World::default();
        let services = Arc::new(services);
        let features = System::features(&desktop);
        let mut limits = Limits::default();
        if cfg!(debug_assertions) {
            // Scripts run many times slower, which is no reason for a test to fail.
            limits.hard_ms *= 20.0;
        }
        let options = Options {
            services: services.clone(),
            ids: Ids::default(),
            world: world.clone(),
            limits,
            ceilings: Ceilings::default(),
            features: features
                .names()
                .into_iter()
                .filter(|(_, has)| *has)
                .map(|(name, _)| name.into())
                .collect(),
            config: settings,
            allow_eval: false,
        };
        services.tick(now_us);
        Self {
            host: Host::new(config, world),
            runtime: Runtime::new(options, Arc::new(|| {})),
            services,
            desktop,
            notices: Vec::new(),
            now_us,
        }
    }

    pub fn now_us(&self) -> u64 {
        self.now_us
    }

    pub fn load(&mut self, bundle: Bundle) -> Result<u32, LoadError> {
        let result = self.runtime.apply(bundle, self.now_us);
        self.settle();
        result
    }

    /// Lets time pass until `now_us`, then takes in a frame.
    pub fn frame(&mut self, frame: &HandFrame, now_us: u64) -> Step {
        self.advance(now_us);
        let step = self.host.on_frame(frame, self.now_us, &mut self.desktop);
        self.settle();
        step
    }

    /// Runs every timer until `until_us`, in order.
    pub fn advance(&mut self, until_us: u64) {
        loop {
            let deadlines = [
                self.host.deadline(),
                self.runtime.next_deadline(),
                self.services.deadline(),
            ];
            let due = deadlines.into_iter().flatten().min();
            let Some(due) = due.filter(|due| *due <= until_us) else {
                break;
            };
            // Somebody who is late does not turn the clock back, and nobody may stop it.
            self.now_us = due.max(self.now_us + 1);
            self.tick();
        }
        self.now_us = self.now_us.max(until_us);
        self.tick();
    }

    fn tick(&mut self) {
        self.services.tick(self.now_us);
        self.host.tick(self.now_us, &mut self.desktop);
        self.settle();
    }

    /// Passes events and commands to and fro until nobody has anything to say.
    pub fn settle(&mut self) {
        for _ in 0..TURNS {
            self.host.collect(&mut self.desktop);
            for event in self.host.take_events() {
                self.runtime.handle(event);
            }
            let worked = self.runtime.step(self.now_us);
            self.notices.append(&mut self.runtime.take_notices());
            let commands = self.runtime.take_commands();
            if !worked && commands.is_empty() {
                break;
            }
            self.host.apply(commands, self.now_us, &mut self.desktop);
        }
    }
}
