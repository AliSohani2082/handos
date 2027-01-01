//! What scripts do to the desktop: the pointer, the keyboard, the clipboard, windows and pictures
//! of the screen.

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Duration,
};

use handos_model::{
    ApiError, Code, HostEvent, Id, Owner, P2, SignalState, Snapshot,
    command::{Clip, DesktopAction, InsertMethod, MouseButton, Window},
    event::Reply,
    item::ImageData,
    trigger::Region,
};
use handos_platform::{
    Button, Desktop, OutputId, PlatformError, Rect, SystemReply,
    typing::{Keyboard, Step},
};

use crate::layout::Plane;

/// A click gives the text field under it this long to take the focus.
const FOCUS: Duration = Duration::from_millis(50);
/// …and the application this long to notice a new clipboard.
const CLIPBOARD: Duration = Duration::from_millis(30);
/// The program that owns the clipboard has this long to hand over what is on it, or a paste
/// replaces it for good.
const KEEP: Duration = Duration::from_secs(1);
/// What the application has not fetched by then stays on the clipboard. Putting the old content
/// back would make a slow one paste that.
const PATIENCE_US: u64 = 1_000_000;
/// The first to fetch it may be a clipboard manager, and the application comes second. The old
/// content comes back when nobody has fetched it for this long.
const GRACE_US: u64 = 250_000;
/// How often to look whether it has been fetched.
const LOOK: Duration = Duration::from_millis(10);
/// How long the overlay is gone before a picture is taken: until the compositor has drawn
/// the screen without it.
const HIDE_US: u64 = 60_000;
/// An application that owns the clipboard may never answer.
const ANSWER_US: u64 = 5_000_000;
/// A script that types faster than the keyboard is refused after this many things to type.
const QUEUE: usize = 256;

const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const V: u32 = 47;
/// Ctrl+V means something else in these; they paste with Shift as well.
const TERMINALS: [&str; 14] = [
    "alacritty",
    "blackbox",
    "foot",
    "footclient",
    "ghostty",
    "gnome-terminal",
    "kgx",
    "kitty",
    "konsole",
    "ptyxis",
    "terminator",
    "tilix",
    "wezterm",
    "xterm",
];

/// What an action needs to know of the rest of the host.
pub(crate) struct At<'a> {
    pub now_us: u64,
    pub plane: Option<&'a Plane>,
    pub world: &'a Snapshot,
    pub desktop: &'a mut dyn Desktop,
    pub out: &'a mut Vec<HostEvent>,
}

impl At<'_> {
    fn reply(&mut self, id: Option<Id>, result: Result<Reply, ApiError>) {
        match (id, result) {
            (Some(id), result) => self.out.push(HostEvent::Reply { id, result }),
            (None, Err(error)) => tracing::warn!("{error}"),
            (None, Ok(_)) => {}
        }
    }
}

/// Who asks for something: an owner and, when one of its handlers does, the registration of that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct By {
    pub owner: Owner,
    pub handler: Option<Id>,
}

/// Whose buttons and keys are let go of.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Whose {
    Owner(Owner),
    Handler(By),
    Registration(Id),
}

