//! One frame from the camera to the screen, and the commands scripts send in between.

use std::collections::VecDeque;

use handos_gesture::{
    engine::{Engine, TriggerReport},
    modes::{self, LiveMode, ModeChange, Modes, UnknownMode},
};
use handos_hands::{Hands, Quality, Role, identity::index, local::local};
use handos_model::{
    ApiError, Bool, Code, Command, Finger, HandView, HostEvent, Id, Owner, P2, Point, SignalState,
    Snapshot,
    command::{DEFAULT_MODE, Level, SLEEP_MODE},
    event::TriggerEvent,
    item::Prop,
    snapshot::ItemView,
    trigger::{Listen, Resource, Scope},
};
use handos_platform::{Desktop, DisplayList, OutputId, PlatformError};
use handos_proto::HandFrame;
use handos_render::TextEngine;
use handos_scene::{Badge, Feedback, Scene, Tone};
use handos_script::World;

use crate::{
    actions::{Actions, At, By, Whose},
    corner::{PinchView, corner},
    tracking::{Config, Target, Tracking, fast},
};

const ROLES: [Role; 2] = [Role::Left, Role::Right];
/// Hands are drawn where they will be when the picture reaches the screen.
const PREDICT_US: u64 = 8_000;
/// The least time between two pictures while something moves by itself.
const PICTURE_US: u64 = 16_000;
/// The hand that has just woken handOs is still on its way down.
const AFTER_WAKE_US: u64 = 300_000;
/// Without a hand for this long, the tracker drops to its idle rate.
const IDLE_AFTER_US: u64 = 3_000_000;
/// What a replaced generation leaves on the canvas fades out this fast, in seconds.
const SWAP_FADE_S: f32 = 0.15;
const HUD_LINES: usize = 8;

/// How often the host wants to see the hands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rate {
    /// Every camera frame.
    Full,
    /// Hands are there, but nothing is going on.
    Half,
    /// Nobody is there, or handOs sleeps and nobody is about to wake it.
    Idle,
}

#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub rate: Rate,
    /// A display list went to the overlay this frame.
    pub drew: bool,
}

/// What the host is doing, for `handos inspect`.
#[derive(Clone, Debug)]
pub struct Status {
    /// Topmost first.
    pub live: Vec<LiveMode>,
    pub triggers: Vec<TriggerReport>,
    pub claims: Vec<(Resource, Owner)>,
    /// Left, right, in world pixels.
    pub hands: [Option<HandView>; 2],
}

struct Follow {
    id: Id,
    owner: Owner,
    point: Point,
    mode: String,
}

pub struct Host {
    tracking: Tracking,
    engine: Engine,
    scene: Scene,
    modes: Modes,
    feedback: Feedback,
    actions: Actions,
    /// Measures text the way the backend will draw it.
    text: TextEngine,
    signals: SignalState,
    world: Snapshot,
    /// Where the script thread reads the newest snapshot.
    shared: World,
    follows: Vec<Follow>,
    wants_frames: bool,
    /// For the scripts, in order.
    events: Vec<HostEvent>,
    triggers: Vec<TriggerEvent>,
    awake_us: u64,
    /// Choose the focused output again with the next frame.
    woke: bool,
    /// Off while calibrating: hands are still followed, but nothing comes of it.
    gestures: bool,
    /// The user has paused handOs, so scripts may not touch the desktop either.
    paused: bool,
    /// Something is wrong that the badge should say, such as "no camera".
    trouble: Option<String>,
    /// Arrival times of the last frames, while the HUD is on.
    hud: Option<VecDeque<u64>>,
    list: DisplayList,
    drawn: Vec<OutputId>,
    drew_us: u64,
    /// The next picture differs from the last one, whatever the scene says.
    dirty: bool,
    last_hand_us: Option<u64>,
    warned: bool,
}

/// Borrows what [`Actions`] needs, leaving the rest of the host free.
macro_rules! at {
    ($host:ident, $now_us:expr, $desktop:expr) => {
        &mut At {
            now_us: $now_us,
            plane: $host.tracking.plane(),
            world: &$host.world,
            desktop: $desktop,
            out: &mut $host.events,
        }
    };
}

