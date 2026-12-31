//! Keeps `runtime/types/handos.d.luau` in step with the API: every name a script can reach is
//! declared and nothing else is, and every option a function takes is in its option table and the
//! other way round. It asks a live runtime, so it needs no type checker.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod bench;

use std::collections::{BTreeMap, BTreeSet};

use bench::Bench;
use handos_hands::features::Finger;
use handos_model::{
    HostEvent,
    command::Window,
    event::{Detail, Phase, Reply},
    trigger::Direction,
};
use handos_script::std_lib::{STD, TYPES};

const PRELUDE: &str = include_str!("../../../runtime/prelude.luau");

/// The host functions, for the names they spell out: options and the fields of results.
const HOST: [&str; 11] = [
    include_str!("../src/api/args.rs"),
    include_str!("../src/api/canvas.rs"),
    include_str!("../src/api/convert.rs"),
    include_str!("../src/api/desktop.rs"),
    include_str!("../src/api/flow.rs"),
    include_str!("../src/api/gesture.rs"),
    include_str!("../src/api/services.rs"),
    include_str!("../src/api/signal.rs"),
    include_str!("../src/api/system.rs"),
    include_str!("../src/opts.rs"),
    include_str!("../src/values.rs"),
];

/// A name no function takes. A probe that does not refuse it proves nothing.
const SENTINEL: &str = "no_such_option";

// ---- the definitions ----

#[derive(Clone, Debug)]
enum Type {
    Table(BTreeMap<String, Type>),
    Function,
    Union(Vec<Type>),
    Inter(Vec<Type>),
    Optional(Box<Type>),
    Name(String),
    Other,
}

#[derive(Default)]
struct Definitions {
    /// `export type` aliases and the fields of `declare extern type`s.
    types: BTreeMap<String, Type>,
    bases: BTreeMap<String, String>,
    globals: BTreeMap<String, Type>,
}

impl Definitions {
    /// The named members of `of`, those of every part together.
    fn members(&self, of: &Type) -> BTreeMap<String, Type> {
        match of {
            Type::Table(fields) => fields.clone(),
            Type::Optional(inner) => self.members(inner),
            Type::Union(parts) | Type::Inter(parts) => {
                parts.iter().flat_map(|part| self.members(part)).collect()
            }
            Type::Name(name) => {
                let mut members = self
                    .types
                    .get(name)
                    .map(|t| self.members(t))
                    .unwrap_or_default();
                if let Some(base) = self.bases.get(name) {
                    members.extend(self.members(&Type::Name(base.clone())));
                }
                members
            }
            Type::Function | Type::Other => BTreeMap::new(),
        }
    }

    fn is_function(&self, of: &Type) -> bool {
        match of {
            Type::Function => true,
            Type::Optional(inner) => self.is_function(inner),
            Type::Inter(parts) => parts.iter().all(|part| self.is_function(part)),
            Type::Name(name) => self.types.get(name).is_some_and(|t| self.is_function(t)),
            _ => false,
        }
    }

    /// The type names `of` consists of, not counting what its fields are.
    fn names(&self, of: &Type, into: &mut BTreeSet<String>) {
        match of {
            Type::Name(name) => {
                into.insert(name.clone());
                if let Some(base) = self.bases.get(name) {
                    into.insert(base.clone());
                }
                if let Some(t @ (Type::Inter(_) | Type::Optional(_))) = self.types.get(name) {
                    self.names(t, into);
                }
            }
            Type::Optional(inner) => self.names(inner, into),
            Type::Inter(parts) => parts.iter().for_each(|part| self.names(part, into)),
            _ => {}
        }
    }

    /// Whether a value of this type is one thing with members, so that they can be checked too.
    fn has_members(&self, of: &Type) -> bool {
        match of {
            Type::Union(_) => false,
            Type::Optional(inner) => self.has_members(inner),
            Type::Name(name) => match self.types.get(name) {
                Some(Type::Union(_)) => false,
                _ => !self.members(of).is_empty(),
            },
            _ => !self.members(of).is_empty(),
        }
    }
}

