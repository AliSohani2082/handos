//! Modes: which sets of bindings are live. One base mode, a stack of pushed ones above it, and
//! sleep, which hides them all without forgetting them.

use std::{collections::HashMap, fmt};

use handos_model::{
    Id, Owner,
    command::{ANY_MODE, DEFAULT_MODE, ModeSpec, SLEEP_MODE},
};

/// A mode whose bindings may fire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveMode {
    pub name: String,
    /// On the stack, so its bindings rank above those of the base mode.
    pub pushed: bool,
}

/// The level of a binding in `mode`: 2 in a pushed mode, 1 in the base mode, 0 while it is not live.
pub fn level(mode: &str, live: &[LiveMode]) -> u8 {
    if mode == ANY_MODE {
        return u8::from(live.iter().any(|m| m.name != SLEEP_MODE));
    }
    let found = live.iter().find(|m| m.name == mode);
    found.map_or(0, |m| if m.pushed { 2 } else { 1 })
}

/// The topmost mode changed. What is live can change without it, for example when a mode beneath
/// the top is popped, so read [`Modes::live`] after every call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeChange {
    pub previous: String,
    pub name: String,
}

/// No mode of this name is defined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownMode(pub String);

impl fmt::Display for UnknownMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown mode '{}'", self.0)
    }
}

impl std::error::Error for UnknownMode {}

struct Push {
    id: Id,
    owner: Owner,
    name: String,
}

/// Starts asleep, with `default` and `sleep` defined.
pub struct Modes {
    definitions: HashMap<String, ModeSpec>,
    base: String,
    stack: Vec<Push>,
    asleep: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            definitions: HashMap::new(),
            base: DEFAULT_MODE.into(),
            stack: Vec::new(),
            asleep: true,
        }
    }
}

impl Modes {
    /// Adds a mode or replaces the one of that name.
    pub fn define(&mut self, spec: ModeSpec) {
        self.definitions.insert(spec.name.clone(), spec);
    }

    fn check(&self, name: &str) -> Result<(), UnknownMode> {
        if matches!(name, DEFAULT_MODE | SLEEP_MODE) || self.definitions.contains_key(name) {
            Ok(())
        } else {
            Err(UnknownMode(name.into()))
        }
    }

    fn change(&mut self, apply: impl FnOnce(&mut Self)) -> Option<ModeChange> {
        let previous = self.top().to_owned();
        apply(self);
        (previous != self.top()).then(|| ModeChange {
            previous,
            name: self.top().to_owned(),
        })
    }

    /// Replaces the base mode. Setting `sleep` is [`Modes::sleep`]; setting any other mode wakes.
    pub fn set(&mut self, name: &str) -> Result<Option<ModeChange>, UnknownMode> {
        self.check(name)?;
        Ok(self.change(|m| {
            m.asleep = name == SLEEP_MODE;
            if !m.asleep {
                name.clone_into(&mut m.base);
            }
        }))
    }

    /// Puts a mode on top until `id` is popped or `owner` released. While asleep it waits.
    pub fn push(
        &mut self,
        id: Id,
        owner: Owner,
        name: &str,
    ) -> Result<Option<ModeChange>, UnknownMode> {
        self.check(name)?;
        Ok(self.change(|m| {
            m.stack.push(Push {
                id,
                owner,
                name: name.into(),
            });
        }))
    }

    /// Removes one push, wherever it is in the stack.
    pub fn pop(&mut self, id: Id) -> Option<ModeChange> {
        self.change(|m| m.stack.retain(|p| p.id != id))
    }

    /// Removes everything `owner` pushed.
    pub fn release(&mut self, owner: Owner) -> Option<ModeChange> {
        self.change(|m| m.stack.retain(|p| p.owner != owner))
    }

    /// Only `sleep` is live until [`Modes::wake`]; the base mode and the stack are remembered.
    pub fn sleep(&mut self) -> Option<ModeChange> {
        self.change(|m| m.asleep = true)
    }

    /// Back to the base mode and whatever is pushed on it.
    pub fn wake(&mut self) -> Option<ModeChange> {
        self.change(|m| m.asleep = false)
    }

    pub fn asleep(&self) -> bool {
        self.asleep
    }

    /// The topmost mode's name.
    pub fn top(&self) -> &str {
        if self.asleep {
            SLEEP_MODE
        } else {
            self.stack.last().map_or(&self.base, |p| &p.name)
        }
    }

    /// The topmost mode's badge text, or its name.
    pub fn badge(&self) -> &str {
        self.definitions
            .get(self.top())
            .and_then(|spec| spec.badge.as_deref())
            .unwrap_or(self.top())
    }

    /// Topmost first, including the first exclusive mode.
    pub fn live(&self) -> Vec<LiveMode> {
        let mut live = Vec::new();
        if !self.asleep {
            for push in self.stack.iter().rev() {
                live.push(LiveMode {
                    name: push.name.clone(),
                    pushed: true,
                });
                if push.name == SLEEP_MODE
                    || self
                        .definitions
                        .get(&push.name)
                        .is_some_and(|s| s.exclusive)
                {
                    return live;
                }
            }
        }
        live.push(LiveMode {
            name: if self.asleep {
                SLEEP_MODE.into()
            } else {
                self.base.clone()
            },
            pushed: false,
        });
        live
    }

    /// A new generation: its definitions replace the old ones, pushes are gone, and the base mode
    /// stays if it still exists, else `default`. Being asleep survives.
    pub fn reload(&mut self, specs: Vec<ModeSpec>) -> Option<ModeChange> {
        self.change(|m| {
            m.stack.clear();
            m.definitions.clear();
            for spec in specs {
                m.define(spec);
            }
            if m.check(&m.base).is_err() {
                DEFAULT_MODE.clone_into(&mut m.base);
            }
        })
    }
}
