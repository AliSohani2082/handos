//! Which formats of the clipboard to remember when handOs borrows it for a paste.

/// Every way to write UTF-8 text, the best first.
const TEXT: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
/// X11 asks these questions the way it asks for a format.
const QUESTIONS: [&str; 7] = [
    "TARGETS",
    "MULTIPLE",
    "TIMESTAMP",
    "SAVE_TARGETS",
    "DELETE",
    "INSERT_PROPERTY",
    "INSERT_SELECTION",
];
/// The same picture, encoded anew each time somebody asks for it.
const PICTURES: [&str; 14] = [
    "png", "jpeg", "jpg", "bmp", "tiff", "webp", "gif", "avif", "jxl", "heif", "heic", "ico",
    "icon", "bitmap",
];
/// Nobody offers more, and each one is a question to another program.
const MOST: usize = 64;

/// The formats to ask for out of those on offer: text first, because it matters most if time
/// runs out, and a single picture last, because it takes the longest.
pub fn wanted<'a>(offered: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut wanted: Vec<&str> = Vec::new();
    let mut picture = None;
    for name in offered {
        if QUESTIONS.contains(&name) || wanted.contains(&name) {
            continue;
        }
        if is_picture(name) {
            if picture.is_none() || name == "image/png" {
                picture = Some(name);
            }
        } else {
            wanted.push(name);
        }
    }
    let rank = |name: &&str| TEXT.iter().position(|text| text == name);
    wanted.sort_by_key(|name| rank(name).unwrap_or(TEXT.len()));
    wanted.truncate(MOST);
    wanted.extend(picture);
    wanted
}

/// `image/x-MS-bmp`, `application/ico` and `image/vnd.microsoft.icon`, but not `image/svg+xml`.
fn is_picture(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.split_once('/').is_some_and(|(_, kind)| {
        let kind = kind.rsplit(['-', '.']).next().unwrap_or(kind);
        PICTURES.contains(&kind)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_kept_as_it_was_copied_with_its_text_first() {
        let offered = [
            "TARGETS",
            "TIMESTAMP",
            "text/html",
            "text/plain",
            "UTF8_STRING",
            "chromium/x-web-custom-data",
            "UTF8_STRING",
            "SAVE_TARGETS",
        ];
        assert_eq!(
            wanted(offered),
            [
                "UTF8_STRING",
                "text/plain",
                "text/html",
                "chromium/x-web-custom-data"
            ]
        );
    }

    #[test]
    fn a_picture_is_asked_for_once_and_a_drawing_stays_one() {
        let offered = [
            "image/bmp",
            "image/x-MS-bmp",
            "application/ico",
            "image/vnd.microsoft.icon",
            "image/png",
            "image/x-win-bitmap",
            "image/svg+xml",
            "image/x-inkscape-svg",
            "text/html",
        ];
        assert_eq!(
            wanted(offered),
            [
                "image/svg+xml",
                "image/x-inkscape-svg",
                "text/html",
                "image/png"
            ]
        );
        assert_eq!(wanted(["image/jpeg", "image/tiff"]), ["image/jpeg"]);
        assert!(wanted([]).is_empty());
    }
}
