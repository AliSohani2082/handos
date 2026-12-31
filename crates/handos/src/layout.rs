//! `layout.yaml`: the arrangement of the monitors that `handos layout` saves.

use std::{fs, io, path::Path};

pub use handos_host::layout::*;

use crate::settings::{ConfigError, parse_yaml};

pub fn parse(text: &str, path: &Path) -> Result<Arrangement, ConfigError> {
    let arrangement: Arrangement = parse_yaml(text, path)?;
    let invalid = |message: String| ConfigError::Invalid {
        path: path.to_owned(),
        message,
    };
    if arrangement.version != 1 {
        return Err(invalid(format!(
            "unknown version {}; run `handos layout` again",
            arrangement.version
        )));
    }
    if arrangement.screens.is_empty() {
        return Err(invalid("no screens".into()));
    }
    for s in &arrangement.screens {
        let values = [s.x, s.y, s.width, s.height];
        if !values.iter().all(|v| v.is_finite()) || s.width <= 0.0 || s.height <= 0.0 {
            return Err(invalid(format!("{}: invalid position or size", s.name)));
        }
    }
    if arrangement.overlaps() {
        return Err(invalid("screens overlap".into()));
    }
    Ok(arrangement)
}

pub fn load(path: &Path) -> Result<Option<Arrangement>, ConfigError> {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text, path).map(Some),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ConfigError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

/// Writes atomically and durably (see [`crate::paths::write_atomic`]).
pub fn save(arrangement: &Arrangement, path: &Path) -> io::Result<()> {
    crate::paths::write_atomic(path, &arrangement.to_yaml())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_round_trips_strictly() {
        let screen = |name: &str, x, y, width, height| Screen {
            name: name.into(),
            x,
            y,
            width,
            height,
        };
        let desk = Arrangement::new(vec![
            screen("HDMI-A-1", 0.0, 0.0, 597.0, 336.0),
            screen("eDP-1", 143.0, 336.0, 310.0, 174.0),
        ]);
        let path = Path::new("layout.yaml");
        assert_eq!(parse(&desk.to_yaml(), path).unwrap(), desk);
        let overlapping = desk.to_yaml().replace("y: 336.0", "y: 100.0");
        assert!(parse(&overlapping, path).is_err());
        assert!(parse("version: 1\nscreens: []\n", path).is_err());
    }
}
