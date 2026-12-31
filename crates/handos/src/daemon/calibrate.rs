//! The calibration and layout screens: sessions during which the hands do nothing else.

use std::time::{Duration, Instant};

use handos::{
    calibration::Calibration,
    calibration_flow::{self, Event as FlowEvent, Flow},
    configure::configure,
    layout::{Arrangement, Plane, Screen},
    paths,
};
use handos_hands::features::PinchSpace;
use handos_platform::{DisplayList, OutputId, Overlay as _, System as _};
use serde_json::{Value, json};

use super::Daemon;
use crate::control::{self, RpcError};

/// `calibrate.run {output: "*"}`: show the calibration across all screens as arranged.
const ALL_SCREENS: &str = "*";
/// A session ends on its own after this long.
const SESSION_TIMEOUT: Duration = Duration::from_secs(300);
/// The "saved" screen stays up this long after a calibration finishes.
const SAVED_SCREEN: Duration = Duration::from_millis(2500);

/// A calibration session (`calibrate.identify`, `calibrate.run`) on one control connection.
/// Gestures are off while it lasts; it ends when the flow finishes, on timeout, or when that
/// connection closes (Ctrl-C in `handos calibrate`).
pub(super) struct Session {
    pub conn: u64,
    /// The `calibrate.run` request, answered when the flow is done.
    run: Option<Value>,
    output: Option<String>,
    flow: Option<Flow>,
    /// Outputs the session drew on, cleared when it ends.
    drawn: Vec<OutputId>,
    deadline: Instant,
    /// After a saved calibration, the session ends at this time.
    linger: Option<Instant>,
    status: String,
}

fn space_name(space: PinchSpace) -> &'static str {
    match space {
        PinchSpace::Image => "image",
        PinchSpace::World => "world",
        PinchSpace::Local => "local",
    }
}

impl Daemon {
    /// Ends a session that is done or has taken too long.
    pub(super) fn check_session(&mut self) {
        let Some(session) = &self.session else { return };
        let now = Instant::now();
        if session.linger.is_some_and(|at| now >= at) {
            self.end_session();
        } else if now >= session.deadline {
            tracing::warn!("calibration timed out");
            self.fail_session(RpcError::failed(
                "calibration timed out after 5 minutes; run `handos calibrate` again",
            ));
        }
    }

    /// Starts a session on `conn` (or continues its own): gestures off, full tracker rate.
    fn begin_session(&mut self, conn: u64) -> Result<(), RpcError> {
        if self.paused {
            return Err(RpcError::failed(
                "handOs is paused; run `handos resume` first",
            ));
        }
        match &self.session {
            Some(s) if s.conn != conn => {
                Err(RpcError::failed("another calibration is already running"))
            }
            Some(_) => Ok(()),
            None => {
                self.host
                    .set_gestures(false, self.clock.now(), &mut self.desktop);
                self.desktop.release_all();
                self.session = Some(Session {
                    conn,
                    run: None,
                    output: None,
                    flow: None,
                    drawn: Vec::new(),
                    deadline: Instant::now() + SESSION_TIMEOUT,
                    linger: None,
                    status: String::new(),
                });
                tracing::info!("calibration started");
                self.apply_rate();
                Ok(())
            }
        }
    }

    /// Clears what the session drew and gives the pointer back.
    pub(super) fn end_session(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        for id in session.drawn {
            self.desktop.clear(id);
        }
        self.host
            .set_gestures(true, self.clock.now(), &mut self.desktop);
        tracing::info!("calibration ended");
        self.apply_rate();
    }

    pub(super) fn fail_session(&mut self, error: RpcError) {
        if let Some(session) = &mut self.session
            && let Some(id) = session.run.take()
        {
            let conn = session.conn;
            self.reply(conn, &id, Err(error));
        }
        self.end_session();
    }

    fn notify_session(&mut self, params: Value) {
        if let Some(conn) = self.session.as_ref().map(|s| s.conn) {
            self.notify(conn, &control::notification("calibrate.progress", params));
        }
    }

    /// `calibrate.identify`: a big number and the name on every output.
    pub(super) fn identify(&mut self, conn: u64) -> Result<Value, RpcError> {
        self.begin_session(conn)?;
        let focused = self.desktop.focused_output();
        let outputs = self.desktop.outputs();
        let mut listed = Vec::new();
        let mut drawn = Vec::new();
        for (i, o) in outputs.iter().enumerate() {
            let r = o.logical_rect;
            let list =
                calibration_flow::identify(i + 1, &o.name, [r.width as f32, r.height as f32]);
            if self.desktop.draw(o.id, &list).is_ok() {
                drawn.push(o.id);
            }
            listed.push(json!({
                "number": i + 1,
                "name": o.name,
                "width": r.width,
                "height": r.height,
                "focused": focused.as_deref() == Some(o.name.as_str()),
            }));
        }
        if let Some(session) = &mut self.session {
            session.drawn.extend(drawn);
        }
        Ok(json!({ "outputs": listed }))
    }

