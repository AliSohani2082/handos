//! A whole handOs without hardware: a script, a choreography and a desktop that takes notes.
#![allow(dead_code)] // Not every test file uses all of it.

use std::{collections::BTreeMap, fs::File, io::BufReader, path::PathBuf, sync::Arc};

use handos_host::{Config, Inline, Rate, StandIn, scenario::Scenario};
use handos_model::{command::Window, item::ImageData};
use handos_platform::{
    Button, Features, OutputId, OutputInfo, Rect,
    fake::{FakeDesktop, InputCall, OverlayCall},
};
use handos_proto::{Hand, HandFrame, MSG_FRAME, decode_frame, trace::TraceReader};
use handos_script::{Bundle, Notice};
use serde_json::{Value, json};

pub const FPS: u32 = 30;
/// From taking a picture to the hands in it.
const LATENCY_US: u64 = 30_000;

pub struct Stage {
    pub inline: Inline<FakeDesktop>,
    /// When the next frame is due.
    next_us: u64,
    /// Scripts are meant to fail.
    pub failing: bool,
    /// Pictures per second.
    pub fps: u32,
}

pub fn repository(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

/// The frames of a recording in `traces/`.
pub fn recording(name: &str) -> Vec<HandFrame> {
    let trace = File::open(repository(&format!("traces/{name}.htrace"))).unwrap();
    let mut trace = TraceReader::new(BufReader::new(trace)).unwrap();
    let mut packet = Vec::new();
    let mut frames = Vec::new();
    while trace.read_packet(&mut packet).unwrap() {
        if packet.first() == Some(&MSG_FRAME) {
            frames.push(decode_frame(&packet).unwrap());
        }
    }
    frames
}

/// Hands, written as `{"left": […], "right": […]}`; see [`Scenario`].
#[track_caller]
pub fn hands(written: &str) -> Scenario {
    let rest = &written.trim()[1..];
    Scenario::parse(&format!(r#"{{"title": "", "about": "", {rest}"#)).unwrap()
}

pub fn output(id: u32, name: &str, [x, y, width, height]: [i32; 4]) -> OutputInfo {
    OutputInfo {
        id: OutputId(id),
        name: name.into(),
        logical_rect: Rect {
            x,
            y,
            width,
            height,
        },
        scale: 1.0,
        physical_mm: [0, 0],
    }
}

impl Stage {
    /// Loads `script` on a 1920 × 1080 desktop, awake.
    pub fn new(script: &str) -> Self {
        Self::with(script, BTreeMap::new(), Config::default())
    }

    #[track_caller]
    pub fn with(script: &str, answers: BTreeMap<String, Vec<Value>>, config: Config) -> Self {
        let mut stage = Self::asleep(script, answers, config);
        let now_us = stage.inline.now_us();
        stage.inline.host.wake(now_us, &mut stage.inline.desktop);
        stage.inline.settle();
        stage
    }

    #[track_caller]
    pub fn asleep(script: &str, answers: BTreeMap<String, Vec<Value>>, config: Config) -> Self {
        let settings = json!({
            "pointer": { "hand": "right", "scroll_gain": 1.0 },
            "clutch": { "wake": "open_palm" },
        });
        let outputs = vec![output(1, "eDP-1", [0, 0, 1920, 1080])];
        Self::on(outputs, script, answers, config, settings)
    }

    #[track_caller]
    pub fn on(
        outputs: Vec<OutputInfo>,
        script: &str,
        answers: BTreeMap<String, Vec<Value>>,
        config: Config,
        settings: Value,
    ) -> Self {
        let mut desktop = FakeDesktop::new(outputs);
        desktop.system.features = Features {
            pointer_absolute: true,
            overlay: true,
            keyboard_unicode: true,
            clipboard: true,
            capture_region: true,
            windows_geometry: true,
            windows_focus: true,
        };
        // Whatever is photographed is white.
        desktop.system.capture = ImageData::new(80, 60, vec![255; 80 * 60 * 4]).map(Arc::new);
        let services = StandIn::new(answers, None);
        let mut inline = Inline::new(config, settings, services, desktop, 1_000_000);
        if let Err(error) = inline.load(Bundle::from_source(script)) {
            panic!("{error}");
        }
        Self {
            inline,
            next_us: 1_000_000,
            failing: false,
            fps: FPS,
        }
    }

    /// Performs a choreography from `scenarios/` with its script, from asleep and as slowly as
    /// [`Scenario::slowed`] makes it, for a camera that takes `fps` pictures a second.
    #[track_caller]
    pub fn scenario(name: &str, (speed, fps): (f32, u32)) -> Self {
        let json = std::fs::read_to_string(repository(&format!("scenarios/{name}.json"))).unwrap();
        let scenario = Scenario::parse(&json).unwrap_or_else(|error| panic!("{name}: {error}"));
        let script = match &scenario.script {
            Some(script) => std::fs::read_to_string(repository("scenarios").join(script)).unwrap(),
            None => handos_script::std_lib::STARTER.to_string(),
        };
        let mut stage = Self::asleep(&script, scenario.answers.clone(), Config::default());
        stage.fps = fps;
        stage.perform(&scenario.slowed(speed));
        stage
    }

    /// Plays [`hands`].
    #[track_caller]
    pub fn play(&mut self, written: &str) -> &mut Self {
        self.perform(&hands(written))
    }

    #[track_caller]
    pub fn perform(&mut self, scenario: &Scenario) -> &mut Self {
        self.retouch(scenario, |_, _| ())
    }

    /// The same, with changes to the hands that a choreography cannot describe. `change` gets the
    /// second and the hands.
    #[track_caller]
    pub fn retouch(&mut self, scenario: &Scenario, change: impl Fn(f32, &mut [Hand])) -> &mut Self {
        let count = (scenario.seconds() * self.fps as f32).ceil() as u32;
        for i in 0..=count {
            let t = i as f32 / self.fps as f32;
            let mut frame = scenario.frame(t, self.next_us, i);
            change(t, &mut frame.hands);
            self.inline.frame(&frame, frame.t_capture_us + LATENCY_US);
            self.next_us = frame.t_capture_us + 1_000_000 / u64::from(self.fps);
            self.no_errors();
        }
        self
    }

    /// Plays [`hands`] to a camera that takes as many pictures as handOs asks for, and returns what
    /// it asked for after each of them.
    #[track_caller]
    pub fn watch(&mut self, written: &str) -> Vec<Rate> {
        let scenario = hands(written);
        let began = self.next_us;
        let mut asked = Vec::new();
        loop {
            let t = (self.next_us - began) as f32 / 1e6;
            if t > scenario.seconds() {
                return asked;
            }
            let frame = scenario.frame(t, self.next_us, asked.len() as u32);
            let step = self.inline.frame(&frame, frame.t_capture_us + LATENCY_US);
            self.no_errors();
            self.next_us += match step.rate {
                Rate::Full => 33_333,
                Rate::Half => 66_667,
                Rate::Idle => 200_000,
            };
            asked.push(step.rate);
        }
    }

    /// Frames without anybody in them.
    pub fn wait(&mut self, seconds: f32) -> &mut Self {
        self.play(&format!(r#"{{"steps": [{{"t": {seconds}, "say": ""}}]}}"#))
    }

    #[track_caller]
    pub fn no_errors(&self) {
        if self.failing {
            return;
        }
        for notice in &self.inline.notices {
            if let Notice::Error {
                message, traceback, ..
            } = notice
            {
                panic!("{message}\n{traceback}");
            }
        }
    }

    pub fn log(&self) -> Vec<String> {
        let text = |notice: &Notice| match notice {
            Notice::Log { text, .. } => Some(text.clone()),
            _ => None,
        };
        self.inline.notices.iter().filter_map(text).collect()
    }

    pub fn mode(&self) -> &str {
        self.inline.host.mode()
    }

    /// How many things scripts have on the canvas.
    pub fn items(&self) -> usize {
        self.inline.runtime.inspect().unwrap().items
    }

    /// Button presses, scrolls and keys since the last call, without the pointer's way.
    pub fn input(&mut self) -> Vec<InputCall> {
        let calls = std::mem::take(&mut self.inline.desktop.input.calls);
        let noted = |call: &InputCall| !matches!(call, InputCall::PointerAbs(..));
        calls.into_iter().filter(noted).collect()
    }

    /// Buttons with the place of the pointer at that moment, since the last call.
    pub fn buttons(&mut self) -> Vec<(Button, bool, [f64; 2])> {
        let mut at = [f64::NAN; 2];
        let mut buttons = Vec::new();
        for call in self.inline.desktop.input.calls.drain(..) {
            match call {
                InputCall::PointerAbs(_, x, y) => at = [x, y],
                InputCall::Button(button, pressed) => buttons.push((button, pressed, at)),
                _ => {}
            }
        }
        buttons
    }

    pub fn windows(&mut self, windows: Vec<Window>) {
        self.inline.desktop.system.windows = windows;
    }

    /// How many shapes the overlay shows now.
    pub fn drawn(&self) -> usize {
        match self.inline.desktop.overlay.calls.last() {
            Some(OverlayCall::Draw(_, list)) => list.0.len(),
            _ => 0,
        }
    }
}
