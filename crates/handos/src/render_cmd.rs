//! `handos trace render`: what a choreography or a recording looks and sounds like, as a video, and
//! what it does, as a list. No camera, desktop, GPU or loudspeaker is needed, only `ffmpeg`.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, bail, ensure};
use handos_host::{Config, Heard, Inline, StandIn, scenario::Scenario};
use handos_model::{item::TextAlign, service::Sound};
use handos_platform::DisplayList;
use handos_proto::HandFrame;
use handos_render::{Canvas, Measure as _, Panel, Prim, TextEngine, TextRun};
use handos_script::{Bundle, Ceilings};
use handos_services::{HostServices, Synth, wav};
use serde_json::{Value, json};

use crate::{
    film::{Backdrop, Film},
    notice,
    studio::Studio,
    trace_cmd,
};

/// Pictures a second in a choreography.
const CAMERA_FPS: u32 = 30;
const SAMPLE_RATE: u32 = 48_000;
/// From the tracker to the screen, on top of what the tracker itself takes.
const DELIVERY_US: u64 = 3_000;

pub struct RenderOptions {
    pub config: Config,
    pub bundle: Bundle,
    /// What scripts read as `h.config`.
    pub settings: Value,
    /// What `permissions:` allows.
    pub ceilings: Ceilings,
    /// Do not wait for the choreography to wake it.
    pub awake: bool,
    pub size: [u32; 2],
    /// The desktop is this many logical pixels high, whatever the size of the video, so that a
    /// script always has the same room.
    pub desktop_height: f32,
    pub fps: u32,
    pub behind: Behind,
    /// Write what the choreography says at the bottom of the picture.
    pub captions: bool,
    /// Loads the pictures that scripts show.
    pub services: Arc<HostServices>,
    /// The video.
    pub out: Option<PathBuf>,
    /// The list of what happened, a line of JSON each.
    pub events: Option<PathBuf>,
}

/// What is behind the hands and the things in the air.
pub enum Behind {
    /// `#rrggbb`, a picture or a video.
    Background(String),
    /// The film the camera took, as in a mirror.
    Camera(PathBuf),
}

/// What happens in front of the camera.
pub struct Performance {
    pub frames: Vec<HandFrame>,
    /// What it is, or what the person in the recording was asked to do.
    pub scenario: Option<Scenario>,
    /// The script it is for.
    pub script: Option<PathBuf>,
    /// The hands of the choreography itself, not a recording.
    pub made_up: bool,
}

impl Performance {
    /// Reads a choreography or a recording. `scene` is the choreography that was recorded.
    pub fn read(file: &Path, scene: Option<&Path>) -> Result<Self> {
        let made_up = file.extension().is_some_and(|ending| ending == "json");
        let scene = scene.or(made_up.then_some(file));
        let scenario = scene.map(read_scenario).transpose()?;
        let script = scene
            .zip(scenario.as_ref())
            .and_then(|(path, scenario)| Some(path.parent()?.join(scenario.script.as_ref()?)));
        let frames = if made_up {
            read_scenario(file)?.frames(CAMERA_FPS, 1_000_000).collect()
        } else {
            trace_cmd::frames(file)?
        };
        Ok(Self {
            frames,
            scenario,
            script,
            made_up,
        })
    }
}

fn read_scenario(file: &Path) -> Result<Scenario> {
    let json = std::fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?;
    Scenario::parse(&json).with_context(|| format!("read {}", file.display()))
}

/// Puts the hands where they are in a camera picture that fills a screen of this size.
pub fn follow_picture(config: &mut Config, [width, height]: [u32; 2]) {
    let wider = width as f32 / height as f32 / config.camera_aspect;
    let seen = [1.0 / wider, wider].map(|part| part.min(1.0));
    let [down, across] = seen.map(|part| [(1.0 - part) / 2.0, (1.0 + part) / 2.0]);
    config.mapping_box = [[across[0], down[0]], [across[1], down[1]]];
    config.hand_scale = wider.max(1.0);
}

