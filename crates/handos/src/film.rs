//! Videos in and out, through `ffmpeg`.

use std::{
    io::{ErrorKind, Read as _, Write as _},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use tempfile::TempDir;

/// `#rrggbb`.
fn colour(text: &str) -> Result<[u8; 3]> {
    let digits = text.strip_prefix('#').filter(|digits| digits.len() == 6);
    let number = digits.and_then(|digits| u32::from_str_radix(digits, 16).ok());
    let [_, r, g, b] = number
        .with_context(|| format!("{text} is not a colour such as #102030"))?
        .to_be_bytes();
    Ok([r, g, b])
}

/// What is behind the overlay, as opaque RGBA.
pub struct Backdrop {
    pub picture: Vec<u8>,
    /// Where the next pictures come from.
    film: Option<(Child, ChildStdout)>,
}

impl Backdrop {
    /// A colour such as `#102030`, a picture or a video.
    pub fn open(what: &str, size: [u32; 2], fps: u32) -> Result<Self> {
        if !what.starts_with('#') {
            return Self::film(Path::new(what), "", size, fps);
        }
        let [r, g, b] = colour(what)?;
        Ok(Self {
            picture: [r, g, b, 255].repeat((size[0] * size[1]) as usize),
            film: None,
        })
    }

    /// The film a camera took, as in a mirror. What the tracker did not look at because its
    /// pictures have another `aspect` is cut off.
    pub fn mirror(film: &Path, aspect: f32, size: [u32; 2], fps: u32) -> Result<Self> {
        let seen = format!("crop=min(iw\\,ih*{aspect}):min(ih\\,iw/{aspect}),hflip,");
        Self::film(film, &seen, size, fps)
    }

    fn film(path: &Path, first: &str, [width, height]: [u32; 2], fps: u32) -> Result<Self> {
        let cover = format!(
            "{first}scale={width}:{height}:force_original_aspect_ratio=increase,\
             crop={width}:{height},fps={fps}"
        );
        let mut ffmpeg = start(
            ffmpeg()
                .arg("-i")
                .arg(path)
                .args(["-an", "-vf", &cover])
                .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
                .stdout(Stdio::piped()),
        )?;
        let pictures = ffmpeg.stdout.take().context("ffmpeg gives no pictures")?;
        let mut backdrop = Self {
            picture: vec![0; (width * height * 4) as usize],
            film: Some((ffmpeg, pictures)),
        };
        backdrop.next()?;
        ensure!(
            backdrop.film.is_some(),
            "{} is no picture and no video",
            path.display()
        );
        Ok(backdrop)
    }

    /// Goes on to the next picture. The last one stays.
    pub fn next(&mut self) -> Result<()> {
        let Some((_, pictures)) = &mut self.film else {
            return Ok(());
        };
        let mut next = vec![0; self.picture.len()];
        match pictures.read_exact(&mut next) {
            Ok(()) => self.picture = next,
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => {
                if let Some((mut ffmpeg, _)) = self.film.take() {
                    finish(&mut ffmpeg)?;
                }
            }
            Err(error) => return Err(error).context("read the background"),
        }
        Ok(())
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        // A film may be longer than what happens in front of it.
        if let Some((ffmpeg, _)) = &mut self.film {
            let _ = ffmpeg.kill();
            let _ = ffmpeg.wait();
        }
    }
}

/// A video in the making.
pub struct Film {
    scratch: TempDir,
    encoder: Child,
    /// `None` when ffmpeg gave up.
    pictures: Option<ChildStdin>,
}

/// The video before it gets its sound.
const SILENT: &str = "silent.mkv";

impl Film {
    pub fn create([width, height]: [u32; 2], fps: u32) -> Result<Self> {
        let scratch = tempfile::tempdir().context("temporary directory")?;
        let mut encoder = start(
            ffmpeg()
                .args(["-f", "rawvideo", "-pix_fmt", "rgba"])
                .args(["-s", &format!("{width}x{height}"), "-r", &fps.to_string()])
                .args([
                    "-i", "-", "-c:v", "libx264", "-preset", "veryfast", "-crf", "18",
                ])
                .args(["-pix_fmt", "yuv420p"])
                .arg(scratch.path().join(SILENT))
                .stdin(Stdio::piped()),
        )?;
        let pictures = encoder.stdin.take();
        Ok(Self {
            scratch,
            encoder,
            pictures,
        })
    }

    /// The next picture, as RGBA.
    pub fn add(&mut self, picture: &[u8]) -> Result<()> {
        let pictures = self.pictures.as_mut().context("ffmpeg takes no pictures")?;
        if let Err(error) = pictures.write_all(picture) {
            self.pictures = None;
            finish(&mut self.encoder)?;
            return Err(error).context("send a picture to ffmpeg");
        }
        Ok(())
    }

    /// Writes the video with its sound, a WAV file.
    pub fn finish(mut self, sound: &[u8], out: &Path) -> Result<()> {
        self.pictures = None;
        finish(&mut self.encoder)?;
        let heard = self.scratch.path().join("sound.wav");
        std::fs::write(&heard, sound).context("write the sound")?;
        let mut join = start(
            ffmpeg()
                .arg("-i")
                .arg(self.scratch.path().join(SILENT))
                .arg("-i")
                .arg(&heard)
                .args(["-c:v", "copy", "-movflags", "+faststart"])
                .arg(out),
        )?;
        finish(&mut join)
    }
}

fn ffmpeg() -> Command {
    let mut command = Command::new("ffmpeg");
    command
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .stdin(Stdio::null());
    command
}

fn start(ffmpeg: &mut Command) -> Result<Child> {
    match ffmpeg.spawn() {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            bail!("a video needs `ffmpeg`, which is not installed")
        }
        child => child.context("start ffmpeg"),
    }
}

fn finish(ffmpeg: &mut Child) -> Result<()> {
    let status = ffmpeg.wait().context("wait for ffmpeg")?;
    ensure!(status.success(), "ffmpeg failed; see above");
    Ok(())
}