#[derive(Debug, PartialEq)]
enum Token {
    Name(String),
    Text,
    Mark(&'static str),
}

fn tokens(source: &str) -> Vec<Token> {
    const MARKS: [&str; 18] = [
        "->", "...", "{", "}", "(", ")", "[", "]", ":", ",", ";", "?", "|", "&", "=", "<", ">", ".",
    ];
    let mut tokens = Vec::new();
    for line in source.lines() {
        let mut rest = line.trim_start();
        while !rest.is_empty() && !rest.starts_with("--") {
            let word = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            if word > 0 {
                tokens.push(Token::Name(rest[..word].to_owned()));
                rest = &rest[word..];
            } else if let Some(text) = rest.strip_prefix('"') {
                let end = text.find('"').expect("an unfinished string");
                tokens.push(Token::Text);
                rest = &text[end + 1..];
            } else {
                let mark = MARKS
                    .iter()
                    .find(|mark| rest.starts_with(**mark))
                    .unwrap_or_else(|| panic!("the test cannot read: {line}"));
                tokens.push(Token::Mark(mark));
                rest = &rest[mark.len()..];
            }
            rest = rest.trim_start();
        }
    }
    tokens
}

/// Reads as much of the definition syntax as the file uses, and panics at anything else.
struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self, ahead: usize) -> Option<&Token> {
        self.tokens.get(self.at + ahead)
    }

    fn is(&self, ahead: usize, what: &str) -> bool {
        match self.peek(ahead) {
            Some(Token::Name(name)) => name == what,
            Some(Token::Mark(mark)) => *mark == what,
            _ => false,
        }
    }

    fn eat(&mut self, what: &str) -> bool {
        let found = self.is(0, what);
        self.at += usize::from(found);
        found
    }

    fn expect(&mut self, what: &str) {
        assert!(
            self.eat(what),
            "expected {what} at {:?}",
            &self.tokens[self.at..(self.at + 8).min(self.tokens.len())]
        );
    }

    fn name(&mut self) -> String {
        match self.tokens.get(self.at) {
            Some(Token::Name(name)) => {
                self.at += 1;
                name.clone()
            }
            other => panic!("expected a name, found {other:?}"),
        }
    }

    /// Skips to the mark that closes the one just read.
    fn skip(&mut self, open: &str, close: &str) {
        let mut depth = 1;
        while depth > 0 {
            if self.is(0, open) {
                depth += 1;
            } else if self.is(0, close) {
                depth -= 1;
            }
            self.at += 1;
        }
    }

    fn definitions(source: &str) -> Definitions {
        let mut parser = Self {
            tokens: tokens(source),
            at: 0,
        };
        let mut found = Definitions::default();
        while parser.peek(0).is_some() {
            if parser.eat("declare") {
                if parser.eat("extern") {
                    parser.expect("type");
                    let name = parser.name();
                    if parser.eat("extends") {
                        let base = parser.name();
                        found.bases.insert(name.clone(), base);
                    }
                    parser.expect("with");
                    let fields = parser.class_members();
                    assert!(
                        found
                            .types
                            .insert(name.clone(), Type::Table(fields))
                            .is_none(),
                        "{name} is declared twice"
                    );
                } else {
                    let name = parser.name();
                    parser.expect(":");
                    let of = parser.r#type();
                    found.globals.insert(name, of);
                }
            } else {
                parser.eat("export");
                parser.expect("type");
                let name = parser.name();
                parser.expect("=");
                let of = parser.r#type();
                assert!(
                    found.types.insert(name.clone(), of).is_none(),
                    "{name} is declared twice"
                );
            }
        }
        found
    }

    fn class_members(&mut self) -> BTreeMap<String, Type> {
        let mut fields = BTreeMap::new();
        while !self.eat("end") {
            if self.eat("function") {
                let name = self.name();
                self.expect("(");
                self.skip("(", ")");
                if self.eat(":") {
                    self.r#type();
                }
                fields.insert(name, Type::Function);
            } else {
                let name = self.name();
                self.expect(":");
                let of = self.r#type();
                fields.insert(name, of);
            }
        }
        fields
    }

    fn r#type(&mut self) -> Type {
        let _ = self.eat("|") || self.eat("&");
        let first = self.suffixed();
        let (mark, join): (&str, fn(Vec<Type>) -> Type) = if self.is(0, "|") {
            ("|", Type::Union)
        } else if self.is(0, "&") {
            ("&", Type::Inter)
        } else {
            return first;
        };
        let mut parts = vec![first];
        while self.eat(mark) {
            parts.push(self.suffixed());
        }
        join(parts)
    }

    fn suffixed(&mut self) -> Type {
        let mut of = self.primary();
        while self.eat("?") {
            of = Type::Optional(Box::new(of));
        }
        of
    }

    fn primary(&mut self) -> Type {
        if self.eat("{") {
            return self.table();
        }
        if self.eat("(") {
            let mut inner = Vec::new();
            while !self.eat(")") {
                if self.is(1, ":") {
                    self.at += 2;
                }
                inner.push(self.r#type());
                self.eat(",");
            }
            if self.eat("->") {
                self.r#type();
                return Type::Function;
            }
            return if inner.len() == 1 {
                inner.remove(0)
            } else {
                Type::Other
            };
        }
        if self.eat("...") {
            self.r#type();
            return Type::Other;
        }
        if self.peek(0) == Some(&Token::Text) {
            self.at += 1;
            return Type::Other;
        }
        let name = self.name();
        if self.eat("<") {
            self.skip("<", ">");
        }
        Type::Name(name)
    }

    /// After the `{`: named fields, an indexer, or the element of a list.
    fn table(&mut self) -> Type {
        let mut fields = BTreeMap::new();
        while !self.eat("}") {
            if self.eat("[") {
                self.r#type();
                self.expect("]");
                self.expect(":");
                self.r#type();
            } else if self.is(1, ":") {
                let name = self.name();
                self.expect(":");
                let of = self.r#type();
                fields.insert(name, of);
            } else {
                self.r#type();
            }
            let _ = self.eat(",") || self.eat(";");
        }
        Type::Table(fields)
    }
}