/// Runs it all, and writes the video and the list that are asked for.
pub fn render(performance: &Performance, options: RenderOptions) -> Result<()> {
    let Performance {
        frames, scenario, ..
    } = performance;
    let [Some(first), Some(last)] = [frames.first(), frames.last()] else {
        bail!("there is not a single frame to render");
    };
    let [width, height] = options.size;
    ensure!(
        (64..=7680).contains(&width)
            && (64..=4320).contains(&height)
            && width % 2 + height % 2 == 0,
        "a video needs an even width and height, at least 64x64"
    );
    ensure!(
        (1..=240).contains(&options.fps),
        "1 to 240 pictures a second"
    );
    let scale = height as f32 / options.desktop_height;
    let desktop = [width as f32 / scale, options.desktop_height];
    let behind = match &options.behind {
        Behind::Background(what) => Backdrop::open(what, options.size, options.fps)?,
        Behind::Camera(film) => {
            let aspect = options.config.camera_aspect;
            Backdrop::mirror(film, aspect, options.size, options.fps)?
        }
    };
    let studio = Studio::new(desktop, scale, behind);
    let answers = scenario.as_ref().map(|s| s.answers.clone());
    let stand_in = StandIn::new(answers.unwrap_or_default(), Some(options.services));
    let start_us = first.t_capture_us;
    let mut inline = Inline::new(options.config, options.settings, stand_in, studio, start_us);
    inline.runtime.permit(options.ceilings);
    inline.load(options.bundle)?;
    // A choreography wakes handOs itself, unless it is told otherwise.
    if scenario.is_none() || options.awake {
        inline.host.wake(start_us, &mut inline.desktop);
    }

    let mut film = match options.out {
        Some(_) => Some(Film::create(options.size, options.fps)?),
        None => None,
    };
    let mut log = Log::new(start_us, inline.host.mode());
    let mut canvas = Canvas::new(width, height);
    let mut text = TextEngine::new();
    let mut picture = Vec::new();
    let count = (last.t_capture_us - start_us) * u64::from(options.fps) / 1_000_000 + 1;
    let mut frames = frames.iter().peekable();
    for n in 0..count {
        let now_us = start_us + n * 1_000_000 / u64::from(options.fps);
        let arrives = |frame: &&HandFrame| {
            let sent_us = frame.t_emit_us.max(frame.t_capture_us);
            sent_us + DELIVERY_US <= now_us
        };
        while let Some(frame) = frames.next_if(arrives) {
            let sent_us = frame.t_emit_us.max(frame.t_capture_us);
            inline.frame(frame, sent_us + DELIVERY_US);
            log.take(&mut inline);
        }
        inline.advance(now_us);
        log.take(&mut inline);
        let Some(film) = &mut film else {
            continue;
        };
        let mut list = inline.desktop.list.clone();
        if let Some(at) = inline.desktop.pointer {
            list.0.splice(0..0, pointer(at));
        }
        let seconds = (now_us - start_us) as f32 * 1e-6;
        let spoken = scenario
            .as_ref()
            .filter(|_| options.captions && performance.made_up);
        if let Some(words) = spoken.and_then(|scenario| scenario.say(seconds)) {
            caption(words, desktop, &mut text, &mut list);
        }
        canvas.draw(&list, scale, &mut text);
        picture.clone_from(&inline.desktop.behind.picture);
        canvas.over(&mut picture);
        inline.desktop.behind.next()?;
        film.add(&picture)?;
    }

    let heard = inline.services.heard();
    if let Some(path) = &options.events {
        let lines = log.lines(&heard);
        std::fs::write(path, lines).with_context(|| format!("write {}", path.display()))?;
    }
    if let Some((film, out)) = film.zip(options.out) {
        let seconds = count as f64 / f64::from(options.fps);
        let samples = sound(&heard, start_us, seconds);
        film.finish(&wav::encode(SAMPLE_RATE, 2, &samples), &out)?;
    }
    Ok(())
}

/// What happened and when.
struct Log {
    start_us: u64,
    mode: String,
    lines: Vec<(u64, Value)>,
}

impl Log {
    fn new(start_us: u64, mode: &str) -> Self {
        Self {
            start_us,
            mode: mode.into(),
            lines: Vec::new(),
        }
    }

    /// Writes down what is new.
    fn take(&mut self, inline: &mut Inline<Studio>) {
        let now_us = inline.now_us();
        let mut write = |line: Value| self.lines.push((now_us, line));
        if inline.host.mode() != self.mode {
            self.mode = inline.host.mode().to_owned();
            write(json!({ "what": "mode.changed", "mode": self.mode }));
        }
        for notice in inline.notices.drain(..) {
            notice::log(&notice);
            if let Some((topic, mut line)) = notice::announcement(&notice) {
                line["what"] = topic.into();
                write(line);
            }
        }
        inline.desktop.acts.drain(..).for_each(write);
    }