impl Host {
    /// Starts asleep, with no scripts.
    pub fn new(config: Config, shared: World) -> Self {
        let mut host = Self {
            tracking: Tracking::new(config),
            engine: Engine::default(),
            scene: Scene::default(),
            modes: Modes::default(),
            feedback: Feedback::default(),
            actions: Actions::default(),
            text: TextEngine::new(),
            signals: SignalState::default(),
            world: Snapshot::default(),
            shared,
            follows: Vec::new(),
            wants_frames: false,
            events: Vec::new(),
            triggers: Vec::new(),
            awake_us: 0,
            woke: true,
            gestures: true,
            paused: false,
            trouble: None,
            hud: None,
            list: DisplayList::default(),
            drawn: Vec::new(),
            drew_us: 0,
            dirty: true,
            last_hand_us: None,
            warned: false,
        };
        host.world.mode = SLEEP_MODE.into();
        host.default_look();
        host.engine
            .set_modes(&host.modes.live(), 0, &mut host.triggers);
        host.badge();
        host.shared.publish(host.world.clone());
        host
    }

    // ---- frames ----

    /// Takes in one camera frame.
    pub fn on_frame(&mut self, frame: &HandFrame, now_us: u64, desktop: &mut dyn Desktop) -> Step {
        let woke = std::mem::take(&mut self.woke);
        self.tracking
            .arrange(desktop.outputs(), woke, &|| desktop.focused_output());
        self.world.hands = self.tracking.update(frame, now_us);
        self.world.outputs = self.tracking.views();
        self.world.t_us = frame.t_capture_us;
        if self.gestures {
            self.react(now_us, desktop);
        }
        self.show_hud(now_us);
        self.publish();
        let drew = self.draw(now_us, desktop);
        Step {
            rate: self.rate(now_us),
            drew,
        }
    }

    /// The canvas follows the hands, triggers fire and the pointer moves.
    fn react(&mut self, now_us: u64, desktop: &mut dyn Desktop) {
        self.signals.begin_frame(now_us);
        self.scene
            .track(&self.world, now_us, &mut self.text, &mut self.events);
        self.scene.views(&mut self.world.items);
        let scene = &self.scene;
        self.engine.update(
            &self.world,
            now_us,
            &mut |ask| scene.is_candidate(ask.grab, ask.hand, ask.point),
            &mut self.triggers,
        );
        self.deliver(now_us);
        self.scene.views(&mut self.world.items);
        self.follow(now_us, desktop);
        for role in ROLES {
            for finger in Finger::ALL {
                let pinch = self.engine.pinches()[index(role)][finger as usize];
                if pinch.began && self.engine.listens_to(Resource::Pinch(role, finger)) {
                    self.feedback.pinch(pinch.point, now_us);
                }
            }
        }
        self.feedback
            .rings(self.engine.holds().map(|hold| (hold.point, hold.progress)));
    }

    /// Takes the triggers' events to the canvas, or on to the scripts.
    fn deliver(&mut self, now_us: u64) {
        let mut triggers = std::mem::take(&mut self.triggers);
        for event in triggers.drain(..) {
            let grab = self
                .scene
                .on_trigger(&event, &self.world, now_us, &mut self.events);
            if !grab {
                self.events.push(HostEvent::Trigger(event));
            }
        }
        self.triggers = triggers;
        for grab in self.scene.take_dead_grabs() {
            self.engine.unlisten(grab);
        }
    }