impl Whose {
    fn are(self, by: By) -> bool {
        match self {
            Self::Owner(owner) => by.owner == owner,
            Self::Handler(handler) => by == handler,
            Self::Registration(id) => by.handler == Some(id),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    Button(Button),
    Key(u32),
}

/// Something for the keyboard, played key by key.
struct Typing {
    by: By,
    reply: Option<Id>,
    parts: VecDeque<Part>,
}

enum Part {
    Text(String),
    Chord(Vec<u32>),
    Key {
        code: u32,
        pressed: bool,
    },
    Click(P2),
    /// Makes the keyboard known, so that a shortcut can follow at once.
    Ready,
    /// Has the desktop remember what is on the clipboard.
    Keep,
    Copy(Clip),
    /// The paste shortcut of the window at this place, or of the active one.
    Paste(Option<P2>),
    /// Waits until the application has fetched what it pastes.
    Fetched,
    /// Nobody waits for what comes after it.
    Done,
    /// Puts the clipboard back as it was.
    Restore,
    ReadClipboard,
    Pause(Duration),
    /// Lets go of the keys they still hold by then.
    LetGo(Whose),
}

/// A paste borrows the clipboard: what was on it comes back afterwards.
enum Loan {
    /// The desktop's answer that it remembers the old content comes under this token.
    Asked(u64),
    Kept,
    /// Something else is on it since `out_us`. It has been fetched so often, last at `last_us`.
    Out {
        fetches: u64,
        last_us: u64,
        out_us: u64,
    },
}

/// A picture that waits until the overlay has left the screen.
struct Shot {
    owner: Owner,
    reply: Id,
    output: OutputId,
    rect: Option<Rect>,
    /// What to keep of it, as a closed path in pixels from the corner of `rect`.
    cut: Option<Vec<P2>>,
    /// Logical pixels.
    width: f32,
    at_us: u64,
}

/// A question the backend answers later.
struct Asked {
    owner: Owner,
    reply: Id,
    until_us: u64,
    /// It is a picture, this many logical pixels wide, to be cut out along the path.
    picture: Option<(f32, Option<Vec<P2>>)>,
}

#[derive(Default)]
pub(crate) struct Actions {
    /// Where handOs last put the system pointer.
    pointer: Option<P2>,
    /// What is down right now because somebody wants to hold it.
    held: Vec<(By, Held)>,
    keyboard: Keyboard,
    /// Keys the current `steps` have pressed and not released yet.
    down: Vec<u32>,
    typing: VecDeque<Typing>,
    /// What is left of the first part of the first entry.
    steps: VecDeque<Step>,
    loan: Option<Loan>,
    resume_us: u64,
    shots: Vec<Shot>,
    asked: HashMap<u64, Asked>,
    tokens: u64,
}

impl Actions {
    pub fn pointer(&self) -> Option<P2> {
        self.pointer
    }

    /// A picture is being taken: draw nothing.
    pub fn hiding(&self) -> bool {
        !self.shots.is_empty() || self.asked.values().any(|asked| asked.picture.is_some())
    }

    /// When [`Actions::play`] has something to do next.
    pub fn deadline(&self) -> Option<u64> {
        let typing = (!self.typing.is_empty()).then_some(self.resume_us);
        let shots = self.shots.iter().map(|shot| shot.at_us);
        let asked = self.asked.values().map(|asked| asked.until_us);
        typing.into_iter().chain(shots).chain(asked).min()
    }

    pub fn act(&mut self, by: By, reply: Option<Id>, action: DesktopAction, at: &mut At) {
        let queued = match action {
            DesktopAction::Chord(_)
            | DesktopAction::Key { pressed: true, .. }
            | DesktopAction::Type(_)
            | DesktopAction::InsertText { .. }
            | DesktopAction::InsertImage { .. } => true,
            // A paste has the clipboard until it is over, and whoever came before goes first.
            DesktopAction::ClipboardGet | DesktopAction::ClipboardSet(_) => self.in_use(),
            _ => false,
        };
        if queued && self.typing.len() >= QUEUE {
            let error = ApiError::unsupported("there is already too much waiting to be typed");
            return at.reply(reply, Err(error));
        }
        let owner = by.owner;
        let now = match action {
            DesktopAction::Move(to) => {
                self.move_to(to, at);
                Ok(Reply::Done)
            }
            DesktopAction::MoveBy(by) => {
                let from = self.pointer.unwrap_or_else(|| middle(at.world));
                self.move_to([from[0] + by[0], from[1] + by[1]], at);
                Ok(Reply::Done)
            }
            DesktopAction::Button { button, pressed } => {
                self.button(by, platform(button), pressed, at.desktop);
                Ok(Reply::Done)
            }
            DesktopAction::Click {
                button,
                at: place,
                count,
            } => {
                if let Some(place) = place {
                    self.move_to(place, at);
                }
                for _ in 0..count.clamp(1, 3) {
                    self.button(by, platform(button), true, at.desktop);
                    self.button(by, platform(button), false, at.desktop);
                }
                Ok(Reply::Done)
            }
            DesktopAction::Scroll([dx, dy]) => {
                // The content follows the hand; the platform's positive moves it up and left.
                if [dx, dy] == [0.0; 2] {
                    at.desktop.axis_stop();
                } else {
                    at.desktop.axis(-f64::from(dx), -f64::from(dy));
                }
                Ok(Reply::Done)
            }
            DesktopAction::Chord(codes) => {
                return self.enqueue(by, reply, [Part::Chord(codes)], at);
            }
            DesktopAction::Key { code, pressed } => {
                return self.enqueue(by, reply, [Part::Key { code, pressed }], at);
            }
            DesktopAction::Type(text) => {
                return self.enqueue(by, reply, [Part::Text(text)], at);
            }
            DesktopAction::InsertText {
                text,
                at: place,
                method,
            } => {
                let insert = match method {
                    InsertMethod::Type => vec![Part::Text(text)],
                    InsertMethod::Paste => paste(Clip::Text(text), place),
                };
                return self.enqueue(by, reply, click(place).into_iter().chain(insert), at);
            }
            DesktopAction::InsertImage { image, at: place } => {
                let parts = click(place)
                    .into_iter()
                    .chain(paste(Clip::Image(image), place));
                return self.enqueue(by, reply, parts, at);
            }
            DesktopAction::ClipboardGet if queued => {
                return self.enqueue(by, reply, [Part::ReadClipboard], at);
            }
            DesktopAction::ClipboardGet => return self.read_clipboard(owner, reply, at),
            DesktopAction::ClipboardSet(clip) if queued => {
                return self.enqueue(by, reply, [Part::Copy(clip)], at);
            }
            DesktopAction::ClipboardSet(clip) => at
                .desktop
                .clipboard_set(Some(clip))
                .map(|()| Reply::Done)
                .map_err(|error| refused(&error)),
            DesktopAction::WindowAt(place) => windows(at).map(|windows| {
                let under = |w: &Window| inside(place, w.rect);
                Reply::Window(windows.into_iter().find(under))
            }),
            DesktopAction::ActiveWindow => {
                windows(at).map(|w| Reply::Window(w.into_iter().find(|w| w.focused)))
            }
            DesktopAction::Windows => windows(at).map(Reply::Windows),
            DesktopAction::Focus(window) => at
                .desktop
                .focus(&window)
                .map(|()| Reply::Done)
                .map_err(|error| refused(&error)),
            DesktopAction::Screenshot { region, output } => {
                let Some(reply) = reply else { return };
                match frame(region.as_ref(), output.as_deref(), at) {
                    Ok(Framed {
                        output,
                        rect,
                        cut,
                        width,
                    }) => {
                        self.shots.push(Shot {
                            owner,
                            reply,
                            output,
                            rect,
                            cut,
                            width,
                            at_us: at.now_us + HIDE_US,
                        });
                        return;
                    }
                    Err(error) => Err(error),
                }
            }
        };
        at.reply(reply, now);
    }

    /// Puts the system pointer somewhere in the world, on the output nearest to that.
    pub fn move_to(&mut self, to: P2, at: &mut At) {
        if !to.into_iter().all(f32::is_finite) {
            return;
        }
        self.pointer = Some(to);
        if let Some((output, [x, y])) = at.plane.and_then(|plane| plane.locate(to)) {
            at.desktop.pointer_abs(output, f64::from(x), f64::from(y));
        }
    }

    fn button(&mut self, by: By, button: Button, pressed: bool, input: &mut dyn Desktop) {
        let was = self.held.len();
        self.held.retain(|(_, held)| *held != Held::Button(button));
        let down = self.held.len() < was;
        if pressed {
            self.held.push((by, Held::Button(button)));
        }
        if down != pressed {
            input.button(button, pressed);
        }
    }

    fn token(&mut self) -> u64 {
        self.tokens += 1;
        self.tokens
    }

    /// Something that waits to be typed needs the clipboard.
    fn in_use(&self) -> bool {
        let needs =
            |part: &Part| matches!(part, Part::Copy(_) | Part::ReadClipboard | Part::Restore);
        self.typing.iter().any(|t| t.parts.iter().any(needs))
    }

    fn read_clipboard(&mut self, owner: Owner, reply: Option<Id>, at: &mut At) {
        let Some(reply) = reply else { return };
        let token = self.token();
        match at.desktop.clipboard_get(token) {
            Ok(()) => self.ask(token, owner, reply, None, at.now_us),
            Err(error) => at.reply(Some(reply), Err(refused(&error))),
        }
    }

    fn ask(
        &mut self,
        token: u64,
        owner: Owner,
        reply: Id,
        picture: Option<(f32, Option<Vec<P2>>)>,
        now_us: u64,
    ) {
        let until_us = now_us + ANSWER_US;
        self.asked.insert(
            token,
            Asked {
                owner,
                reply,
                until_us,
                picture,
            },
        );
    }

    /// The backend's answers since the last call.
    pub fn answer(
        &mut self,
        replies: Vec<(u64, Result<SystemReply, PlatformError>)>,
        out: &mut Vec<HostEvent>,
    ) {
        for (token, result) in replies {
            if matches!(self.loan, Some(Loan::Asked(asked)) if asked == token) {
                self.loan = result.is_ok().then_some(Loan::Kept);
                self.resume_us = 0;
                continue;
            }
            let Some(asked) = self.asked.remove(&token) else {
                continue;
            };
            let result = result
                .map_err(|error| refused(&error))
                .map(|reply| match reply {
                    SystemReply::Kept => Reply::Done,
                    SystemReply::Clipboard(clip) => Reply::Clip(clip),
                    SystemReply::Capture(image) => Reply::Image(match asked.picture {
                        Some((width, path)) => {
                            let mut image = Arc::unwrap_or_clone(image);
                            image.scale = image.width as f32 / width.max(1.0);
                            Arc::new(match path {
                                Some(path) => cut_out(&image, &path),
                                None => image,
                            })
                        }
                        None => image,
                    }),
                });
            out.push(HostEvent::Reply {
                id: asked.reply,
                result,
            });
        }
    }

    /// Lets go of the buttons somebody holds, and of the keys as soon as what they asked to type
    /// before is through.
    pub fn let_go(&mut self, whose: Whose, at: &mut At) {
        self.held.retain(|(by, held)| match held {
            Held::Button(button) if whose.are(*by) => {
                at.desktop.button(*button, false);
                false
            }
            _ => true,
        });
        let mut keys = self.held.iter().filter(|(_, held)| is_key(held));
        let press = |part: &Part| matches!(part, Part::Key { pressed: true, .. });
        let mut coming = self.typing.iter().filter(|t| t.parts.iter().any(press));
        if keys.any(|(by, _)| whose.are(*by)) || coming.any(|t| whose.are(t.by)) {
            let host = By {
                owner: Owner::Host,
                handler: None,
            };
            self.enqueue(host, None, [Part::LetGo(whose)], at);
        }
    }

    /// `owner` is over. What it waits for is dropped, and what it holds is let go of. A shortcut
    /// it asked for without waiting is still pressed: that may well have been its last act.
    pub fn forget(&mut self, owner: Owner, at: &mut At) {
        self.shots.retain(|shot| shot.owner != owner);
        self.asked.retain(|_, asked| asked.owner != owner);
        let awaited = |typing: &Typing| typing.by.owner == owner && typing.reply.is_some();
        if self.typing.front().is_some_and(awaited) {
            self.lift_keys(at.desktop);
        }
        for typing in self.typing.iter_mut().filter(|typing| awaited(typing)) {
            typing.cut_short();
        }
        self.typing.retain(|typing| !typing.parts.is_empty());
        self.let_go(Whose::Owner(owner), at);
    }

    /// Everything is over: nothing stays pressed, nothing more is typed, and whoever waits for
    /// an answer hears why there is none.
    pub fn stop(&mut self, why: &str, desktop: &mut dyn Desktop, out: &mut Vec<HostEvent>) {
        for (_, held) in &self.held {
            if let Held::Button(button) = held {
                desktop.button(*button, false);
            }
        }
        self.held.clear();
        let shots = self.shots.drain(..).map(|shot| shot.reply);
        let asked = self.asked.drain().map(|(_, asked)| asked.reply);
        let cut_short = |typing: &mut Typing| typing.cut_short();
        let typing: Vec<Id> = self.typing.iter_mut().filter_map(cut_short).collect();
        self.typing.retain(|typing| !typing.parts.is_empty());
        out.extend(shots.chain(asked).chain(typing).map(|id| HostEvent::Reply {
            id,
            result: Err(ApiError::new(Code::Asleep, why)),
        }));
        self.lift_keys(desktop);
    }

    /// The rest of the steps will never come, so the keyboard's idea of what is pressed is wrong.
    /// Starts from nothing: every key up, and a new keymap before the next one.
    fn lift_keys(&mut self, desktop: &mut dyn Desktop) {
        if self.steps.is_empty() && self.down.is_empty() {
            return;
        }
        self.steps.clear();
        self.keyboard = Keyboard::default();
        self.held.retain(|(_, held)| !is_key(held));
        for code in self.down.drain(..) {
            desktop.key(code, false);
        }
        desktop.modifiers(0);
    }

    fn enqueue(
        &mut self,
        by: By,
        reply: Option<Id>,
        parts: impl IntoIterator<Item = Part>,
        at: &mut At,
    ) {
        if self.typing.is_empty() {
            self.resume_us = self.resume_us.max(at.now_us);
        }
        self.typing.push_back(Typing {
            by,
            reply,
            parts: parts.into_iter().collect(),
        });
        self.play(at);
    }

    /// Goes on with everything that is due: typing, pictures and answers that never came.
    pub fn play(&mut self, at: &mut At) {
        let due: Vec<Shot> = {
            let (due, rest) = self
                .shots
                .drain(..)
                .partition(|shot| shot.at_us <= at.now_us);
            self.shots = rest;
            due
        };
        for shot in due {
            let token = self.token();
            match at.desktop.capture(token, shot.output, shot.rect) {
                Ok(()) => {
                    let picture = Some((shot.width, shot.cut));
                    self.ask(token, shot.owner, shot.reply, picture, at.now_us);
                }
                Err(error) => at.reply(Some(shot.reply), Err(refused(&error))),
            }
        }
        let late: Vec<u64> = self
            .asked
            .iter()
            .filter(|(_, asked)| asked.until_us <= at.now_us)
            .map(|(token, _)| *token)
            .collect();
        for token in late {
            if let Some(asked) = self.asked.remove(&token) {
                let error = ApiError::new(Code::Timeout, "the desktop did not answer in time");
                at.reply(Some(asked.reply), Err(error));
            }
        }
        while self.resume_us <= at.now_us && self.type_on(at) {}
    }

    /// One step of the first thing to type. False when there is nothing left.
    fn type_on(&mut self, at: &mut At) -> bool {
        if let Some(step) = self.steps.pop_front() {
            match step {
                Step::Keymap(map) => match at.desktop.keymap(&map) {
                    Ok(takes) => self.pause(takes, at.now_us),
                    Err(error) => self.give_up(&error, at),
                },
                Step::Key { code, pressed } => {
                    self.down.retain(|down| *down != code);
                    if pressed {
                        self.down.push(code);
                    }
                    at.desktop.key(code, pressed);
                }
                Step::Modifiers(mask) => at.desktop.modifiers(mask),
                Step::Pause(pause) => self.pause(pause, at.now_us),
            }
            return true;
        }
        let Some(typing) = self.typing.front_mut() else {
            return false;
        };
        let by = typing.by;
        match typing.parts.pop_front() {
            Some(Part::Text(text)) => {
                self.steps = match at.desktop.text_keymap_capacity() {
                    Some(capacity) => self.keyboard.text_batched(&text, capacity),
                    None => self.keyboard.text(&text),
                }
                .into();
                if !self.steps.is_empty() {
                    // Every key is up first, or a held Ctrl would make shortcuts of the text.
                    self.held.retain(|(_, held)| !is_key(held));
                }
            }
            Some(Part::Chord(codes)) => self.steps = self.keyboard.chord(&codes).into(),
            Some(Part::Key { code, pressed }) => {
                self.held.retain(|(_, held)| *held != Held::Key(code));
                if pressed {
                    self.held.push((by, Held::Key(code)));
                }
                self.steps = self.keyboard.hold(code, pressed).into();
            }
            Some(Part::LetGo(whose)) => {
                let (keyboard, steps) = (&mut self.keyboard, &mut self.steps);
                self.held.retain(|(by, held)| match held {
                    Held::Key(code) if whose.are(*by) => {
                        steps.extend(keyboard.hold(*code, false));
                        false
                    }
                    _ => true,
                });
            }
            Some(Part::Click(place)) => {
                self.move_to(place, at);
                self.button(by, Button::Left, true, at.desktop);
                self.button(by, Button::Left, false, at.desktop);
            }
            Some(Part::Ready) => self.steps = self.keyboard.ready().into(),
            Some(Part::Keep) => {
                let token = self.token();
                if at.desktop.clipboard_keep(token).is_ok() {
                    self.loan = Some(Loan::Asked(token));
                    self.pause(KEEP, at.now_us);
                }
            }
            Some(Part::Copy(clip)) => {
                let kept = matches!(self.loan.take(), Some(Loan::Kept));
                match at.desktop.clipboard_set(Some(clip)) {
                    Ok(()) if kept => self.lend(at),
                    Ok(()) => {}
                    Err(error) => self.give_up(&error, at),
                }
            }
            Some(Part::Fetched) => {
                if let Some(Loan::Out {
                    fetches, out_us, ..
                }) = self.loan
                {
                    match at.desktop.clipboard_fetches() {
                        Some(now) if now != fetches => {}
                        Some(_) if at.now_us < out_us + PATIENCE_US => {
                            self.wait(Part::Fetched, at.now_us);
                        }
                        _ => self.loan = None,
                    }
                }
            }
            Some(Part::Done) => {
                let done = typing.reply.take();
                at.reply(done, Ok(Reply::Done));
            }
            Some(Part::Restore) => {
                if let Some(Loan::Out {
                    fetches,
                    last_us,
                    out_us,
                }) = &mut self.loan
                    && let Some(now) = at.desktop.clipboard_fetches()
                {
                    if std::mem::replace(fetches, now) != now {
                        *last_us = at.now_us;
                    }
                    // Some programs look at it all the time.
                    let until_us = (*last_us + GRACE_US).min(*out_us + PATIENCE_US + GRACE_US);
                    if at.now_us < until_us {
                        self.wait(Part::Restore, at.now_us);
                        return true;
                    }
                    if let Err(error) = at.desktop.clipboard_restore() {
                        tracing::debug!("the clipboard could not be put back: {error}");
                    }
                }
                self.loan = None;
            }
            Some(Part::ReadClipboard) => {
                let reply = typing.reply.take();
                self.read_clipboard(by.owner, reply, at);
            }
            Some(Part::Paste(place)) => {
                if self.loan.is_some() {
                    self.lend(at);
                }
                let keys: &[u32] = if in_terminal(place, at) {
                    &[CTRL, SHIFT, V]
                } else {
                    &[CTRL, V]
                };
                self.steps = self.keyboard.chord(keys).into();
            }
            Some(Part::Pause(pause)) => self.pause(pause, at.now_us),
            None => {
                let done = self.typing.pop_front().and_then(|typing| typing.reply);
                at.reply(done, Ok(Reply::Done));
            }
        }
        true
    }

    fn pause(&mut self, pause: Duration, now_us: u64) {
        self.resume_us = now_us + pause.as_micros() as u64;
    }

    /// Looks at `part` of the first thing to type again a little later.
    fn wait(&mut self, part: Part, now_us: u64) {
        if let Some(typing) = self.typing.front_mut() {
            typing.parts.push_front(part);
        }
        self.pause(LOOK, now_us);
    }

    /// Counts from now on who fetches what is on the clipboard.
    fn lend(&mut self, at: &At) {
        self.loan = at.desktop.clipboard_fetches().map(|fetches| Loan::Out {
            fetches,
            last_us: at.now_us,
            out_us: at.now_us,
        });
    }

    /// The first thing to type cannot be typed here.
    fn give_up(&mut self, error: &PlatformError, at: &mut At) {
        self.steps.clear();
        self.keyboard = Keyboard::default();
        if let Some(typing) = self.typing.front_mut() {
            at.reply(typing.cut_short(), Err(refused(error)));
        }
    }
}

impl Typing {
    /// Nothing more of it is typed, but the clipboard is put back as it was.
    fn cut_short(&mut self) -> Option<Id> {
        let pasted = !self.parts.iter().any(|part| matches!(part, Part::Paste(_)));
        self.parts.retain(|part| match part {
            Part::Restore => true,
            Part::Fetched => pasted,
            _ => false,
        });
        self.reply.take()
    }
}

fn is_key(held: &Held) -> bool {
    matches!(held, Held::Key(_))
}

fn click(place: Option<P2>) -> Vec<Part> {
    match place {
        Some(place) => vec![Part::Click(place), Part::Pause(FOCUS)],
        None => Vec::new(),
    }
}

fn paste(clip: Clip, place: Option<P2>) -> Vec<Part> {
    vec![
        Part::Ready,
        Part::Keep,
        Part::Copy(clip),
        Part::Pause(CLIPBOARD),
        Part::Paste(place),
        Part::Fetched,
        Part::Done,
        Part::Restore,
    ]
}

fn platform(button: MouseButton) -> Button {
    match button {
        MouseButton::Left => Button::Left,
        MouseButton::Right => Button::Right,
        MouseButton::Middle => Button::Middle,
    }
}

fn refused(error: &PlatformError) -> ApiError {
    ApiError::unsupported(error.to_string())
}

fn inside(p: P2, [x, y, w, h]: [f32; 4]) -> bool {
    p[0] >= x && p[1] >= y && p[0] < x + w && p[1] < y + h
}

/// The middle of the primary output.
fn middle(world: &Snapshot) -> P2 {
    world.output(None).map_or([0.0; 2], |output| {
        let [x, y, w, h] = output.rect;
        [x + w / 2.0, y + h / 2.0]
    })
}

/// The open windows with their places in the world, the frontmost first.
fn windows(at: &mut At) -> Result<Vec<Window>, ApiError> {
    let mut windows = at.desktop.windows().map_err(|error| refused(&error))?;
    if let Some(plane) = at.plane {
        // All zeros: the desktop does not tell where it is.
        for window in windows.iter_mut().filter(|w| w.rect != [0.0; 4]) {
            window.rect = plane.from_layout(window.rect);
        }
    }
    Ok(windows)
}

fn in_terminal(place: Option<P2>, at: &mut At) -> bool {
    let Ok(windows) = windows(at) else {
        return false;
    };
    let window = windows.iter().find(|w| match place {
        Some(place) => inside(place, w.rect),
        None => w.focused,
    });
    window.is_some_and(|window| {
        let app = window.app.to_lowercase();
        // `org.gnome.Ptyxis`, `com.mitchellh.ghostty`
        let name = app.rsplit('.').next().unwrap_or(&app);
        TERMINALS.contains(&name) || name.contains("terminal")
    })
}

/// A picture to take.
struct Framed {
    output: OutputId,
    /// The part of the output; `None` is all of it.
    rect: Option<Rect>,
    /// The outline to keep.
    cut: Option<Vec<P2>>,
    /// Logical pixels.
    width: f32,
}

fn frame(region: Option<&Region>, output: Option<&str>, at: &At) -> Result<Framed, ApiError> {
    let nowhere = || ApiError::unsupported("there is no screen to take a picture of");
    let plane = at.plane.ok_or_else(nowhere)?;
    let place = match region {
        Some(region) => region
            .bounds(at.world, &mut SignalState::default(), at.now_us)
            .ok_or_else(|| ApiError::invalid("the region is not on the screen right now"))?,
        None => at
            .world
            .output(output)
            .map(|output| output.rect)
            .ok_or_else(|| {
                let name = output.unwrap_or("primary");
                ApiError::invalid(format!("there is no output `{name}`"))
            })?,
    };
    let [x, y, w, h] = place;
    let (output, _) = plane
        .locate([x + w / 2.0, y + h / 2.0])
        .ok_or_else(nowhere)?;
    let i = plane.index_of(output).ok_or_else(nowhere)?;
    let size = plane
        .outputs()
        .nth(i)
        .map(|output| [output.logical_rect.width, output.logical_rect.height])
        .ok_or_else(nowhere)?;
    let Some(region) = region else {
        return Ok(Framed {
            output,
            rect: None,
            cut: None,
            width: size[0] as f32,
        });
    };
    let low = plane.to_local(i, [x, y]);
    let high = plane.to_local(i, [x + w, y + h]);
    let left = (low[0].floor() as i32).clamp(0, size[0]);
    let top = (low[1].floor() as i32).clamp(0, size[1]);
    let right = (high[0].ceil() as i32).clamp(0, size[0]);
    let bottom = (high[1].ceil() as i32).clamp(0, size[1]);
    if right - left < 2 || bottom - top < 2 {
        return Err(ApiError::invalid("the region is not on the screen"));
    }
    let outline: Option<Vec<P2>> = match region {
        Region::Polygon(path) => Some(path.to_vec()),
        Region::Circle { radius, .. } => {
            let center = [x + w / 2.0, y + h / 2.0];
            Some(
                (0..64)
                    .map(|i| {
                        let (sin, cos) = (i as f32 / 64.0 * std::f32::consts::TAU).sin_cos();
                        [center[0] + radius * cos, center[1] + radius * sin]
                    })
                    .collect(),
            )
        }
        Region::Rect(_) | Region::Item(_) => None,
    };
    let cut = outline.map(|path| {
        path.into_iter()
            .map(|p| {
                let [x, y] = plane.to_local(i, p);
                [x - left as f32, y - top as f32]
            })
            .collect()
    });
    Ok(Framed {
        output,
        rect: Some(Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }),
        cut,
        width: (right - left) as f32,
    })
}

/// The picture with everything outside a closed path, in logical pixels, made transparent.
fn cut_out(image: &ImageData, path: &[P2]) -> ImageData {
    let k = image.scale;
    let mut rgba = image.rgba.to_vec();
    let mut crossings: Vec<f32> = Vec::new();
    for (y, row) in rgba.chunks_exact_mut(image.width as usize * 4).enumerate() {
        // Where the outline crosses the middle of this row; between every other pair is inside.
        let level = (y as f32 + 0.5) / k;
        crossings.clear();
        for (i, a) in path.iter().enumerate() {
            let b = path[(i + 1) % path.len()];
            if (a[1] <= level) != (b[1] <= level) {
                let t = (level - a[1]) / (b[1] - a[1]);
                crossings.push((a[0] + t * (b[0] - a[0])) * k);
            }
        }
        crossings.sort_by(f32::total_cmp);
        let mut inside = false;
        let mut next = crossings.iter().peekable();
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            while next
                .next_if(|crossing| **crossing <= x as f32 + 0.5)
                .is_some()
            {
                inside = !inside;
            }
            if !inside {
                pixel[3] = 0;
            }
        }
    }
    let scale = image.scale;
    ImageData::new(image.width, image.height, rgba)
        .map_or_else(|| image.clone(), |image| ImageData { scale, ..image })
}