    /// All of it with the sounds, in the order of time.
    fn lines(mut self, heard: &[(u64, Heard)]) -> String {
        for (t_us, heard) in heard {
            let line = match heard {
                Heard::Sound(Sound::Note(note), _) => {
                    json!({ "what": "sound", "pitch": note.pitch })
                }
                Heard::Sound(..) => json!({ "what": "sound" }),
                Heard::Silence(_) => continue,
            };
            self.lines.push((*t_us, line));
        }
        self.lines.sort_by_key(|(t_us, _)| *t_us);
        let mut text = String::new();
        for (t_us, mut line) in self.lines {
            line["t"] = json!(t_us.saturating_sub(self.start_us) as f64 / 1e6);
            text += &line.to_string();
            text.push('\n');
        }
        text
    }
}

/// Everything that was played, as interleaved stereo.
fn sound(heard: &[(u64, Heard)], start_us: u64, seconds: f64) -> Vec<f32> {
    let mut synth = Synth::new(SAMPLE_RATE);
    let sample = |seconds: f64| (seconds * f64::from(SAMPLE_RATE)) as usize * 2;
    let mut samples = vec![0.0; sample(seconds)];
    let mut done = 0;
    for (t_us, heard) in heard {
        let at = sample(t_us.saturating_sub(start_us) as f64 * 1e-6);
        let at = at.clamp(done, samples.len());
        synth.render(&mut samples[done..at]);
        match heard {
            Heard::Sound(sound, owner) => synth.play(sound.clone(), *owner),
            Heard::Silence(owner) => synth.silence(*owner),
        }
        done = at;
    }
    synth.render(&mut samples[done..]);
    samples
}

/// The mouse pointer: a white arrow with a dark rim.
fn pointer([x, y]: [f32; 2]) -> Vec<Prim> {
    const ARROW: [[f32; 2]; 5] = [
        [0.0, 0.0],
        [0.0, 17.0],
        [4.0, 13.0],
        [11.0, 12.0],
        [0.0, 0.0],
    ];
    let mut lines = Vec::new();
    for (width, light) in [(4.0, 0.0), (1.5, 1.0)] {
        lines.extend(ARROW.windows(2).map(|ends| Prim::Line {
            a: [x + ends[0][0], y + ends[0][1]],
            b: [x + ends[1][0], y + ends[1][1]],
            width,
            rgba: [light, light, light, 1.0],
        }));
    }
    lines
}

fn caption(words: &str, [width, height]: [f32; 2], text: &mut TextEngine, list: &mut DisplayList) {
    let run = TextRun {
        text: words.into(),
        font: None,
        size: height * 0.03,
        max_width: Some(width * 0.8),
        align: TextAlign::Center,
    };
    let [w, h] = text.measure(&run);
    let center = [width / 2.0, height * 0.93];
    list.0.push(Prim::Rect(Panel {
        center,
        size: [w + h, h * 1.4],
        rotation: 0.0,
        radius: h * 0.4,
        fill: [0.0, 0.0, 0.0, 0.6],
        border: [0.0; 4],
        border_width: 0.0,
        glow: 0.0,
    }));
    list.0.push(Prim::Text {
        run: Arc::new(run),
        center,
        scale: 1.0,
        rotation: 0.0,
        rgba: [1.0; 4],
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_lie_on_the_picture_whatever_the_shape_of_the_screen() {
        for (size, mapping_box, hand_scale) in [
            // Wider than the picture, whose top and bottom are out of sight.
            ([1920, 1080], [[0.0, 0.125], [1.0, 0.875]], 4.0 / 3.0),
            ([640, 480], [[0.0, 0.0], [1.0, 1.0]], 1.0),
            ([720, 1280], [[0.289, 0.0], [0.711, 1.0]], 1.0),
        ] {
            let mut config = Config::default();
            follow_picture(&mut config, size);
            let off = |a: f32, b: f32| (a - b).abs() > 1e-3;
            let corners = config.mapping_box.as_flattened().iter();
            let elsewhere = corners
                .zip(mapping_box.as_flattened())
                .any(|(a, b)| off(*a, *b));
            assert!(
                !elsewhere && !off(config.hand_scale, hand_scale),
                "{size:?}: {:?}, {}",
                config.mapping_box,
                config.hand_scale
            );
        }
    }
}