    /// Moves the pointer along with `pointer.follow`. It waits while somebody else has the pointer
    /// or the hand, and while a hand is only guessed.
    fn follow(&mut self, now_us: u64, desktop: &mut dyn Desktop) {
        if self.modes.asleep() || now_us < self.awake_us + AFTER_WAKE_US {
            return;
        }
        let live = self.modes.live();
        let best = self
            .follows
            .iter()
            .map(|follow| (modes::level(&follow.mode, &live), follow))
            .filter(|(level, _)| *level > 0)
            .max_by_key(|(level, _)| *level);
        let Some((_, follow)) = best else { return };
        let taken = |resource| self.engine.holder(resource, Some(follow.owner)).is_some();
        let needs = follow.point.hands();
        let ready = ROLES
            .into_iter()
            .filter(|role| needs[index(*role)])
            .all(|role| {
                let hand = self.world.hand(role);
                hand.is_some_and(|hand| hand.quality == Quality::Tracked)
                    && !taken(Resource::Hand(role))
            });
        if !ready || taken(Resource::Pointer) {
            return;
        }
        let Some(to) = self.signals.point(&follow.point, &self.world, now_us) else {
            return;
        };
        let to = match self.tracking.config.target {
            Target::AllOutputs => to,
            // A hand that reaches beyond its output leaves the pointer at the edge.
            _ => clamp(to, self.tracking.rect()),
        };
        self.actions.move_to(to, at!(self, now_us, desktop));
        self.world.pointer = self.actions.pointer();
    }

    fn publish(&mut self) {
        self.world.seq += 1;
        self.shared.publish(self.world.clone());
        if self.wants_frames {
            self.events.push(HostEvent::Frame);
        }
    }

    fn rate(&mut self, now_us: u64) -> Rate {
        let mut hands = self.world.hands.iter().flatten().peekable();
        let nobody = hands.peek().is_none();
        if !nobody {
            self.last_hand_us = Some(now_us);
        }
        let since = *self.last_hand_us.get_or_insert(now_us);
        let quiet = self.modes.asleep() && self.engine.patient()
            || nobody && now_us.saturating_sub(since) >= IDLE_AFTER_US;
        if quiet && !self.tracking.undecided() {
            return Rate::Idle;
        }
        let pinching = self.engine.pinches().iter().flatten().any(|p| p.active);
        let busy =
            !self.modes.asleep() && (pinching || self.wants_frames || !self.scene.is_empty());
        if !nobody && (busy || hands.any(fast)) {
            Rate::Full
        } else {
            Rate::Half
        }
    }

    // ---- what scripts ask for ----

    /// What happened since the last call, for the scripts.
    pub fn take_events(&mut self) -> Vec<HostEvent> {
        std::mem::take(&mut self.events)
    }

    /// Carries out what scripts asked for, in order.
    pub fn apply(&mut self, commands: Vec<Command>, now_us: u64, desktop: &mut dyn Desktop) {
        for command in commands {
            self.run(command, now_us, desktop);
        }
        self.deliver(now_us);
        if self.actions.hiding() {
            self.draw(now_us, desktop);
        }
    }