// ---- names to ask about ----

/// Every word that stands in Luau code, comments left out.
fn words(source: &str) -> impl Iterator<Item = &str> {
    source
        .lines()
        .map(|line| line.split("--").next().unwrap_or_default())
        .flat_map(|line| line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')))
        .filter(|word| is_name(word))
}

fn is_name(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_alphabetic())
        && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The words the host writes as string literals.
fn host_names() -> impl Iterator<Item = &'static str> {
    HOST.iter()
        .flat_map(|source| source.lines())
        // The quotes pair up from the start of a line: the odd parts are inside of them.
        .flat_map(|line| line.split('"').skip(1).step_by(2))
        .filter(|word| is_name(word))
}

/// The words a Luau file gives a value to: the keys of its tables, among them every default of
/// `options`.
fn keys(source: &str) -> impl Iterator<Item = &str> {
    source
        .lines()
        .map(|line| line.split("--").next().unwrap_or_default())
        .flat_map(|line| {
            let mut parts: Vec<&str> = line.split('=').collect();
            parts.pop();
            parts
        })
        .filter_map(|before| {
            before
                .trim_end()
                .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .next()
        })
        .filter(|word| is_name(word))
}

fn all_fields(definitions: &Definitions) -> BTreeSet<String> {
    let globals = definitions.globals.values();
    let mut pending: Vec<&Type> = definitions.types.values().chain(globals).collect();
    let mut names = BTreeSet::new();
    while let Some(of) = pending.pop() {
        match of {
            Type::Table(fields) => {
                names.extend(fields.keys().cloned());
                pending.extend(fields.values());
            }
            Type::Union(parts) | Type::Inter(parts) => pending.extend(parts),
            Type::Optional(inner) => pending.push(inner),
            Type::Function | Type::Name(_) | Type::Other => {}
        }
    }
    names
}

fn list(names: &BTreeSet<String>) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("\"{name}\"")).collect();
    format!("{{ {} }}", quoted.join(", "))
}

/// A runtime that does not mind a test asking thousands of things in one turn.
fn bench_with(source: &str) -> Bench {
    let mut bench = Bench::empty(|options| {
        options.limits.soft_ms = 60_000.0;
        options.limits.hard_ms = 60_000.0;
    });
    bench
        .apply(handos_script::Bundle::from_source(source))
        .unwrap_or_else(|error| panic!("{}\n{source}", error.message));
    bench
}

