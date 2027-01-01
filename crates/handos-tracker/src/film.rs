//! Pictures from a film. `ffmpeg` reads it.

use std::{
    ffi::OsStr,
    io::{ErrorKind, Read},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};

use crate::picture::Rgb;

pub struct Film {
    ffmpeg: Child,
    pixels: ChildStdout,
    /// When each picture was taken, in microseconds, the last one first.
    times: Vec<u64>,
    first_us: u64,
}

impl Film {
    /// The middle of its pictures, in the size `width` × `height`.
    pub fn open(path: &Path, width: u32, height: u32) -> Result<Self> {
        // Bound the decoded buffer without restricting the aspect ratio.
        ensure!(
            u64::from(width) * u64::from(height) <= 4096 * 4096,
            "film pictures exceed 16 megapixels"
        );
        let times =
            times(path).with_context(|| format!("cannot read the film {}", path.display()))?;
        let first_us = times.last().copied().context("the film has no pictures")?;
        let size = format!("{width}:{height}");
        let fit = format!(
            "scale={size}:force_original_aspect_ratio=increase:flags=area,crop={size}:exact=1"
        );
        let mut ffmpeg = program("ffmpeg", ["-nostdin", "-xerror", "-i"], path)
            .args(["-map", "0:v:0", "-fps_mode", "passthrough", "-vf", &fit])
            .args(["-pix_fmt", "rgb0", "-f", "rawvideo", "-"])
            .spawn()
            .context("cannot run ffmpeg, which reads films")?;
        let pixels = ffmpeg.stdout.take().context("ffmpeg has no output")?;
        Ok(Self {
            ffmpeg,
            pixels,
            times,
            first_us,
        })
    }

    /// Reads the next picture and says when it was taken, in microseconds from the first one. `None` is the
    /// end of the film.
    pub fn read(&mut self, into: &mut Rgb) -> Result<Option<u64>> {
        let bytes = into.pixels.as_flattened_mut();
        // Even after the last expected picture, check for extra output and a late decoder failure.
        let buffer = if self.times.is_empty() {
            &mut [0u8; 1][..]
        } else {
            bytes
        };
        match self.pixels.read_exact(buffer) {
            Ok(()) => {
                let taken_us = self
                    .times
                    .pop()
                    .context("ffmpeg produced an unexpected picture")?;
                Ok(Some(taken_us - self.first_us))
            }
            Err(err) if err.kind() == ErrorKind::UnexpectedEof => {
                let status = self.ffmpeg.wait().context("cannot wait for ffmpeg")?;
                ensure!(status.success(), "ffmpeg failed with {status}");
                ensure!(
                    self.times.is_empty(),
                    "ffmpeg stopped before the last picture"
                );
                Ok(None)
            }
            Err(err) => Err(err).context("cannot read the film"),
        }
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        let _ = self.ffmpeg.kill();
        let _ = self.ffmpeg.wait();
    }
}

fn program(
    name: &str,
    options: impl IntoIterator<Item = impl AsRef<OsStr>>,
    film: &Path,
) -> Command {
    let mut command = Command::new(name);
    command.args(["-v", "error"]).args(options).arg(film);
    command.stdin(Stdio::null()).stdout(Stdio::piped());
    command
}

/// When the pictures of a film were taken, in microseconds, the last one first.
fn times(path: &Path) -> Result<Vec<u64>> {
    let mut ffprobe = program("ffprobe", ["-select_streams", "v:0"], path);
    let answer = ffprobe
        .args(["-show_entries", "packet=pts_time,flags", "-of", "csv=p=0"])
        .stderr(Stdio::piped())
        .output()
        .context("cannot run ffprobe, which comes with ffmpeg")?;
    if !answer.status.success() {
        bail!("{}", String::from_utf8_lossy(&answer.stderr).trim());
    }
    let mut times = read_times(&String::from_utf8_lossy(&answer.stdout));
    ensure!(!times.is_empty(), "it has no pictures");
    times.sort_unstable_by(|a, b| b.cmp(a));
    Ok(times)
}

/// Each line has the time of a picture in seconds, and letters that say what it is for: those with a `D`
/// are never shown.
fn read_times(lines: &str) -> Vec<u64> {
    lines
        .lines()
        .filter_map(|line| line.split_once(','))
        .filter(|(_, flags)| !flags.contains('D'))
        .filter_map(|(seconds, _)| seconds.parse::<f64>().ok())
        .map(|seconds| (seconds.max(0.0) * 1e6).round() as u64)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoder(script: &str) -> Film {
        let mut ffmpeg = Command::new("sh")
            .args(["-c", script])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Film {
            pixels: ffmpeg.stdout.take().unwrap(),
            ffmpeg,
            times: vec![0],
            first_us: 0,
        }
    }

    #[test]
    fn only_a_complete_successful_decode_ends_normally() {
        let mut picture = Rgb::new(1, 1);
        for script in ["exit 1", "printf ab"] {
            assert!(decoder(script).read(&mut picture).is_err());
        }
        for script in ["printf abcd", "printf abcd; exit 1", "printf abcde"] {
            let mut film = decoder(script);
            assert_eq!(film.read(&mut picture).unwrap(), Some(0));
            let end = film.read(&mut picture);
            if script == "printf abcd" {
                assert_eq!(end.unwrap(), None);
            } else {
                assert!(end.is_err());
            }
        }
    }

    #[test]
    fn pictures_that_are_never_shown_do_not_count() {
        assert_eq!(
            read_times("-0.066,_D_\n0.000000,K__\n0.066667,___\n0.033333,___\nN/A,___\n"),
            [0, 66_667, 33_333]
        );
    }
}
