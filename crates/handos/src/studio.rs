//! A desktop without a screen, for `handos trace render`: it keeps the last picture and writes down
//! what it is told to do.

use std::{collections::HashMap, sync::Arc, time::Duration};

use handos_model::{command::Clip, item::ImageData};
use handos_platform::{
    Button, DisplayList, Features, Input, OutputId, OutputInfo, Overlay, PlatformError, Rect,
    System, SystemReply, typing::Keymap,
};
use serde_json::{Value, json};

use crate::film::Backdrop;

pub struct Studio {
    output: OutputInfo,
    pub behind: Backdrop,
    pub list: DisplayList,
    pub pointer: Option<[f32; 2]>,
    /// The clicks, keys and so on since somebody last took them away.
    pub acts: Vec<Value>,
    keys: HashMap<u32, String>,
    clip: Option<Clip>,
    replies: Vec<(u64, Result<SystemReply, PlatformError>)>,
}

impl Studio {
    /// `size` in logical pixels.
    pub fn new(size: [f32; 2], scale: f32, behind: Backdrop) -> Self {
        let [width, height] = size.map(|side| side.round() as i32);
        Self {
            output: OutputInfo {
                id: OutputId(0),
                name: "studio".into(),
                logical_rect: Rect {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
                scale: f64::from(scale),
                physical_mm: [0, 0],
            },
            behind,
            list: DisplayList::default(),
            pointer: None,
            acts: Vec::new(),
            keys: HashMap::new(),
            clip: None,
            replies: Vec::new(),
        }
    }
}

impl Overlay for Studio {
    fn outputs(&self) -> Vec<OutputInfo> {
        vec![self.output.clone()]
    }
    fn draw(&mut self, _: OutputId, list: &DisplayList) -> Result<(), PlatformError> {
        self.list.clone_from(list);
        Ok(())
    }
    fn clear(&mut self, _: OutputId) {
        self.list.0.clear();
    }
}

impl Input for Studio {
    fn pointer_abs(&mut self, _: OutputId, x: f64, y: f64) {
        self.pointer = Some([x as f32, y as f32]);
    }

    fn button(&mut self, button: Button, pressed: bool) {
        let name = match button {
            Button::Left => "left",
            Button::Right => "right",
            Button::Middle => "middle",
        };
        // In parts of the screen, so that it does not depend on its size.
        let all = self.output.logical_rect;
        let at = self
            .pointer
            .map(|[x, y]| [x / all.width as f32, y / all.height as f32]);
        self.acts
            .push(json!({ "what": "button", "button": name, "pressed": pressed, "at": at }));
    }

    fn axis(&mut self, dx: f64, dy: f64) {
        self.acts.push(json!({ "what": "scroll", "by": [dx, dy] }));
    }
    fn axis_stop(&mut self) {}

    fn keymap(&mut self, map: &Keymap) -> Result<Duration, PlatformError> {
        let named = |(code, names): &(u32, Vec<String>)| Some((*code, spelled(names.first()?)));
        self.keys = map.keys.iter().filter_map(named).collect();
        Ok(Duration::ZERO)
    }
    fn key(&mut self, code: u32, pressed: bool) {
        let key = self.keys.get(&code);
        self.acts
            .push(json!({ "what": "key", "key": key, "pressed": pressed }));
    }
}

/// The character that `U0061` stands for; other keys keep their name.
fn spelled(name: &str) -> String {
    let number = name
        .strip_prefix('U')
        .and_then(|digits| u32::from_str_radix(digits, 16).ok());
    let character = number.and_then(char::from_u32);
    character.map_or_else(|| name.to_owned(), String::from)
}

impl System for Studio {
    fn features(&self) -> Features {
        Features {
            overlay: true,
            pointer_absolute: true,
            keyboard_unicode: true,
            clipboard: true,
            capture_region: true,
            ..Features::default()
        }
    }

    fn clipboard_get(&mut self, token: u64) -> Result<(), PlatformError> {
        let clip = SystemReply::Clipboard(self.clip.clone());
        self.replies.push((token, Ok(clip)));
        Ok(())
    }
    fn clipboard_set(&mut self, clip: Option<Clip>) -> Result<(), PlatformError> {
        let text = match &clip {
            Some(Clip::Text(text)) => Some(text),
            _ => None,
        };
        let empty = clip.is_none();
        self.acts
            .push(json!({ "what": "clipboard", "text": text, "empty": empty }));
        self.clip = clip;
        Ok(())
    }

    fn capture(
        &mut self,
        token: u64,
        _: OutputId,
        rect: Option<Rect>,
    ) -> Result<(), PlatformError> {
        let all = self.output.logical_rect;
        let rect = rect.unwrap_or(all);
        let scale = self.output.scale;
        let pixel = |at: i32, limit: i32| (f64::from(at.clamp(0, limit)) * scale).round() as usize;
        let [left, right] = [rect.x, rect.x + rect.width].map(|x| pixel(x, all.width));
        let [top, bottom] = [rect.y, rect.y + rect.height].map(|y| pixel(y, all.height));
        let row = pixel(all.width, all.width) * 4;
        let rows = self.behind.picture.chunks_exact(row);
        let part: Vec<u8> = rows
            .take(bottom)
            .skip(top)
            .flat_map(|row| &row[left * 4..right * 4])
            .copied()
            .collect();
        let picture = ImageData::new((right - left) as u32, (bottom - top) as u32, part);
        let reply = picture
            .map(|picture| SystemReply::Capture(Arc::new(picture)))
            .ok_or(PlatformError::Unsupported("pictures of nothing"));
        self.replies.push((token, reply));
        Ok(())
    }

    fn take_replies(&mut self) -> Vec<(u64, Result<SystemReply, PlatformError>)> {
        std::mem::take(&mut self.replies)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_written_as_people_say_them() {
        for (name, spoken) in [
            ("U0061", "a"),
            ("U0633", "س"),
            ("Up", "Up"),
            ("Control_L", "Control_L"),
        ] {
            assert_eq!(spelled(name), spoken);
        }
    }
}