#[cfg(test)]
mod tests {
    use handos_model::snapshot::OutputView;
    use handos_platform::{
        OutputInfo,
        fake::{FakeDesktop, InputCall, SystemCall},
    };

    use super::*;
    use crate::layout::Arrangement;

    const ME: By = By {
        owner: Owner::Generation(1),
        handler: Some(Id(70)),
    };
    const FLOW: By = By {
        owner: Owner::Process {
            generation: 1,
            process: 7,
        },
        handler: None,
    };

    struct Bench {
        actions: Actions,
        desktop: FakeDesktop,
        world: Snapshot,
        plane: Plane,
        now_us: u64,
        out: Vec<HostEvent>,
    }

    impl Bench {
        fn new() -> Self {
            let output = OutputInfo {
                id: OutputId(1),
                name: "eDP-1".into(),
                logical_rect: Rect {
                    x: 0,
                    y: 0,
                    width: 1000,
                    height: 800,
                },
                scale: 1.0,
                physical_mm: [0, 0],
            };
            let outputs = [output];
            let plane = Plane::new(&Arrangement::from_logical(&outputs), &outputs).unwrap();
            Self {
                actions: Actions::default(),
                desktop: FakeDesktop::new(outputs.to_vec()),
                world: Snapshot {
                    outputs: vec![OutputView {
                        name: "eDP-1".into(),
                        rect: [0.0, 0.0, 1000.0, 800.0],
                        primary: true,
                    }],
                    ..Snapshot::default()
                },
                plane,
                now_us: 1_000_000,
                out: Vec::new(),
            }
        }