    /// `layout.preview {screens, selected}`: each connected monitor shows where the arrangement
    /// puts it: its number, size, and which screen touches which of its edges.
    pub(super) fn layout_preview(&mut self, conn: u64, params: &Value) -> Result<Value, RpcError> {
        let screens: Vec<Screen> = params
            .get("screens")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .ok_or_else(|| {
                RpcError::params("expected {\"screens\": [{name, x, y, width, height}]}")
            })?;
        let selected = params
            .get("selected")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.begin_session(conn)?;
        let arrangement = Arrangement::new(screens);
        let mut drawn = Vec::new();
        for o in self.desktop.outputs() {
            let Some(i) = arrangement.screens.iter().position(|s| s.name == o.name) else {
                continue;
            };
            let size = [o.logical_rect.width as f32, o.logical_rect.height as f32];
            let list = calibration_flow::layout_preview(
                &arrangement,
                i,
                selected.as_deref() == Some(o.name.as_str()),
                size,
            );
            if self.desktop.draw(o.id, &list).is_ok() {
                drawn.push(o.id);
            }
        }
        if let Some(session) = &mut self.session {
            for id in drawn {
                if !session.drawn.contains(&id) {
                    session.drawn.push(id);
                }
            }
        }
        Ok(Value::Null)
    }

    /// `calibrate.run {output?, seconds?}`: starts the hands-free flow; answered when it is done.
    pub(super) fn start_run(
        &mut self,
        conn: u64,
        id: Option<Value>,
        params: &Value,
    ) -> Result<(), RpcError> {
        let id = id.ok_or_else(|| RpcError::params("calibrate.run needs an id"))?;
        let seconds = match params.get("seconds") {
            None | Some(Value::Null) => 1.0,
            Some(v) => v
                .as_f64()
                .filter(|s| (0.1..=10.0).contains(s))
                .ok_or_else(|| RpcError::params("seconds must be within 0.1..10"))?,
        };
        let outputs = self.desktop.outputs();
        let output = match params.get("output").and_then(Value::as_str) {
            Some(ALL_SCREENS) if !outputs.is_empty() => Some(ALL_SCREENS.to_owned()),
            Some(name) => Some(
                outputs
                    .iter()
                    .find(|o| o.name == name)
                    .ok_or_else(|| RpcError::params(format!("no output named {name}")))?
                    .name
                    .clone(),
            ),
            None => {
                let focused = self.desktop.focused_output();
                outputs
                    .iter()
                    .find(|o| Some(&o.name) == focused.as_ref())
                    .or_else(|| outputs.first())
                    .map(|o| o.name.clone())
            }
        };
        if self.session.as_ref().is_some_and(|s| s.flow.is_some()) {
            return Err(RpcError::failed("a calibration is already running"));
        }
        self.begin_session(conn)?;
        let measured_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let config = self.host.config();
        let flow = Flow::new(
            config.pointer_hand,
            config.pinch.space,
            seconds,
            measured_at,
        )
        .with_camera_aspect(config.camera_aspect);
        // Only the chosen output keeps a screen (all of them for all screens).
        let all = output.as_deref() == Some(ALL_SCREENS);
        let keep = outputs
            .iter()
            .find(|o| Some(&o.name) == output.as_ref())
            .map(|o| o.id);
        let mut cleared = Vec::new();
        if let Some(session) = &mut self.session {
            session.run = Some(id);
            session.output.clone_from(&output);
            session.flow = Some(flow);
            session.drawn.retain(|&d| {
                let gone = !all && Some(d) != keep;
                if gone {
                    cleared.push(d);
                }
                !gone
            });
        }
        for d in cleared {
            self.desktop.clear(d);
        }
        tracing::info!(
            output = output.as_deref().unwrap_or("none"),
            "calibration running"
        );
        self.session_frame(self.clock.now());
        Ok(())
    }