// ---- names ----

/// Values that no walk from `handos` comes across, as expressions of the probe script. Images are
/// read from a file that is there: the fake host makes a picture of anything.
const VALUES: [(&str, &str); 24] = [
    ("Point", "h.hand.left.index.tip"),
    ("Number", "h.hand.left.index.extension"),
    ("Boolean", "h.hand.left.visible"),
    ("Position", "h.hand.left.index.tip:get()"),
    ("HandPinch", "h.hand.left:pinch(\"index\")"),
    ("Trigger", "h.gesture.pinch({})"),
    ("Event", "events[1]"),
    ("Event", "events[2]"),
    ("Event", "events[3]"),
    ("Handle", "h.after(100, function() end)"),
    ("Item", "item"),
    ("Image", "picture"),
    ("Rect", "item:bounds()"),
    ("Flow", "h.flow(\"other\", function() end)"),
    ("Process", "process"),
    ("PushedMode", "h.mode.push(\"default\")"),
    ("Recording", "recording"),
    ("Awaitable", "recording.done"),
    ("Audio", "audio"),
    ("Provider", "h.provider(\"llm\")"),
    ("Window", "window"),
    ("ExecResult", "ran"),
    ("HttpResponse", "response"),
    ("Output", "h.desktop.outputs()[1]"),
];

/// Types whose members no live value can show: they only go in, or have none.
const NOT_WALKED: [&str; 2] = ["Circle", "ItemProps"];

struct Check {
    declared: Type,
    path: String,
}

/// The checks for `roots` and for everything with members that hangs off them.
fn checks(definitions: &Definitions, roots: Vec<Check>) -> (Vec<Check>, BTreeSet<String>) {
    let mut reached = BTreeSet::new();
    let mut walked = BTreeSet::new();
    let mut pending = roots;
    let mut all = Vec::new();
    while let Some(check) = pending.pop() {
        definitions.names(&check.declared, &mut reached);
        for (name, of) in definitions.members(&check.declared) {
            if !definitions.has_members(&of) || definitions.is_function(&of) {
                continue;
            }
            // Signals lead to signals; once per named type is enough below the first level.
            let mut named = BTreeSet::new();
            definitions.names(&of, &mut named);
            if !named.is_empty() && named.iter().all(|name| !walked.insert(name.clone())) {
                continue;
            }
            pending.push(Check {
                path: format!("{}.{name}", check.path),
                declared: of,
            });
        }
        all.push(check);
    }
    (all, reached)
}

/// Runs the script of [`names_match_the_live_api`] up to the point where it has said what it
/// found, answering for the host on the way.
fn probe_values(source: &str) -> Bench {
    let mut bench = bench_with(source);
    let listens: Vec<_> = bench.listens().iter().map(|listen| listen.id).collect();
    let details = [
        None,
        Some(Detail::Swipe(Direction::Left)),
        Some(Detail::Cross {
            finger: Finger::Index,
            along: 0.5,
            speed: 2.0,
            side: 1.0,
        }),
    ];
    for (id, detail) in listens.iter().zip(details) {
        let mut event = bench.trigger(*id, Phase::Fired, Some(handos_model::Role::Right));
        event.detail = detail;
        bench.event(HostEvent::Trigger(event));
    }
    bench.no_errors();
    let start = bench.trigger(listens[3], Phase::Fired, None);
    bench.event(HostEvent::Trigger(start));
    bench.no_errors();

    let (window, _) = bench.asked();
    bench.reply(
        window,
        Ok(Reply::Window(Some(Window {
            id: "1".into(),
            title: "a".into(),
            app: "b".into(),
            rect: [0.0, 0.0, 1.0, 1.0],
            output: "eDP-1".into(),
            focused: true,
        }))),
    );
    // Programs and requests are services; a finished one is taken in on the next turn.
    let (ran, _) = bench.services.last_job();
    bench.services.finish(
        ran,
        Ok(Reply::Exec {
            code: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }),
    );
    bench.settle();
    let (request, _) = bench.services.last_job();
    bench.services.finish(
        request,
        Ok(Reply::Http {
            status: 200,
            headers: Vec::new(),
            body: Vec::new(),
        }),
    );
    bench.settle();
    let item = bench.items()[0].id;
    bench.show(item, [100.0, 100.0], [20.0, 10.0]);
    bench.advance(2.0);
    bench.no_errors();
    bench
}

