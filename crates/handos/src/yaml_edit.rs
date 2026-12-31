//! Edits package settings using source spans, then checks the result with the settings parser.

use std::{
    collections::VecDeque,
    fs, io,
    ops::Range,
    path::{Path, PathBuf},
};

use serde_saphyr::granit_parser::{Event, Parser, StructureStyle};

use crate::{
    paths,
    settings::{ConfigError, PackageSettings, Settings},
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("{path}: {source}", path = .path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("cannot safely edit {path}; edit it manually:\n{suggestion}", path = .path.display())]
    Unsafe { path: PathBuf, suggestion: String },
    #[error("{0}")]
    Invalid(String),
}

pub enum Edit<'a> {
    Add(&'a str, &'a PackageSettings),
    Remove(&'a str),
    Allow(&'a str, &'a [String]),
}

/// Holds the original bytes until the package operation is ready to publish the settings.
pub struct Prepared {
    path: PathBuf,
    original: Option<String>,
    edited: String,
}

impl Prepared {
    pub fn new(path: &Path, edit: Edit<'_>) -> Result<Self, Error> {
        let original = read(path)?;
        let text = original.as_deref().unwrap_or("");
        let mut expected = Settings::parse(text, path)?;
        let (candidate, suggestion) = match edit {
            Edit::Add(name, package) => {
                if expected.package(name).is_some() {
                    return Err(Error::Invalid(format!("{name:?} is already in packages")));
                }
                expected.packages.push((name.to_owned(), package.clone()));
                let fields = package_fields(package);
                (
                    Document::parse(text).and_then(|doc| doc.add_package(name, &fields)),
                    format!(
                        "Add this entry under packages:\n  {}: {fields}",
                        quote(name)
                    ),
                )
            }
            Edit::Remove(name) => {
                if expected.package(name).is_none() {
                    return Err(Error::Invalid(format!("{name:?} is missing from packages")));
                }
                expected.packages.retain(|(key, _)| key != name);
                (
                    Document::parse(text).and_then(|doc| doc.remove_package(name)),
                    format!("Remove packages.{name} and its settings."),
                )
            }
            Edit::Allow(name, allow) => {
                let package = expected
                    .packages
                    .iter_mut()
                    .find(|(key, _)| key == name)
                    .ok_or_else(|| Error::Invalid(format!("{name:?} is missing from packages")))?;
                let candidate = change_allow(text, name, &package.1.allow, allow);
                package.1.allow = allow.to_vec();
                (
                    candidate,
                    format!("Set packages.{name}.allow to:\n    allow: {}", array(allow)),
                )
            }
        };
        let edited = candidate
            .filter(|candidate| {
                Settings::parse(candidate, path).is_ok_and(|settings| settings == expected)
            })
            .ok_or_else(|| Error::Unsafe {
                path: path.to_owned(),
                suggestion,
            })?;
        Ok(Self {
            path: path.to_owned(),
            original,
            edited,
        })
    }

    pub fn commit(self) -> Result<(), Error> {
        if read(&self.path)? != self.original {
            return Err(Error::Invalid(format!(
                "{} changed during the package operation; retry",
                self.path.display()
            )));
        }
        if self.original.as_deref() == Some(&self.edited) {
            return Ok(());
        }
        write_keeping(&self.path, &self.edited).map_err(|source| Error::Io {
            path: self.path,
            source,
        })
    }
}

/// Replaces the file atomically. A settings file that is a link (into a dotfiles repository, say)
/// stays a link, and the file keeps its mode.
pub fn write_keeping(path: &Path, text: &str) -> io::Result<()> {
    let target = match fs::canonicalize(path) {
        Ok(target) => target,
        Err(err) if err.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(err) => return Err(err),
    };
    let mode = fs::metadata(&target).map(|details| details.permissions());
    paths::write_atomic(&target, text)?;
    match mode {
        Ok(mode) => fs::set_permissions(&target, mode),
        Err(_) => Ok(()),
    }
}

fn read(path: &Path) -> Result<Option<String>, Error> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

fn quote(value: &str) -> String {
    // JSON's double-quoted strings are YAML double-quoted scalars too.
    serde_json::Value::String(value.to_owned()).to_string()
}