    /// Advances the flow with the latest hands, reports progress, and draws its screen.
    pub(super) fn session_frame(&mut self, now_us: u64) {
        let role = self.host.config().pointer_hand;
        let hand = self.host.hands().get(role).cloned();
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(flow) = &mut session.flow else {
            return;
        };
        let events = flow.update(hand.as_ref(), now_us);
        let hand_name = flow.hand_name();
        let status = flow.status().label(hand_name);
        let status_changed = status != session.status;
        session.status.clone_from(&status);
        let output = session.output.clone();
        let outputs = self.desktop.outputs();
        let lists: Vec<(OutputId, DisplayList)> = match output.as_deref() {
            // One picture over the desk plane, cut into each monitor's part, so the hand moves
            // from one screen to the next as it does on the desk.
            Some(ALL_SCREENS) => Plane::over(self.arrangement.as_ref(), &outputs)
                .map(|plane| {
                    let b = plane.bounds();
                    let canvas = flow.display_list_scaled(
                        hand.as_ref(),
                        [b.width as f32, b.height as f32],
                        plane.typical_height() / 1080.0,
                    );
                    plane
                        .outputs()
                        .enumerate()
                        .map(|(i, o)| (o.id, plane.project(i, &canvas, [b.x as f32, b.y as f32])))
                        .collect()
                })
                .unwrap_or_default(),
            Some(name) => outputs
                .iter()
                .find(|o| o.name == name)
                .map(|o| {
                    let size = [o.logical_rect.width as f32, o.logical_rect.height as f32];
                    vec![(o.id, flow.display_list(hand.as_ref(), size))]
                })
                .unwrap_or_default(),
            None => Vec::new(),
        };
        for (id, list) in lists {
            match self.desktop.draw(id, &list) {
                Ok(()) => {
                    if let Some(session) = &mut self.session
                        && !session.drawn.contains(&id)
                    {
                        session.drawn.push(id);
                    }
                }
                Err(err) => tracing::debug!(%err, "calibration screen not drawn"),
            }
        }
        for event in events {
            match event {
                FlowEvent::Step { index, step } => self.notify_session(json!({
                    "event": "step",
                    "index": index,
                    "total": calibration_flow::STEPS.len(),
                    "step": step.name(),
                    "instruction": step.instruction(hand_name),
                })),
                FlowEvent::Captured {
                    step,
                    value,
                    stddev,
                } => self.notify_session(json!({
                    "event": "captured", "step": step.name(), "value": value, "stddev": stddev,
                })),
                FlowEvent::Retry { reason } => {
                    self.notify_session(json!({ "event": "retry", "reason": reason }));
                }
                FlowEvent::Done(calibration) => self.finish_session(&calibration),
            }
        }
        if status_changed {
            self.notify_session(json!({ "event": "status", "status": status }));
        }
    }

    /// Saves and applies the result, answers `calibrate.run`, and keeps the saved screen up
    /// for a moment.
    fn finish_session(&mut self, calibration: &Calibration) {
        let saved = paths::calibration_file()
            .ok_or_else(|| RpcError::failed("set HOME to locate calibration.yaml"))
            .and_then(|path| {
                calibration
                    .save(&path)
                    .map(|()| path.clone())
                    .map_err(|e| RpcError::failed(format!("write {}: {e}", path.display())))
            });
        let result = saved.and_then(|path| {
            let applied = self.reload_calibration()?;
            tracing::info!(path = %path.display(), "calibration saved");
            Ok(json!({ "path": path, "applied": applied }))
        });
        let failed = result.is_err();
        if let Some(session) = &mut self.session {
            if let Some(id) = session.run.take() {
                let conn = session.conn;
                self.reply(conn, &id, result);
            }
            if let Some(session) = &mut self.session {
                session.linger = Some(Instant::now() + SAVED_SCREEN);
            }
        }
        if failed {
            self.end_session();
        }
    }

    /// Re-reads `calibration.yaml` and applies its box (unless `handos.yaml` sets one) and pinch.
    pub(super) fn reload_calibration(&mut self) -> Result<Value, RpcError> {
        let calibration = match paths::calibration_file() {
            Some(path) => Calibration::load(&path).map_err(|e| RpcError::failed(e.to_string()))?,
            None => None,
        };
        let (config, sources) = configure(
            &self.settings,
            calibration.as_ref(),
            self.arrangement.as_ref(),
        );
        self.host
            .configure(config, self.clock.now(), &mut self.desktop);
        self.sources = sources;
        tracing::info!(
            source = sources.mapping_box.name(),
            pinch_calibrated = sources.pinch_calibrated,
            "calibration loaded"
        );
        Ok(self.calibration_json())
    }

    pub(super) fn calibration_json(&self) -> Value {
        let config = self.host.config();
        json!({
            "box": { "value": config.mapping_box, "source": self.sources.mapping_box.name() },
            "pinch": {
                "space": space_name(config.pinch.space),
                "open_hu": config.pinch.open_hu,
                "closed_hu": config.pinch.closed_hu,
                "source": if self.sources.pinch_calibrated { "calibration.yaml" } else { "default" },
            },
        })
    }
}