        fn with(&mut self, f: impl FnOnce(&mut Actions, &mut At)) {
            let mut at = At {
                now_us: self.now_us,
                plane: Some(&self.plane),
                world: &self.world,
                desktop: &mut self.desktop,
                out: &mut self.out,
            };
            f(&mut self.actions, &mut at);
        }

        fn act(&mut self, by: By, action: DesktopAction) {
            self.with(|actions, at| actions.act(by, Some(Id(5)), action, at));
        }

        /// The same, but nobody waits for it.
        fn tell(&mut self, by: By, action: DesktopAction) {
            self.with(|actions, at| actions.act(by, None, action, at));
        }

        fn key(&mut self, by: By, code: u32, pressed: bool) {
            self.tell(by, DesktopAction::Key { code, pressed });
        }

        /// Everything the desktop was told is up again.
        fn all_up(&self) -> bool {
            let mut down = Vec::new();
            for (code, pressed) in self.keys() {
                down.retain(|c| *c != code);
                if pressed {
                    down.push(code);
                }
            }
            down.is_empty() && self.desktop.input.held().is_empty()
        }

        /// Plays everything that is due until `until_us`.
        fn play(&mut self, until_us: u64) {
            while let Some(due) = self.actions.deadline().filter(|due| *due <= until_us) {
                self.now_us = self.now_us.max(due);
                self.with(Actions::play);
            }
            self.now_us = until_us;
        }