    fn run(&mut self, command: Command, now_us: u64, desktop: &mut dyn Desktop) {
        match command {
            Command::Swap { setup, .. } => self.swap(setup, now_us, desktop),
            Command::Release { owner, fade } => {
                self.engine.release(owner);
                self.scene.release(owner, fade, now_us);
                self.follows.retain(|follow| follow.owner != owner);
                self.actions.forget(owner, at!(self, now_us, desktop));
                let change = self.modes.release(owner);
                self.modes_changed(change, now_us, desktop);
            }
            Command::Create(spec) => self.scene.create(spec),
            Command::Set { id, props } => self.scene.set(id, props),
            Command::Animate {
                id,
                props,
                seconds,
                easing,
            } => self.scene.animate(id, props, seconds, easing, now_us),
            Command::Remove { id, fade } => self.scene.remove(id, fade, now_us),
            Command::Own { id, owner } => {
                for grab in self.scene.own(id, owner) {
                    self.engine.own(grab, owner);
                }
            }
            Command::Finish { id } => self.scene.finish(id),
            Command::Pluck { id, at, strength } => self.scene.pluck(id, at, strength, now_us),
            Command::Burst(burst) => self.scene.burst(burst, now_us),
            Command::Listen(listen) => self.engine.listen(listen),
            Command::Grab(spec) => {
                self.engine.listen(Listen {
                    id: spec.id,
                    owner: spec.owner,
                    trigger: spec.by.clone(),
                    scope: Scope::Grab {
                        item: spec.item,
                        grace: spec.grace,
                    },
                });
                self.scene.grab(spec);
            }
            Command::Target(spec) => self.scene.target(spec),
            Command::Accept { target, item, ok } => self.scene.accept(target, item, ok),
            Command::Follow {
                id,
                owner,
                point,
                mode,
            } => self.follows.push(Follow {
                id,
                owner,
                point,
                mode,
            }),
            Command::Drop(id) => {
                self.engine.unlisten(id);
                self.scene.drop_registration(id, now_us);
                self.follows.retain(|follow| follow.id != id);
                self.actions
                    .let_go(Whose::Registration(id), at!(self, now_us, desktop));
                let change = self.modes.pop(id);
                self.modes_changed(change, now_us, desktop);
            }
            Command::DefineMode(spec) => {
                self.modes.define(spec);
                self.modes_changed(None, now_us, desktop);
            }
            Command::SetMode(name) => {
                if let Err(error) = self.set_mode(&name, now_us, desktop) {
                    tracing::warn!("{error}");
                }
            }
            Command::PushMode { id, owner, name } => match self.modes.push(id, owner, &name) {
                Ok(change) => self.modes_changed(change, now_us, desktop),
                Err(error) => tracing::warn!("{error}"),
            },
            Command::Sleep => self.sleep(now_us, desktop),
            Command::Wake => self.wake(now_us, desktop),
            Command::Claim { owner, resources } => {
                self.engine
                    .claim(owner, &resources, now_us, &mut self.triggers);
                self.deliver(now_us);
            }
            Command::Desktop {
                owner,
                handler,
                reply,
                action,
            } => {
                if let Some(why) = self.hands_off().filter(|_| action.is_input()) {
                    // Nothing is held any more, so a release has nothing left to do.
                    if !action.is_release() {
                        tracing::debug!(?action, "ignored: {why}");
                    }
                    if let Some(id) = reply {
                        let result = Err(ApiError::new(Code::Asleep, why));
                        self.events.push(HostEvent::Reply { id, result });
                    }
                    return;
                }
                let by = By { owner, handler };
                self.actions
                    .act(by, reply, action, at!(self, now_us, desktop));
                self.world.pointer = self.actions.pointer();
            }
            Command::LetGo { owner, handler } => {
                let by = By { owner, handler };
                self.actions
                    .let_go(Whose::Handler(by), at!(self, now_us, desktop));
            }
            Command::Toast { text, level } => self.toast(&text, level, now_us),
            Command::Feedback(change) => {
                self.feedback.switch(&change);
                self.scene.set_hover_highlight(self.feedback.on().hover);
            }
            Command::WantFrames(on) => self.wants_frames = on,
            Command::Recording(on) => self.feedback.recording(on),
        }
    }