#[test]
fn names_match_the_live_api() {
    let definitions = Parser::definitions(TYPES);

    let mut roots: Vec<Check> = VALUES
        .iter()
        .map(|(name, expression)| Check {
            declared: Type::Name((*name).to_owned()),
            path: (*expression).to_owned(),
        })
        .collect();
    for (name, of) in &definitions.globals {
        roots.push(Check {
            declared: of.clone(),
            path: name.clone(),
        });
    }
    let (checks, reached) = checks(&definitions, roots);

    let unchecked: Vec<&String> = definitions
        .types
        .iter()
        .filter(|(_, of)| !definitions.members(of).is_empty())
        .map(|(name, _)| name)
        .filter(|name| {
            !["Options", "Setup", "Handlers"]
                .iter()
                .any(|end| name.ends_with(end))
        })
        .filter(|name| !reached.contains(*name) && !NOT_WALKED.contains(&name.as_str()))
        // Unions of the types above.
        .filter(|name| !matches!(definitions.types.get(*name), Some(Type::Union(_))))
        .collect();
    assert!(
        unchecked.is_empty(),
        "add a value of these to VALUES: {unchecked:?}"
    );

    let mut candidates: BTreeSet<String> = all_fields(&definitions);
    candidates.extend(words(PRELUDE).map(str::to_owned));
    candidates.extend(
        STD.iter()
            .flat_map(|(_, code)| words(code))
            .map(str::to_owned),
    );
    candidates.extend(STD.iter().map(|(name, _)| (*name).to_owned()));
    candidates.extend(host_names().map(str::to_owned));

    let gets: Vec<String> = checks
        .iter()
        .map(|check| {
            format!(
                "function() return {} end,",
                check.path.replacen("handos", "h", 1)
            )
        })
        .collect();
    let source = format!(
        r#"
local h = handos
local NAMES = {names}
local events = {{}}
local function keep(e) table.insert(events, e) end
h.on(h.gesture.pinch({{}}), keep)
h.on(h.gesture.motion({{ kind = "swipe" }}), keep)
h.on(h.gesture.cross({{ line = {{ {{ 0, 0 }}, {{ 10, 10 }} }} }}), keep)
h.flow("probe", {{ trigger = h.gesture.present({{}}) }}, function(process)
    local item = h.canvas.text({{ text = "a", at = {{ 1, 2 }} }})
    local picture = h.canvas.image({{ image = "Cargo.toml", at = {{ 1, 2 }} }}):content()
    local audio = h.audio.record({{}}):stop()
    local recording = h.audio.record({{}})
    local window = h.desktop.active_window()
    local ran = h.desktop.exec("true")
    local response = h.http.request({{ url = "https://example.org" }})
    process:sleep(1)
    local gets = {{
{gets}
    }}
    for index, get in gets do
        local value = get()
        local found = {{}}
        for _, name in NAMES do
            local ok, member = pcall(function() return value[name] end)
            if ok and member ~= nil then
                found[name] = type(member)
            end
        end
        -- What is really in a table is found even if no file spells its name.
        if type(value) == "table" then
            -- Not `in value`, which would call `h.point`.
            for name, member in next, value do
                if type(name) == "string" then
                    found[name] = type(member)
                end
            end
        end
        local words = {{ tostring(index) }}
        for name, kind in found do
            table.insert(words, `{{name}}:{{kind}}`)
        end
        h.log.info(table.concat(words, " "))
    end
    h.log.info("done")
end)
"#,
        names = list(&candidates),
        gets = gets.join("\n"),
    );
    let bench = probe_values(&source);
    let log = bench.log();
    assert_eq!(log.last().map(String::as_str), Some("done"), "{log:?}");
    assert_eq!(log.len(), checks.len() + 1);

    // Several values may be needed to see every field of one type, as of an event.
    let mut live: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut declared: BTreeMap<String, BTreeMap<String, Type>> = BTreeMap::new();
    for line in &log[..checks.len()] {
        let mut words = line.split(' ');
        let check = &checks[words.next().unwrap().parse::<usize>().unwrap() - 1];
        let key = if check.path.starts_with("events[") {
            "an event".to_owned()
        } else {
            check.path.clone()
        };
        declared
            .entry(key.clone())
            .or_default()
            .extend(definitions.members(&check.declared));
        live.entry(key).or_default().extend(words.map(|word| {
            let (name, kind) = word.split_once(':').unwrap();
            (name.to_owned(), kind.to_owned())
        }));
    }

    let mut wrong = Vec::new();
    for (path, members) in &declared {
        let found = &live[path];
        for name in found.keys().filter(|name| !members.contains_key(*name)) {
            wrong.push(format!("`{name}` of {path} is not declared"));
        }
        for (name, of) in members {
            match found.get(name) {
                None => wrong.push(format!("`{name}` of {path} is declared but does not exist")),
                Some(kind) if (kind == "function") != definitions.is_function(of) => {
                    wrong.push(format!(
                        "`{name}` of {path} is a {kind}, declared otherwise"
                    ));
                }
                Some(_) => {}
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// ---- options ----

/// For every option table: the calls that take it, with `o` for the table, and what it has to
/// hold for the call to get as far as looking at the names.
const CALLS: &[(&str, &str, &str)] = &[
    ("PinchOptions", "", "h.gesture.pinch(o)"),
    ("NearOptions", "a = tip, b = tip", "h.gesture.near(o)"),
    ("PoseOptions", "is = \"open\"", "h.gesture.pose(o)"),
    ("FacingOptions", "", "h.gesture.facing(o)"),
    (
        "ExtendedOptions",
        "fingers = { \"index\" }",
        "h.gesture.extended(o)",
    ),
    ("MotionOptions", "kind = \"swipe\"", "h.gesture.motion(o)"),
    (
        "CrossOptions",
        "line = { { 0, 0 }, { 9, 9 } }",
        "h.gesture.cross(o)",
    ),
    (
        "InsideOptions",
        "point = tip, region = { 0, 0, 9, 9 }",
        "h.gesture.inside(o)",
    ),
    ("PresentOptions", "", "h.gesture.present(o)"),
    (
        "ThresholdOptions",
        "",
        "h.gesture.custom(name, function() return 0 end, o)",
    ),
    ("HoldOptions", "", "pinch:hold(1, o)"),
    ("TapOptions", "", "pinch:tap(o)"),
    ("DoubleTapOptions", "", "pinch:double_tap(o)"),
    ("OnOptions", "", "h.on(pinch, nothing, o)"),
    ("Handlers", "began = nothing", "h.on(pinch:tap(), o)"),
    ("SpringOptions", "", "h.signal.spring(0, o)"),
    ("FollowOptions", "", "h.desktop.pointer.follow(tip, o)"),
    ("ClickOptions", "", "h.desktop.click(\"left\", o)"),
    ("InsertTextOptions", "", "h.desktop.insert_text(\"a\", o)"),
    (
        "InsertImageOptions",
        "",
        "h.desktop.insert_image(picture, o)",
    ),
    ("ScreenshotOptions", "", "h.desktop.screenshot(o)"),
    ("ExecOptions", "", "h.desktop.exec(\"true\", {}, o)"),
    ("TextOptions", "text = \"a\"", "h.canvas.text(o)"),
    ("ImageOptions", "image = picture", "h.canvas.image(o)"),
    (
        "ShapeOptions",
        "kind = \"rect\", size = 9",
        "h.canvas.shape(o)",
    ),
    (
        "ShapeOptions",
        "kind = \"ellipse\", size = 9",
        "h.canvas.shape(o)",
    ),
    (
        "ShapeOptions",
        "kind = \"line\", points = { tip, tip }",
        "h.canvas.shape(o)",
    ),
    (
        "ShapeOptions",
        "kind = \"polyline\", points = { tip, tip }",
        "h.canvas.shape(o)",
    ),
    ("StrokeOptions", "from = tip", "h.canvas.stroke(o)"),
    (
        "StringOptions",
        "from = tip, to = tip",
        "h.canvas.string(o)",
    ),
    ("GroupOptions", "children = {}", "h.canvas.group(o)"),
    ("SetOptions", "", "text:set(o)"),
    ("SetOptions", "", "image:set(o)"),
    ("SetOptions", "", "rect:set(o)"),
    ("SetOptions", "", "ellipse:set(o)"),
    ("SetOptions", "", "segment:set(o)"),
    ("SetOptions", "", "polyline:set(o)"),
    ("SetOptions", "", "stroke:set(o)"),
    ("SetOptions", "", "string_item:set(o)"),
    ("SetOptions", "", "group:set(o)"),
    ("SetOptions", "", "skeleton:set(o)"),
    ("AnimateOptions", "duration = 1", "text:animate(o)"),
    (
        "RemoveOptions",
        "",
        "h.canvas.text({ text = \"a\", at = tip }):remove(o)",
    ),
    ("FindOptions", "tag = \"a\"", "h.canvas.find(o)"),
    ("FindOptions", "tag = \"a\"", "h.canvas.each(o, nothing)"),
    ("BurstOptions", "at = tip", "h.canvas.burst(o)"),
    ("FeedbackOptions", "", "h.canvas.feedback(o)"),
    ("GrabOptions", "", "h.interact.grab(text, o)"),
    ("TargetOptions", "", "h.interact.target({ 0, 0, 9, 9 }, o)"),
    ("FlowOptions", "", "h.flow(name, o, nothing)"),
    ("WaitOptions", "", "p:wait(pinch, o)"),
    ("RecordOptions", "", "h.audio.record(o)"),
    ("PlayOptions", "note = 60", "h.audio.play(o)"),
    ("PlayOptions", "clip = audio", "h.audio.play(o)"),
    ("CallOptions", "", "h.provider(\"llm\"):call(\"m\", {}, o)"),
    (
        "HttpOptions",
        "url = \"https://example.org\"",
        "h.http.request(o)",
    ),
    ("ModeOptions", "", "h.mode.define(name, o)"),
    ("NotifyOptions", "", "h.notify(\"a\", o)"),
    ("SetupOptions", "", "h.std.setup(o)"),
    ("PointerSetup", "", "h.std.pointer.setup(o)"),
    ("ClutchSetup", "", "h.std.clutch.setup(o)"),
    ("ItemsSetup", "", "h.std.items.setup(o)"),
    ("AdoptOptions", "", "h.std.items.adopt(text, o)"),
    ("DrawSetup", "", "h.std.draw.setup(o)"),
    ("SpinnerOptions", "", "h.std.spinner(o)"),
    ("RingOptions", "", "h.std.ring(o)"),
    ("WaveformOptions", "", "h.std.waveform(o)"),
    ("NoteOptions", "", "h.std.note(o)"),
    ("VoiceOptions", "", "h.std.voice.record(p, o)"),
    ("VoiceOptions", "", "h.std.voice.transcribe(audio, o)"),
    ("VoiceOptions", "", "h.std.voice.dictate(p, o)"),
];

/// Which of `names` the call takes: all it does not answer with "has no option".
fn taken(required: &str, call: &str, names: &BTreeSet<String>) -> BTreeSet<String> {
    let source = format!(
        r##"
local h = handos
local NAMES = {names}
h.flow("probe", {{ trigger = h.gesture.present({{}}) }}, function(p)
    local tip = h.hand.left.index.tip
    local pinch = h.gesture.pinch({{}})
    local nothing = function() end
    local picture = h.canvas.image({{ image = "Cargo.toml", at = {{ 1, 2 }} }}):content()
    local audio = h.audio.record({{}}):stop()
    local text = h.canvas.text({{ text = "a", at = tip }})
    local image = h.canvas.image({{ image = "Cargo.toml", at = {{ 1, 2 }} }})
    local rect = h.canvas.shape({{ kind = "rect", size = 9, at = tip }})
    local ellipse = h.canvas.shape({{ kind = "ellipse", size = 9, at = tip }})
    local segment = h.canvas.shape({{ kind = "line", points = {{ tip, tip }} }})
    local polyline = h.canvas.shape({{ kind = "polyline", points = {{ tip, tip }} }})
    local stroke = h.canvas.stroke({{ from = tip }})
    local string_item = h.canvas.string({{ from = tip, to = tip }})
    local group = h.canvas.group({{ children = {{}}, at = tip }})
    local skeleton = h.canvas.skeleton(h.hand.left)
    for index, option in NAMES do
        p:spawn(function()
            local name = `probe_{{index}}`
            local o = {{ {required} }}
            o[option] = true
            local ok, e = pcall(function()
                {call}
            end)
            if not ok then
                local message = if type(e) == "table" then e.message else tostring(e)
                if
                    string.find(message, `has no option \`{{option}}\``, 1, true)
                    or string.find(message, `has no option "{{option}}"`, 1, true)
                then
                    h.log.info(option)
                end
            end
        end)
    end
    -- The children run now; they would end with this flow.
    p:sleep(1)
    h.log.info("#done")
end)
"##,
        names = list(names),
    );
    let mut bench = bench_with(&source);
    let start = bench.listens()[0].id;
    let event = bench.trigger(start, Phase::Fired, None);
    bench.event(HostEvent::Trigger(event));
    bench.advance(2.0);
    let log = bench.log();
    assert!(
        log.iter().any(|line| line == "#done"),
        "{call}: the probe did not finish: {:?}",
        bench.errors()
    );
    let refused: BTreeSet<&str> = log.iter().map(String::as_str).collect();
    assert!(
        refused.contains(SENTINEL),
        "{call} was not seen to refuse an unknown option: {:?}",
        bench.errors()
    );
    names
        .iter()
        .filter(|name| !refused.contains(name.as_str()))
        .cloned()
        .collect()
}

#[test]
fn option_tables_match_what_the_functions_take() {
    let definitions = Parser::definitions(TYPES);

    let unlisted: Vec<&String> = definitions
        .types
        .keys()
        .filter(|name| {
            ["Options", "Setup", "Handlers"]
                .iter()
                .any(|end| name.ends_with(end))
        })
        .filter(|name| !CALLS.iter().any(|(of, ..)| of == name))
        .collect();
    assert!(unlisted.is_empty(), "add calls to CALLS for {unlisted:?}");

    // An option the host reads is a literal there, one of the standard library is a key of its
    // defaults, and a declared one is a field.
    let mut names: BTreeSet<String> = all_fields(&definitions);
    names.extend(host_names().map(str::to_owned));
    names.extend(
        STD.iter()
            .flat_map(|(_, code)| keys(code))
            .map(str::to_owned),
    );
    names.extend(keys(PRELUDE).map(str::to_owned));
    names.insert(SENTINEL.to_owned());

    let mut accepted: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (of, required, call) in CALLS {
        accepted
            .entry(of)
            .or_default()
            .extend(taken(required, call, &names));
    }

    let mut wrong = Vec::new();
    for (of, accepted) in accepted {
        let declared: BTreeSet<String> = definitions
            .members(&Type::Name(of.to_owned()))
            .into_keys()
            .collect();
        for name in accepted.difference(&declared) {
            wrong.push(format!("{of} lacks `{name}`"));
        }
        for name in declared.difference(&accepted) {
            wrong.push(format!("{of} declares `{name}`, which is refused"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// ---- examples ----

/// The paragraphs of comments in the definitions that are code.
fn examples() -> Vec<String> {
    let mut paragraphs = vec![Vec::new()];
    for line in TYPES.lines().map(str::trim) {
        match line.strip_prefix("--").filter(|text| !text.is_empty()) {
            Some(text) => paragraphs
                .last_mut()
                .unwrap()
                .push(text.strip_prefix(' ').unwrap_or(text)),
            None => paragraphs.push(Vec::new()),
        }
    }
    paragraphs
        .into_iter()
        .filter(|lines| {
            let first = lines.first().copied().unwrap_or_default();
            first.starts_with("local ") || first.starts_with("h.")
        })
        .map(|lines| format!("local h = handos\n{}", lines.join("\n")))
        .collect()
}

#[test]
fn every_example_can_be_pasted_into_a_script() {
    let examples = examples();
    assert!(examples.len() > 25, "only {} were found", examples.len());
    let broken: Vec<String> = examples
        .iter()
        .filter_map(|example| {
            let error = Bench::load(example).err()?;
            Some(format!("{}\n{example}\n", error.message))
        })
        .collect();
    assert!(broken.is_empty(), "{}", broken.join("\n"));
}