fn array(values: &[String]) -> String {
    format!(
        "[{}]",
        values
            .iter()
            .map(|value| quote(value))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn package_fields(package: &PackageSettings) -> String {
    let mut fields = format!("source: {}", quote(&package.source));
    if let Some(rev) = &package.rev {
        fields.push_str(&format!(", rev: {}", quote(rev)));
    }
    fields.push_str(&format!(", allow: {}", array(&package.allow)));
    if !package.enabled {
        fields.push_str(", enabled: false");
    }
    format!("{{{fields}}}")
}

struct Node<'a> {
    range: Range<usize>,
    kind: Kind<'a>,
}

enum Kind<'a> {
    Scalar(std::borrow::Cow<'a, str>),
    Map(StructureStyle, Vec<(Node<'a>, Node<'a>)>),
    Seq(StructureStyle, Vec<Node<'a>>),
}

impl<'a> Node<'a> {
    fn parse(events: &mut VecDeque<(Event<'a>, Range<usize>)>) -> Option<Self> {
        let (event, range) = events.pop_front()?;
        let start = range.start;
        let (kind, end) = match event {
            Event::Scalar(text, ..) => (Kind::Scalar(text), range.end),
            Event::MappingStart(style, ..) => {
                let mut entries = Vec::new();
                while !matches!(events.front()?.0, Event::MappingEnd) {
                    entries.push((Self::parse(events)?, Self::parse(events)?));
                }
                let (_, close) = events.pop_front()?;
                let end = if style == StructureStyle::Flow {
                    close.end
                } else {
                    entries.last()?.1.range.end
                };
                (Kind::Map(style, entries), end)
            }
            Event::SequenceStart(style, ..) => {
                let mut entries = Vec::new();
                while !matches!(events.front()?.0, Event::SequenceEnd) {
                    entries.push(Self::parse(events)?);
                }
                let (_, close) = events.pop_front()?;
                let end = if style == StructureStyle::Flow {
                    close.end
                } else {
                    entries.last()?.range.end
                };
                (Kind::Seq(style, entries), end)
            }
            _ => return None,
        };
        Some(Self {
            range: start..end,
            kind,
        })
    }

    fn key(&self, name: &str) -> bool {
        matches!(&self.kind, Kind::Scalar(text) if text == name)
    }

    fn field(&self, name: &str) -> Option<(&Self, &Self)> {
        let Kind::Map(_, entries) = &self.kind else {
            return None;
        };
        entries
            .iter()
            .find(|(key, _)| key.key(name))
            .map(|(key, value)| (key, value))
    }

    fn close(&self, text: &str, ch: u8) -> Option<usize> {
        let end = self.range.end.checked_sub(1)?;
        (text.as_bytes().get(end) == Some(&ch)).then_some(end)
    }
}

struct Document<'a> {
    text: &'a str,
    root: Option<Node<'a>>,
    comments: Vec<Range<usize>>,
    newline: &'static str,
}

impl<'a> Document<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        let mut events = VecDeque::new();
        let mut comments = Vec::new();
        for event in Parser::new_from_str(text) {
            let (event, span) = event.ok()?;
            let range = span.start.byte_offset()?..span.end.byte_offset()?;
            match event {
                Event::Comment(..) => comments.push(range),
                Event::StreamStart
                | Event::StreamEnd
                | Event::DocumentStart(..)
                | Event::DocumentEnd => {}
                _ => events.push_back((event, range)),
            }
        }
        let root = if events.is_empty() {
            None
        } else {
            Some(Node::parse(&mut events)?)
        };
        if !events.is_empty() {
            return None;
        }
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        Some(Self {
            text,
            root,
            comments,
            newline,
        })
    }

    fn add_package(&self, name: &str, fields: &str) -> Option<String> {
        let entry = format!("{}: {fields}", quote(name));
        let section = format!("packages:{}  {entry}", self.newline);
        let Some(root) = &self.root else {
            return Some(self.insert_line(self.text.len(), &section));
        };
        if let Some((_, packages)) = root.field("packages") {
            self.add_field(packages, &entry)
        } else if matches!(root.kind, Kind::Map(StructureStyle::Flow, _)) {
            self.add_field(root, &format!("packages: {{{entry}}}"))
        } else {
            self.add_field(root, &section)
        }
    }

    fn remove_package(&self, name: &str) -> Option<String> {
        let (_, packages) = self.root.as_ref()?.field("packages")?;
        let Kind::Map(style, entries) = &packages.kind else {
            return None;
        };
        let index = entries.iter().position(|(key, _)| key.key(name))?;
        let (key, value) = &entries[index];
        let range = key.range.start..value.range.end;
        match style {
            StructureStyle::Block => {
                let empty = (entries.len() == 1).then_some("{}");
                self.remove_lines(range, empty)
            }
            StructureStyle::Flow => {
                let prior = index.checked_sub(1).map(|p| entries[p].1.range.end);
                let next = entries
                    .get(index + 1)
                    .map_or(packages.close(self.text, b'}')?, |(key, _)| key.range.start);
                self.remove_flow(range, prior, next)
            }
        }
    }

    fn add_field(&self, map: &Node<'_>, field: &str) -> Option<String> {
        let Kind::Map(style, entries) = &map.kind else {
            return None;
        };
        match style {
            StructureStyle::Block => {
                let (key, last) = entries.last()?;
                let indent = self.indent(key.range.start)?;
                Some(self.insert_line(self.after_line(last.range.end), &format!("{indent}{field}")))
            }
            StructureStyle::Flow => self.add_flow(
                map.close(self.text, b'}')?,
                entries.last().map(|(_, v)| v.range.end),
                field,
            ),
        }
    }

    fn add_flow(&self, close: usize, last: Option<usize>, entry: &str) -> Option<String> {
        if let Some(end) = last {
            // Insert before a trailing comma, line break or comment already after the last entry.
            Some(self.replace(end..end, &format!(", {entry}")))
        } else {
            Some(self.replace(close..close, entry))
        }
    }

    fn allow_node(&self, package: &str) -> Option<&Node<'_>> {
        let (_, packages) = self.root.as_ref()?.field("packages")?;
        packages.field(package).map(|(_, value)| value)
    }

    fn add_cap(&self, name: &str, cap: &str) -> Option<String> {
        let package = self.allow_node(name)?;
        let cap = quote(cap);
        let Some((_, allow)) = package.field("allow") else {
            return self.add_field(package, &format!("allow: [{cap}]"));
        };
        let Kind::Seq(style, entries) = &allow.kind else {
            return None;
        };
        match style {
            StructureStyle::Block => {
                let last = entries.last()?;
                let line = self.line_start(last.range.start);
                let prefix = self.text.get(line..last.range.start)?;
                let (indent, after) = prefix.split_once('-')?;
                if !indent.bytes().all(|c| c == b' ') || !after.bytes().all(|c| c == b' ') {
                    return None;
                }
                Some(self.insert_line(self.after_line(last.range.end), &format!("{prefix}{cap}")))
            }
            StructureStyle::Flow => self.add_flow(
                allow.close(self.text, b']')?,
                entries.last().map(|v| v.range.end),
                &cap,
            ),
        }
    }

    fn remove_cap(&self, name: &str, index: usize) -> Option<String> {
        let (key, allow) = self.allow_node(name)?.field("allow")?;
        let Kind::Seq(style, entries) = &allow.kind else {
            return None;
        };
        let range = entries.get(index)?.range.clone();
        match style {
            StructureStyle::Flow => {
                let prior = index.checked_sub(1).map(|p| entries[p].range.end);
                let next = entries
                    .get(index + 1)
                    .map_or(allow.close(self.text, b']')?, |v| v.range.start);
                self.remove_flow(range, prior, next)
            }
            StructureStyle::Block => {
                let mut result = self.remove_lines(range, None)?;
                if entries.len() == 1 {
                    // A block sequence can be indentless; put the empty value on its key line.
                    let colon = self
                        .text
                        .get(key.range.end..self.after_line(key.range.end))?
                        .find(':')?
                        + key.range.end;
                    result.insert_str(colon + 1, " []");
                }
                Some(result)
            }
        }
    }

    fn remove_flow(
        &self,
        range: Range<usize>,
        prior: Option<usize>,
        next: usize,
    ) -> Option<String> {
        let comma = self
            .comma(range.end..next)
            .or_else(|| prior.and_then(|prior| self.comma(prior..range.start)));
        let comments = self
            .comments
            .iter()
            .filter(|comment| range.contains(&comment.start))
            .map(|comment| format!("{}{}", &self.text[comment.clone()], self.newline))
            .collect::<String>();
        let mut edited = self.replace(range.clone(), &comments);
        if let Some(comma) = comma {
            let at = if comma >= range.end {
                comma - range.len() + comments.len()
            } else {
                comma
            };
            edited.remove(at);
        }
        Some(edited)
    }

    fn comma(&self, gap: Range<usize>) -> Option<usize> {
        for (index, ch) in self.text.get(gap.clone())?.bytes().enumerate() {
            let at = gap.start + index;
            if ch == b',' && !self.comments.iter().any(|comment| comment.contains(&at)) {
                return Some(at);
            }
        }
        None
    }

    fn remove_lines(&self, range: Range<usize>, empty: Option<&str>) -> Option<String> {
        let start = self.line_start(range.start);
        let end = self.after_line(range.end);
        let prefix = self.text.get(start..range.start)?;
        let indent = &prefix[..prefix.len() - prefix.trim_start_matches(' ').len()];
        // The target must start on its own line. Inline collections use remove_flow.
        if !matches!(prefix.trim(), "" | "-") {
            return None;
        }
        let mut retained = Vec::new();
        if let Some(empty) = empty {
            retained.push(format!("{indent}{empty}"));
        }
        for comment in self
            .comments
            .iter()
            .filter(|comment| (start..end).contains(&comment.start))
        {
            let prefix = self
                .text
                .get(self.line_start(comment.start)..comment.start)?;
            let indent = &prefix[..prefix.len() - prefix.trim_start_matches(' ').len()];
            retained.push(format!("{indent}{}", &self.text[comment.clone()]));
        }
        let mut replacement = retained.join(self.newline);
        if !retained.is_empty() && self.text[..end].ends_with('\n') {
            replacement.push_str(self.newline);
        }
        Some(self.replace(start..end, &replacement))
    }

    fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |line| line + 1)
    }

    fn indent(&self, at: usize) -> Option<&str> {
        let prefix = self.text.get(self.line_start(at)..at)?;
        prefix.bytes().all(|c| c == b' ').then_some(prefix)
    }

    fn after_line(&self, at: usize) -> usize {
        if at > 0 && self.line_start(at) == at {
            return at;
        }
        self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |line| at + line + 1)
    }

    fn insert_line(&self, at: usize, line: &str) -> String {
        let prefix = if at > 0 && !self.text[..at].ends_with('\n') {
            self.newline
        } else {
            ""
        };
        let suffix = if at < self.text.len() || self.text.ends_with('\n') || self.text.is_empty() {
            self.newline
        } else {
            ""
        };
        self.replace(at..at, &format!("{prefix}{line}{suffix}"))
    }

    fn replace(&self, range: Range<usize>, value: &str) -> String {
        let mut text = self.text.to_owned();
        text.replace_range(range, value);
        text
    }
}