    /// Why scripts may not use the mouse and the keyboard right now, if they may not.
    fn hands_off(&self) -> Option<&'static str> {
        if self.paused {
            Some("handOs is paused")
        } else if !self.gestures {
            Some("handOs is being calibrated")
        } else if self.modes.asleep() {
            Some("handOs is asleep")
        } else {
            None
        }
    }

    /// A new generation takes over: nothing of the old one stays but the mode.
    fn swap(&mut self, setup: Vec<Command>, now_us: u64, desktop: &mut dyn Desktop) {
        self.engine.clear();
        self.scene.clear(SWAP_FADE_S, now_us);
        self.scene.restyle_defaults();
        self.default_look();
        self.follows.clear();
        self.actions
            .stop("other scripts took over", desktop, &mut self.events);
        self.wants_frames = false;
        self.feedback.reset();
        self.feedback.recording(false);
        self.scene.set_hover_highlight(true);
        let mut specs = Vec::new();
        let mut rest = Vec::new();
        for command in setup {
            match command {
                Command::DefineMode(spec) => specs.push(spec),
                command => rest.push(command),
            }
        }
        let change = self.modes.reload(specs);
        self.modes_changed(change, now_us, desktop);
        for command in rest {
            self.run(command, now_us, desktop);
        }
    }

    /// Skeletons are on the canvas like everything else, so the setting is only their default.
    fn default_look(&mut self) {
        if !self.tracking.config.skeleton {
            for id in Id::SKELETON {
                self.scene.set(id, vec![Prop::Visible(Bool::Const(false))]);
            }
        }
    }

    // ---- modes ----

    /// Which bindings are live may have changed, and with `change` the topmost mode did.
    fn modes_changed(
        &mut self,
        change: Option<ModeChange>,
        now_us: u64,
        desktop: &mut dyn Desktop,
    ) {
        self.engine
            .set_modes(&self.modes.live(), now_us, &mut self.triggers);
        let Some(ModeChange { previous, name }) = change else {
            return self.deliver(now_us);
        };
        tracing::info!(mode = name, "mode changed");
        if name == SLEEP_MODE {
            self.engine.cancel_all(now_us, &mut self.triggers);
        }
        self.deliver(now_us);
        if name == SLEEP_MODE {
            self.actions
                .stop("handOs went to sleep", desktop, &mut self.events);
        }
        if previous == SLEEP_MODE {
            self.awake_us = now_us;
            self.woke = true;
        }
        self.world.mode.clone_from(&name);
        self.badge();
        self.dirty = true;
        self.events.push(HostEvent::Mode { name, previous });
    }

    fn badge(&mut self) {
        let (text, tone) = match &self.trouble {
            Some(trouble) => (trouble.as_str(), Tone::Warning),
            None if self.modes.asleep() => ("asleep", Tone::Asleep),
            None if self.modes.top() == DEFAULT_MODE => ("handOs", Tone::Normal),
            None => (self.modes.badge(), Tone::Normal),
        };
        self.feedback.badge(Badge {
            text: text.into(),
            tone,
        });
    }

    /// The topmost mode.
    pub fn mode(&self) -> &str {
        self.modes.top()
    }

    pub fn asleep(&self) -> bool {
        self.modes.asleep()
    }

    pub fn set_mode(
        &mut self,
        name: &str,
        now_us: u64,
        desktop: &mut dyn Desktop,
    ) -> Result<(), UnknownMode> {
        let change = self.modes.set(name)?;
        self.modes_changed(change, now_us, desktop);
        Ok(())
    }

    pub fn sleep(&mut self, now_us: u64, desktop: &mut dyn Desktop) {
        let change = self.modes.sleep();
        self.modes_changed(change, now_us, desktop);
    }

    pub fn wake(&mut self, now_us: u64, desktop: &mut dyn Desktop) {
        let change = self.modes.wake();
        self.modes_changed(change, now_us, desktop);
    }

    pub fn toggle(&mut self, now_us: u64, desktop: &mut dyn Desktop) {
        if self.modes.asleep() {
            self.wake(now_us, desktop);
        } else {
            self.sleep(now_us, desktop);
        }
    }

    // ---- the rest of the daemon ----

    /// When [`Host::tick`] has something to do; `None` until the next frame or command.
    pub fn deadline(&self) -> Option<u64> {
        let picture = self.animating().then_some(self.drew_us + PICTURE_US);
        self.actions.deadline().into_iter().chain(picture).min()
    }

    fn animating(&self) -> bool {
        self.gestures
            && !self.actions.hiding()
            && (self.dirty
                || self.feedback.animating()
                || !self.modes.asleep() && self.scene.animating())
    }

    /// Goes on with what does not wait for a frame: typing, animations, pictures.
    pub fn tick(&mut self, now_us: u64, desktop: &mut dyn Desktop) {
        self.actions.play(at!(self, now_us, desktop));
        self.world.pointer = self.actions.pointer();
        if self.animating() && now_us >= self.drew_us + PICTURE_US {
            self.draw(now_us, desktop);
        }
    }

    /// Passes on what the desktop has answered. Call it after every dispatch.
    pub fn collect(&mut self, desktop: &mut dyn Desktop) {
        let replies = desktop.take_replies();
        if !replies.is_empty() {
            self.dirty |= self.actions.hiding();
            self.actions.answer(replies, &mut self.events);
        }
    }

    pub fn toast(&mut self, text: &str, level: Level, now_us: u64) {
        self.feedback.toast(text, level, now_us);
    }

    /// What is wrong, for the badge; `None` when all is well.
    pub fn set_trouble(&mut self, trouble: Option<&str>) {
        if self.trouble.as_deref() != trouble {
            self.trouble = trouble.map(str::to_owned);
            self.badge();
        }
    }

    pub fn set_hud(&mut self, on: bool) {
        self.hud = on.then(VecDeque::new);
        if !on {
            self.feedback.hud(None);
        }
    }

    pub fn status(&self) -> Status {
        let pinches = ROLES.map(|role| Finger::ALL.map(|finger| Resource::Pinch(role, finger)));
        let hands = ROLES.map(Resource::Hand);
        let claims = hands
            .into_iter()
            .chain(pinches.into_iter().flatten())
            .chain([Resource::Pointer, Resource::Keyboard])
            .filter_map(|resource| Some((resource, self.engine.holder(resource, None)?.owner)));
        Status {
            live: self.modes.live(),
            triggers: self.engine.report(),
            claims: claims.collect(),
            hands: self.world.hands.clone(),
        }
    }

    /// Where scripts' items are, as of the last frame.
    pub fn items(&self) -> impl Iterator<Item = (Id, &ItemView)> {
        let items = self.world.items.iter().map(|(id, view)| (*id, view));
        items.filter(|(id, _)| !Id::SKELETON.contains(id))
    }

    pub fn config(&self) -> &Config {
        &self.tracking.config
    }

    /// The conditioned hands of the last frame, for calibration.
    pub fn hands(&self) -> &Hands {
        self.tracking.hands()
    }

    /// The output the hands map onto, by name; `None` with all of them.
    pub fn target(&self) -> Option<&str> {
        self.tracking.target().map(|output| output.name.as_str())
    }

    /// New settings, layout or calibration, from the next frame on. If pinches are measured
    /// differently now, whatever is pinched is let go first.
    pub fn configure(&mut self, config: Config, now_us: u64, desktop: &mut dyn Desktop) {
        if self.tracking.config.pinch != config.pinch {
            self.cancel("pinches are measured differently now", now_us, desktop);
        }
        self.tracking.configure(config);
    }

    /// Turns gestures off for a calibration, and back on after it.
    pub fn set_gestures(&mut self, on: bool, now_us: u64, desktop: &mut dyn Desktop) {
        if self.gestures && !on {
            self.cancel("a calibration began", now_us, desktop);
        }
        self.dirty |= self.gestures != on;
        self.gestures = on;
        if !on {
            self.draw(now_us, desktop);
        }
    }

    /// While handOs is paused, scripts go on but cannot touch the desktop.
    pub fn set_paused(&mut self, paused: bool, now_us: u64, desktop: &mut dyn Desktop) {
        if paused && !self.paused {
            self.cancel("handOs was paused", now_us, desktop);
        }
        self.paused = paused;
    }

    /// Cancels every gesture and lets go of everything that is pressed.
    fn cancel(&mut self, why: &str, now_us: u64, desktop: &mut dyn Desktop) {
        self.engine.cancel_all(now_us, &mut self.triggers);
        self.deliver(now_us);
        self.actions.stop(why, desktop, &mut self.events);
    }

    /// The tracker is gone, and with it the hands. The canvas stays.
    pub fn lose_hands(&mut self, now_us: u64, desktop: &mut dyn Desktop) {
        self.cancel("the camera is gone", now_us, desktop);
        self.tracking.forget_hands();
        self.world.hands = [None, None];
        if self.gestures {
            self.react(now_us, desktop);
        }
        self.publish();
        self.draw(now_us, desktop);
    }

    /// The daemon stops: nothing stays pressed and nothing stays on the screen.
    pub fn close(&mut self, now_us: u64, desktop: &mut dyn Desktop) {
        self.cancel("handOs ends", now_us, desktop);
        for output in self.drawn.drain(..) {
            desktop.clear(output);
        }
    }

    // ---- the picture ----

    /// Draws the canvas and handOs' own signs. True if anything is on the overlay.
    fn draw(&mut self, now_us: u64, desktop: &mut dyn Desktop) -> bool {
        self.drew_us = now_us;
        self.dirty = false;
        let mut list = std::mem::take(&mut self.list);
        list.0.clear();
        let mut corners = Vec::new();
        if self.gestures && !self.actions.hiding() {
            if !self.modes.asleep() {
                let ahead = self.tracking.predicted(now_us + PREDICT_US);
                let hands = std::mem::replace(&mut self.world.hands, ahead);
                self.scene
                    .render(&self.world, now_us, &mut self.text, &mut list);
                self.world.hands = hands;
                corners = self.corners();
            }
            self.feedback
                .render(&self.world.outputs, now_us, &mut self.text, &mut list);
        }
        let home = self.tracking.home();
        let mut shown = Vec::new();
        if let Some(plane) = self.tracking.plane() {
            for (i, output) in plane.outputs().enumerate() {
                let mut local = plane.project(i, &list, [0.0; 2]);
                if Some(output.id) == home {
                    // They are measured in this output's own pixels and lie under everything.
                    local.0.splice(0..0, corners.drain(..));
                }
                if local.is_empty() {
                    continue;
                }
                match desktop.draw(output.id, &local) {
                    Ok(()) => shown.push(output.id),
                    Err(error) => warn_once(&mut self.warned, &error),
                }
            }
        }
        for output in self.drawn.drain(..).filter(|id| !shown.contains(id)) {
            desktop.clear(output);
        }
        self.drawn = shown;
        self.list = list;
        !self.drawn.is_empty()
    }

    /// The small upright hands in the corners of the output with the badge.
    fn corners(&self) -> Vec<handos_platform::Prim> {
        let mut prims = Vec::new();
        let home = self.world.output(None).filter(|_| self.feedback.on().hands);
        let Some([_, _, w, h]) = home.map(|output| output.rect) else {
            return prims;
        };
        let size = self.tracking.home_size().unwrap_or([w, h]);
        for role in ROLES {
            let Some((hand, view)) = self.hands().get(role).zip(self.world.hand(role)) else {
                continue;
            };
            let Some(local) = local(&hand.image, hand.aspect, role) else {
                continue;
            };
            let on = &self.engine.pinches()[index(role)];
            let pinches = [Finger::Index, Finger::Middle].map(|finger| PinchView {
                strength: Some(view.strength(finger)),
                active: on[finger as usize].active,
            });
            let points = self
                .follows
                .iter()
                .any(|follow| follow.point.hands()[index(role)]);
            prims.extend(corner(&local, role, pinches, points, size));
        }
        prims
    }

    fn show_hud(&mut self, now_us: u64) {
        let Some(times) = &mut self.hud else { return };
        times.push_back(now_us);
        while times
            .front()
            .is_some_and(|t| now_us.saturating_sub(*t) > 1_000_000)
        {
            times.pop_front();
        }
        let delay = now_us.saturating_sub(self.world.t_us) as f32 / 1000.0;
        let mut lines = vec![format!(
            "{}  {} fps  {delay:.0} ms",
            self.modes.top(),
            times.len()
        )];
        let mut busy: Vec<TriggerReport> = self.engine.report();
        busy.retain(|report| report.score > 0.3 && !matches!(report.state, "blocked"));
        busy.sort_by(|a, b| {
            let rank = |r: &TriggerReport| (r.state == "active", r.state == "pending");
            rank(b).cmp(&rank(a)).then(b.score.total_cmp(&a.score))
        });
        for report in busy.into_iter().take(HUD_LINES) {
            if let Some(trigger) = self.engine.trigger(report.id) {
                let text = trigger.to_string();
                let text: String = text.chars().take(48).collect();
                lines.push(format!("{:.2} {:7} {text}", report.score, report.state));
            }
        }
        self.feedback.hud(Some(lines));
    }
}

fn clamp([x, y]: P2, [left, top, w, h]: [f32; 4]) -> P2 {
    [
        x.max(left).min(left + w - 1.0),
        y.max(top).min(top + h - 1.0),
    ]
}

fn warn_once(warned: &mut bool, error: &PlatformError) {
    if !std::mem::replace(warned, true) {
        tracing::warn!(%error, "cannot draw; trying again with every frame");
    }
}