        /// Goes on for so long, with a desktop that answers at once.
        fn go_on(&mut self, for_us: u64) {
            let until_us = self.now_us + for_us;
            loop {
                let replies = std::mem::take(&mut self.desktop.system.replies);
                self.actions.answer(replies, &mut self.out);
                let Some(due) = self.actions.deadline().filter(|due| *due <= until_us) else {
                    break;
                };
                self.now_us = self.now_us.max(due);
                self.with(Actions::play);
            }
            self.now_us = until_us;
        }

        /// Has `text` pasted, and goes on until the shortcut has been pressed.
        fn paste(&mut self, by: By, text: &str) {
            let before = self.keys().len();
            let paste = DesktopAction::InsertText {
                text: text.into(),
                at: None,
                method: InsertMethod::Paste,
            };
            self.act(by, paste);
            while self.keys().len() < before + 4 {
                self.go_on(1_000);
            }
        }

        /// Another program looks at the clipboard.
        fn fetch(&mut self) {
            let fetches = &mut self.desktop.system.fetches;
            *fetches = fetches.map(|fetches| fetches + 1);
        }

        fn clipboard(&self) -> &str {
            match &self.desktop.system.clipboard {
                Some(Clip::Text(text)) => text,
                other => panic!("{other:?}"),
            }
        }