fn change_allow(text: &str, name: &str, before: &[String], after: &[String]) -> Option<String> {
    let mut text = text.to_owned();
    let mut remaining = before.to_vec();
    for index in (0..before.len()).rev() {
        if !after.contains(&before[index]) {
            text = Document::parse(&text)?.remove_cap(name, index)?;
            remaining.remove(index);
        }
    }
    for cap in after {
        if !remaining.contains(cap) {
            text = Document::parse(&text)?.add_cap(name, cap)?;
            remaining.push(cap.clone());
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> PackageSettings {
        PackageSettings {
            source: "https://example.com/my/repo".into(),
            rev: None,
            allow: vec![],
            enabled: true,
        }
    }

    fn apply(text: &str, edits: &[Edit<'_>]) -> String {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handos.yaml");
        fs::write(&path, text).unwrap();
        for edit in edits {
            let edit = match edit {
                Edit::Add(name, package) => Edit::Add(name, package),
                Edit::Remove(name) => Edit::Remove(name),
                Edit::Allow(name, caps) => Edit::Allow(name, caps),
            };
            Prepared::new(&path, edit).unwrap().commit().unwrap();
        }
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn adding_keeps_comments_line_endings_and_order() {
        let entry = settings();
        let source = "# lead\r\npackages:\r\n  z: {source: z} # installed\r\n# footer\r\ncontrol: {eval: true}";
        let edited = apply(source, &[Edit::Add("a", &entry)]);
        assert_eq!(
            edited,
            "# lead\r\npackages:\r\n  z: {source: z} # installed\r\n  \"a\": {source: \"https://example.com/my/repo\", allow: []}\r\n# footer\r\ncontrol: {eval: true}"
        );
        for text in [
            "",
            "# only a comment",
            "control: {eval: true}\n",
            "{control: {eval: true}}",
        ] {
            let edited = apply(text, &[Edit::Add("a", &entry)]);
            assert_eq!(
                Settings::parse(&edited, Path::new("handos.yaml"))
                    .unwrap()
                    .packages,
                [("a".into(), entry.clone())]
            );
        }
    }

    #[test]
    fn grant_and_revoke_support_flow_and_block_sequences() {
        let add = ["audio.record".to_owned(), "net:example.com".to_owned()];
        let keep = ["net:example.com".to_owned()];
        for input in [
            "packages: {a: {source: a, allow: [audio.record]}} # here",
            "packages:\n  a:\n    source: a\n    allow:\n    - audio.record # here\n",
            "packages:\n  a: {source: a, allow: [audio.record, # here\n  ]}\n",
        ] {
            let output = apply(
                input,
                &[
                    Edit::Allow("a", &add),
                    Edit::Allow("a", &keep),
                    Edit::Allow("a", &[]),
                ],
            );
            assert!(output.contains("# here"), "{output:?}");
            assert!(
                Settings::parse(&output, Path::new("handos.yaml"))
                    .unwrap()
                    .package("a")
                    .unwrap()
                    .allow
                    .is_empty()
            );
        }
    }

    #[test]
    fn removing_an_entry_keeps_comments_and_neighbors() {
        let input = "packages:\n  a: # a note\n    source: a\n  z: {source: z} # z note\n";
        let edited = apply(input, &[Edit::Remove("a"), Edit::Remove("z")]);
        assert_eq!(edited, "packages:\n  # a note\n  {}\n  # z note\n");
    }

    #[test]
    fn every_layout_takes_a_package_and_gives_it_back() {
        let entry = settings();
        let allow = ["audio.record".to_owned()];
        for text in [
            "",
            "\n",
            "# nothing yet\n",
            "control: {eval: true}",
            "control:\n  eval: true\n",
            "control:\r\n  eval: true\r\n",
            "---\ncontrol: {eval: false} # why\n",
            "packages: {}\n",
            "packages: {}",
            "packages: {z: {source: z},}\n",
            "packages:\n  z:\n    source: z\n    allow:\n      - audio.play # mine\n",
            "packages:\r\n  z:\r\n    source: z",
            "control: {eval: true}\npackages:\n  z: {source: z}\n\n# footer\n",
        ] {
            let before = Settings::parse(text, Path::new("handos.yaml")).unwrap();
            let added = apply(text, &[Edit::Add("a", &entry)]);
            let granted = apply(&added, &[Edit::Allow("a", &allow)]);
            let parsed = Settings::parse(&granted, Path::new("handos.yaml")).unwrap();
            assert_eq!(parsed.package("a").unwrap().allow, allow, "{granted:?}");
            for line in text.lines().filter(|line| line.contains('#')) {
                assert!(granted.contains(line), "{granted:?}");
            }
            assert_eq!(
                text.contains("\r\n"),
                granted.contains("\r\n"),
                "{granted:?}"
            );
            let removed = apply(&granted, &[Edit::Remove("a")]);
            let after = Settings::parse(&removed, Path::new("handos.yaml")).unwrap();
            assert_eq!(after, before, "{removed:?}");
        }
    }

    #[test]
    fn a_linked_settings_file_stays_a_link_with_its_mode() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles.yaml");
        let link = dir.path().join("handos.yaml");
        fs::write(&real, "# kept\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o644)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        Prepared::new(&link, Edit::Add("a", &settings()))
            .unwrap()
            .commit()
            .unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(fs::read_to_string(&real).unwrap().contains("packages:"));
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }

    #[test]
    fn a_file_that_changed_meanwhile_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handos.yaml");
        let prepared = Prepared::new(&path, Edit::Add("a", &settings())).unwrap();
        fs::write(&path, "control: {eval: false}\n").unwrap();
        let err = prepared.commit().unwrap_err().to_string();
        assert!(err.contains("retry"), "{err}");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "control: {eval: false}\n"
        );
    }

    #[test]
    fn complex_block_keys_require_manual_edit_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("handos.yaml");
        let text = "packages:\n  ? a\n  : {source: a}\ncontrol: {eval: false}\n";
        fs::write(&path, text).unwrap();
        let entry = settings();
        let err = Prepared::new(&path, Edit::Add("b", &entry)).err().unwrap();
        assert!(err.to_string().contains("Add this entry"), "{err}");
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }
}