        fn keys(&self) -> Vec<(u32, bool)> {
            let key = |call: &InputCall| match call {
                InputCall::Key(code, pressed) => Some((*code, *pressed)),
                _ => None,
            };
            self.desktop.input.calls.iter().filter_map(key).collect()
        }
    }

    #[test]
    fn a_click_goes_to_its_place_and_scrolling_follows_the_hand() {
        let mut b = Bench::new();
        b.act(
            ME,
            DesktopAction::Click {
                button: MouseButton::Right,
                at: Some([100.0, 50.0]),
                count: 1,
            },
        );
        b.act(ME, DesktopAction::Scroll([0.0, 5.0]));
        b.act(ME, DesktopAction::Scroll([0.0, 0.0]));
        assert_eq!(
            b.desktop.input.calls,
            [
                InputCall::PointerAbs(OutputId(1), 100.0, 50.0),
                InputCall::Button(Button::Right, true),
                InputCall::Button(Button::Right, false),
                InputCall::Axis(0.0, -5.0),
                InputCall::AxisStop,
            ]
        );
        assert_eq!(b.actions.pointer(), Some([100.0, 50.0]));
    }

    #[test]
    fn text_is_typed_after_a_click_and_the_reply_comes_last() {
        let mut b = Bench::new();
        b.act(
            ME,
            DesktopAction::InsertText {
                text: "hi".into(),
                at: Some([10.0, 10.0]),
                method: InsertMethod::Type,
            },
        );
        assert_eq!(b.desktop.input.calls.len(), 3, "it waits for the focus");
        assert!(b.keys().is_empty() && b.out.is_empty());
        b.play(b.now_us + 40_000);
        assert!(b.keys().is_empty());
        b.play(b.now_us + 1_000_000);
        assert_eq!(b.keys().len(), 4);
        assert!(matches!(b.out[..], [HostEvent::Reply { id: Id(5), .. }]));
        assert_eq!(b.actions.deadline(), None);
    }

    #[test]
    fn a_terminal_is_pasted_into_with_shift() {
        let mut b = Bench::new();
        let window = |app: &str, rect, focused| Window {
            id: app.into(),
            app: app.into(),
            rect,
            focused,
            ..Window::default()
        };
        b.desktop.system.windows = vec![
            window("com.mitchellh.ghostty", [0.0, 0.0, 500.0, 800.0], false),
            window("firefox", [500.0, 0.0, 500.0, 800.0], true),
        ];
        let mut paste = |at| {
            b.desktop.input.calls.clear();
            b.act(
                ME,
                DesktopAction::InsertText {
                    text: "x".into(),
                    at,
                    method: InsertMethod::Paste,
                },
            );
            b.go_on(1_000_000);
            b.keys()
                .into_iter()
                .filter(|k| k.1)
                .map(|k| k.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(paste(Some([100.0, 100.0])), [CTRL, SHIFT, V]);
        assert_eq!(paste(None), [CTRL, V]);
        assert_eq!(b.desktop.system.clipboard, Some(Clip::Text("x".into())));
    }

    #[test]
    fn a_paste_puts_the_clipboard_back_after_the_application_has_fetched_it() {
        let mut b = Bench::new();
        b.desktop.system.clipboard = Some(Clip::Text("mine".into()));
        b.paste(ME, "x");
        b.go_on(500_000);
        assert_eq!((b.clipboard(), b.out.len()), ("x", 0), "a slow application");
        b.fetch();
        b.go_on(20_000);
        assert_eq!(
            (b.clipboard(), b.out.len()),
            ("x", 1),
            "nobody waits longer"
        );
        // So that was a clipboard manager, and this is the application.
        b.go_on(200_000);
        b.fetch();
        b.go_on(200_000);
        assert_eq!(b.clipboard(), "x");
        b.go_on(100_000);
        assert_eq!(b.clipboard(), "mine");
        assert_eq!((b.actions.deadline(), b.out.len()), (None, 1));
    }

    #[test]
    fn a_program_that_looks_at_the_clipboard_all_the_time_does_not_hold_up_the_rest() {
        let mut b = Bench::new();
        b.desktop.system.clipboard = Some(Clip::Text("mine".into()));
        b.paste(ME, "x");
        b.act(ME, DesktopAction::Type("after".into()));
        for _ in 0..13 {
            b.fetch();
            b.go_on(100_000);
        }
        assert_eq!(b.clipboard(), "mine");
        b.go_on(1_000_000);
        assert_eq!(b.out.len(), 2);
    }

    #[test]
    fn a_paste_that_nothing_fetches_stays_on_the_clipboard() {
        let mut b = Bench::new();
        b.desktop.system.clipboard = Some(Clip::Text("mine".into()));
        b.paste(ME, "x");
        b.go_on(3_000_000);
        assert_eq!((b.clipboard(), b.out.len()), ("x", 1));
        // It is what the next paste finds.
        b.paste(ME, "y");
        b.fetch();
        b.go_on(1_000_000);
        assert_eq!((b.clipboard(), b.out.len()), ("x", 2));
    }

    #[test]
    fn a_paste_does_not_wait_for_a_program_that_takes_every_copy_over() {
        let mut b = Bench::new();
        b.paste(ME, "x");
        b.desktop.system.fetches = None;
        b.go_on(20_000);
        assert_eq!((b.clipboard(), b.out.len()), ("x", 1));
        assert_eq!(b.actions.deadline(), None);
    }

    #[test]
    fn an_owner_that_does_not_hand_over_the_clipboard_delays_a_paste_but_does_not_stop_it() {
        let mut b = Bench::new();
        let paste = DesktopAction::InsertText {
            text: "x".into(),
            at: None,
            method: InsertMethod::Paste,
        };
        b.act(ME, paste);
        b.play(b.now_us + 40_000);
        b.desktop.system.replies.clear();
        b.go_on(900_000);
        assert!(b.keys().is_empty());
        b.go_on(400_000);
        assert_eq!((b.keys().len(), b.out.len()), (4, 1));
        assert_eq!((b.clipboard(), b.actions.deadline()), ("x", None));
    }

    #[test]
    fn a_paste_that_is_cut_short_puts_the_clipboard_back_too() {
        let mut b = Bench::new();
        b.desktop.system.clipboard = Some(Clip::Text("mine".into()));
        let paste = || DesktopAction::InsertText {
            text: "x".into(),
            at: None,
            method: InsertMethod::Paste,
        };
        b.act(FLOW, paste());
        b.go_on(40_000);
        assert_eq!((b.clipboard(), b.keys().len()), ("x", 0));
        b.with(|actions, at| actions.forget(FLOW.owner, at));
        b.go_on(1_000_000);
        assert_eq!((b.clipboard(), b.keys().len()), ("mine", 0));

        // The shortcut has been pressed already, so the application may still fetch it.
        b.paste(FLOW, "x");
        b.actions.stop("asleep", &mut b.desktop, &mut b.out);
        assert_eq!(b.out.len(), 1);
        b.go_on(500_000);
        assert_eq!(b.clipboard(), "x");
        b.fetch();
        b.go_on(500_000);
        assert_eq!((b.clipboard(), b.out.len()), ("mine", 1));
        assert_eq!(b.actions.deadline(), None);
    }

    #[test]
    fn whoever_uses_the_clipboard_waits_for_the_paste_before() {
        let mut b = Bench::new();
        b.desktop.system.clipboard = Some(Clip::Text("mine".into()));
        b.paste(ME, "x");
        b.act(ME, DesktopAction::ClipboardGet);
        b.act(ME, DesktopAction::ClipboardSet(Clip::Text("new".into())));
        assert_eq!((b.clipboard(), b.out.len()), ("x", 0));
        b.fetch();
        b.go_on(1_000_000);
        assert_eq!((b.clipboard(), b.out.len()), ("new", 3));
        let read = b.out.iter().find_map(|event| match event {
            HostEvent::Reply { result, .. } => match result.as_ref().unwrap() {
                Reply::Clip(clip) => clip.clone(),
                _ => None,
            },
            _ => None,
        });
        assert_eq!(read, Some(Clip::Text("mine".into())));
    }

    #[test]
    fn what_was_copied_last_stays_even_if_an_earlier_copy_had_to_wait() {
        let mut b = Bench::new();
        let copy = |text: &str| DesktopAction::ClipboardSet(Clip::Text(text.into()));
        b.paste(ME, "x");
        b.act(ME, DesktopAction::Type("typed for a while".repeat(9)));
        b.act(ME, copy("older"));
        b.fetch();
        b.go_on(400_000);
        assert_eq!(b.out.len(), 1, "the paste is over, the text is not");
        b.act(ME, copy("newer"));
        b.go_on(3_000_000);
        assert_eq!((b.clipboard(), b.out.len()), ("newer", 4));
    }

    #[test]
    fn a_paste_borrows_the_clipboard_only_when_the_keyboard_is_ready() {
        let mut b = Bench::new();
        b.desktop.system.clipboard = Some(Clip::Text("mine".into()));
        b.desktop.input.keymap_takes = Duration::from_millis(500);
        let paste = DesktopAction::InsertText {
            text: "x".into(),
            at: None,
            method: InsertMethod::Paste,
        };
        b.act(FLOW, paste);
        b.go_on(400_000);
        assert_eq!(b.clipboard(), "mine");
        b.with(|actions, at| actions.forget(FLOW.owner, at));
        b.go_on(2_000_000);
        assert_eq!((b.clipboard(), b.keys().len()), ("mine", 0));

        // An application has its whole second from the shortcut on.
        b.paste(ME, "y");
        b.go_on(900_000);
        b.fetch();
        b.go_on(300_000);
        assert_eq!((b.clipboard(), b.actions.deadline()), ("mine", None));
    }

    #[test]
    fn a_window_whose_place_the_desktop_does_not_tell_has_none() {
        let mut b = Bench::new();
        let mut outputs = b.desktop.overlay.outputs.clone();
        outputs.push(OutputInfo {
            id: OutputId(2),
            name: "DP-1".into(),
            logical_rect: Rect {
                x: 1000,
                ..outputs[0].logical_rect
            },
            ..outputs[0].clone()
        });
        // The two stand the other way round on the desk.
        let mut desk = Arrangement::from_logical(&outputs);
        desk.screens[0].x = 1000.0;
        desk.screens[1].x = 0.0;
        b.plane = Plane::new(&desk, &outputs).unwrap();
        let window = |rect| Window {
            rect,
            ..Window::default()
        };
        b.desktop.system.windows = vec![window([10.0, 20.0, 300.0, 200.0]), window([0.0; 4])];
        b.with(|_, at| {
            let rects: Vec<_> = windows(at).unwrap().iter().map(|w| w.rect).collect();
            assert_eq!(rects, [[1010.0, 20.0, 300.0, 200.0], [0.0; 4]]);
        });
    }

    #[test]
    fn whatever_a_flow_holds_is_released_with_it() {
        let mut b = Bench::new();
        b.tell(
            FLOW,
            DesktopAction::Button {
                button: MouseButton::Left,
                pressed: true,
            },
        );
        b.key(FLOW, SHIFT, true);
        b.play(b.now_us + 100_000);
        assert_eq!(b.keys(), [(SHIFT, true)]);
        b.act(
            FLOW,
            DesktopAction::Type("a long text that is cut short".into()),
        );
        b.play(b.now_us + 45_000);
        let typed = b.keys().len();
        assert!(typed > 3, "{typed}");
        b.act(ME, DesktopAction::Type("ok".into()));
        b.with(|actions, at| actions.forget(FLOW.owner, at));
        assert!(b.all_up(), "{:?}", b.keys());
        // The next text is not affected.
        let before = b.keys().len();
        b.play(b.now_us + 1_000_000);
        assert_eq!(b.keys().len() - before, 4);
        assert_eq!(b.out.len(), 1, "`ok`: {:?}", b.out);
    }

    #[test]
    fn a_key_that_waits_to_be_released_is_released_even_if_its_flow_ends_first() {
        let mut b = Bench::new();
        b.key(FLOW, CTRL, true);
        b.play(b.now_us + 100_000);
        // Somebody else is typing, so the release has to wait.
        b.tell(ME, DesktopAction::Chord(vec![SHIFT, V]));
        b.key(FLOW, CTRL, false);
        b.with(|actions, at| actions.forget(FLOW.owner, at));
        b.play(b.now_us + 1_000_000);
        assert!(b.all_up(), "{:?}", b.keys());
        assert_eq!(b.actions.deadline(), None);
    }

    #[test]
    fn the_last_shortcut_of_a_flow_is_pressed_to_the_end() {
        let mut b = Bench::new();
        b.key(FLOW, CTRL, true);
        b.tell(FLOW, DesktopAction::Chord(vec![SHIFT, V]));
        // It returns at once, without `key_up`; the keymap alone takes longer than that.
        b.with(|actions, at| actions.forget(FLOW.owner, at));
        b.play(b.now_us + 1_000_000);
        let down: Vec<u32> = b.keys().iter().filter(|k| k.1).map(|k| k.0).collect();
        assert_eq!(down, [CTRL, SHIFT, V]);
        assert!(b.all_up(), "{:?}", b.keys());
    }

    #[test]
    fn a_failed_handler_lets_go_of_what_it_pressed_and_nobody_elses() {
        let left = |pressed| DesktopAction::Button {
            button: MouseButton::Left,
            pressed,
        };
        let right = DesktopAction::Button {
            button: MouseButton::Right,
            pressed: true,
        };
        let other = By {
            handler: Some(Id(71)),
            ..ME
        };
        let mut b = Bench::new();
        b.tell(ME, left(true));
        b.key(ME, CTRL, true);
        b.tell(other, right);
        b.with(|actions, at| actions.let_go(Whose::Handler(ME), at));
        b.play(b.now_us + 1_000_000);
        assert_eq!(b.keys(), [(CTRL, true), (CTRL, false)]);
        assert_eq!(b.desktop.input.held(), [Button::Right]);
        // Releasing it after all changes nothing.
        let calls = b.desktop.input.calls.len();
        b.tell(ME, left(false));
        assert_eq!(b.desktop.input.calls.len(), calls);
        b.with(|actions, at| actions.let_go(Whose::Registration(Id(71)), at));
        assert!(b.all_up());
    }

    #[test]
    fn stopping_lifts_everything_and_answers_everybody() {
        let mut b = Bench::new();
        b.tell(
            ME,
            DesktopAction::Button {
                button: MouseButton::Left,
                pressed: true,
            },
        );
        b.act(FLOW, DesktopAction::Type("not much of this".into()));
        b.act(ME, DesktopAction::ClipboardGet);
        b.play(b.now_us + 40_000);
        assert!(!b.all_up());
        b.actions.stop("asleep", &mut b.desktop, &mut b.out);
        assert!(b.all_up());
        assert_eq!(b.actions.deadline(), None);
        let refused = |event: &HostEvent| matches!(event, HostEvent::Reply { result: Err(e), .. } if e.code == Code::Asleep);
        assert_eq!(b.out.iter().filter(|event| refused(event)).count(), 2);
    }

    #[test]
    fn typing_faster_than_the_keyboard_is_refused_but_letting_go_never() {
        let mut b = Bench::new();
        b.key(ME, CTRL, true);
        for _ in 0..2 * QUEUE {
            b.tell(ME, DesktopAction::Chord(vec![V]));
        }
        assert_eq!(b.actions.typing.len(), QUEUE);
        b.key(ME, CTRL, false);
        b.play(b.now_us + 60_000_000);
        assert!(b.all_up());
        assert_eq!(b.keys().len(), 2 * QUEUE);
    }

    #[test]
    fn a_picture_of_a_whole_output_is_as_wide_as_the_output() {
        let mut b = Bench::new();
        b.desktop.system.capture = ImageData::new(20, 16, vec![255; 20 * 16 * 4]).map(Arc::new);
        b.act(
            ME,
            DesktopAction::Screenshot {
                region: None,
                output: None,
            },
        );
        b.play(b.now_us + 100_000);
        let replies = std::mem::take(&mut b.desktop.system.replies);
        b.actions.answer(replies, &mut b.out);
        let [
            HostEvent::Reply {
                result: Ok(Reply::Image(image)),
                ..
            },
        ] = &b.out[..]
        else {
            panic!("{:?}", b.out)
        };
        assert_eq!(image.width as f32 / image.scale, 1000.0);
    }

    #[test]
    fn a_picture_waits_for_the_overlay_to_leave_and_is_cut_along_the_lasso() {
        let mut b = Bench::new();
        b.desktop.system.capture = ImageData::new(20, 20, vec![255; 20 * 20 * 4]).map(Arc::new);
        // A triangle in a box of 10 × 10 pixels, on a screen with two pixels to each of them.
        let path = Arc::new(vec![[100.0, 100.0], [110.0, 100.0], [100.0, 110.0]]);
        b.act(
            ME,
            DesktopAction::Screenshot {
                region: Some(Region::Polygon(path)),
                output: None,
            },
        );
        assert!(b.actions.hiding());
        assert!(b.desktop.system.calls.is_empty());
        b.play(b.now_us + 100_000);
        let rect = Rect {
            x: 100,
            y: 100,
            width: 10,
            height: 10,
        };
        assert_eq!(
            b.desktop.system.calls,
            [SystemCall::Capture(1, OutputId(1), Some(rect))]
        );
        assert!(b.actions.hiding(), "until the picture has been taken");
        let replies = std::mem::take(&mut b.desktop.system.replies);
        b.actions.answer(replies, &mut b.out);
        assert!(!b.actions.hiding());
        let [
            HostEvent::Reply {
                result: Ok(Reply::Image(image)),
                ..
            },
        ] = &b.out[..]
        else {
            panic!("{:?}", b.out)
        };
        let alpha = |x: usize, y: usize| image.rgba[(y * 20 + x) * 4 + 3];
        assert_eq!([alpha(1, 1), alpha(17, 1), alpha(1, 17)], [255; 3]);
        assert_eq!([alpha(18, 18), alpha(19, 5)], [0; 2]);
        assert_eq!(image.scale, 2.0, "it is shown as big as it was");
    }

    #[test]
    fn a_region_off_the_screen_and_an_answer_that_never_comes_are_errors() {
        let mut b = Bench::new();
        let region = Region::Rect([-500.0, 0.0, 100.0, 100.0]);
        b.act(
            ME,
            DesktopAction::Screenshot {
                region: Some(region),
                output: None,
            },
        );
        let failed = |event: &HostEvent| match event {
            HostEvent::Reply { result, .. } => result.as_ref().err().map(|e| e.code),
            _ => None,
        };
        assert_eq!(failed(&b.out[0]), Some(Code::InvalidArgument));
        b.act(ME, DesktopAction::ClipboardGet);
        b.desktop.system.replies.clear();
        b.play(b.now_us + 10_000_000);
        assert_eq!(failed(&b.out[1]), Some(Code::Timeout));
    }
}
