//! Reads the option tables scripts pass, `h.canvas.text({ text = "hi", at = p })`, with messages
//! that name the option, what it should be and what it was. A misspelt option is an error, not
//! something that silently does nothing.

use std::cell::RefCell;

use handos_model::{
    ApiError, Bool, Num, Point, Rgba, Role, Trigger,
    trigger::{HandSel, Region},
};
use mlua::{Function, Table, Value};

use crate::values;

pub(crate) struct Opts {
    /// The function being called, for messages: `h.canvas.text`.
    call: &'static str,
    table: Option<Table>,
    known: RefCell<Vec<&'static str>>,
}

impl Opts {
    /// `value` may be missing when every option has a default.
    pub fn new(call: &'static str, value: &Value) -> Result<Self, ApiError> {
        let table = match value {
            Value::Nil => None,
            Value::Table(table) => Some(table.clone()),
            other => {
                return Err(ApiError::invalid(format!(
                    "{call} takes a table of options, got {}",
                    values::describe(other)
                )));
            }
        };
        Ok(Self {
            call,
            table,
            known: RefCell::new(Vec::new()),
        })
    }

    pub fn call(&self) -> &'static str {
        self.call
    }

    /// The raw value; `Nil` if it is absent. Marks the name as known.
    pub fn value(&self, name: &'static str) -> Value {
        self.known.borrow_mut().push(name);
        self.table
            .as_ref()
            .and_then(|table| table.raw_get(name).ok())
            .unwrap_or(Value::Nil)
    }

    pub fn wrong(&self, name: &str, expected: &str, got: &Value) -> ApiError {
        ApiError::invalid(format!(
            "`{name}` of {} must be {expected}, got {}",
            self.call,
            values::describe(got)
        ))
    }

    /// An option that `convert` understands, or an error that says what it should be.
    pub fn read<T>(
        &self,
        name: &'static str,
        expected: &str,
        convert: impl Fn(&Value) -> Option<T>,
    ) -> Result<Option<T>, ApiError> {
        let value = self.value(name);
        if value.is_nil() {
            return Ok(None);
        }
        convert(&value)
            .map(Some)
            .ok_or_else(|| self.wrong(name, expected, &value))
    }

    pub fn require<T>(&self, name: &str, value: Option<T>) -> Result<T, ApiError> {
        value.ok_or_else(|| ApiError::invalid(format!("{} needs `{name}`", self.call)))
    }

    pub fn point(&self, name: &'static str) -> Result<Option<Point>, ApiError> {
        self.read(
            name,
            "a Point such as h.hand.right.index.tip",
            values::point,
        )
    }

    pub fn num(&self, name: &'static str) -> Result<Option<Num>, ApiError> {
        self.read(name, "a number or a Number signal", values::num)
    }

    pub fn number(&self, name: &'static str) -> Result<Option<f32>, ApiError> {
        self.read(name, "a number", values::finite)
    }

    /// A duration or a size: a number that is not negative.
    pub fn positive(&self, name: &'static str) -> Result<Option<f32>, ApiError> {
        self.read(name, "a number that is not negative", |value| {
            values::finite(value).filter(|n| *n >= 0.0)
        })
    }

    pub fn bool(&self, name: &'static str) -> Result<Option<bool>, ApiError> {
        self.read(name, "true or false", Value::as_boolean)
    }

    pub fn boolean(&self, name: &'static str) -> Result<Option<Bool>, ApiError> {
        self.read(name, "true, false or a Boolean signal", values::boolean)
    }

    pub fn string(&self, name: &'static str) -> Result<Option<String>, ApiError> {
        self.read(name, "a string", |value| match value {
            Value::String(text) => text.to_str().ok().map(|text| text.to_owned()),
            _ => None,
        })
    }

    pub fn color(&self, name: &'static str) -> Result<Option<Rgba>, ApiError> {
        self.read(
            name,
            "a colour such as \"#4dd8ff\" or { r, g, b, a }",
            values::color,
        )
    }

    /// A colour, or `false` for none.
    pub fn color_or_none(&self, name: &'static str) -> Result<Option<Option<Rgba>>, ApiError> {
        self.read(
            name,
            "a colour such as \"#4dd8ff\", or false",
            |value| match value {
                Value::Boolean(false) => Some(None),
                value => values::color(value).map(Some),
            },
        )
    }

    pub fn trigger(&self, name: &'static str) -> Result<Option<Trigger>, ApiError> {
        self.read(
            name,
            "a trigger such as h.gesture.pinch({…})",
            values::trigger,
        )
    }

    pub fn function(&self, name: &'static str) -> Result<Option<Function>, ApiError> {
        self.read(name, "a function", |value| value.as_function().cloned())
    }

    pub fn table(&self, name: &'static str) -> Result<Option<Table>, ApiError> {
        self.read(name, "a table", |value| value.as_table().cloned())
    }

    /// `{ x, y }`, whose parts may be signals.
    pub fn num_pair(&self, name: &'static str) -> Result<Option<[Num; 2]>, ApiError> {
        self.read(name, "a pair such as { 0, -28 }", |value| {
            let table = value.as_table()?;
            let part = |i: i32| values::num(&table.raw_get::<Value>(i).ok()?);
            Some([part(1)?, part(2)?])
        })
    }

    /// `{ width, height }`, or one number for both.
    pub fn size(&self, name: &'static str) -> Result<Option<[Num; 2]>, ApiError> {
        self.read(name, "a size such as { 120, 80 } or 40", |value| {
            if let Some(both) = values::num(value) {
                return Some([both.clone(), both]);
            }
            let table = value.as_table()?;
            let part = |i: i32| values::num(&table.raw_get::<Value>(i).ok()?);
            Some([part(1)?, part(2)?])
        })
    }

    /// One of a few names.
    pub fn choice<T: Copy>(
        &self,
        name: &'static str,
        choices: &[(&str, T)],
    ) -> Result<Option<T>, ApiError> {
        let value = self.value(name);
        if value.is_nil() {
            return Ok(None);
        }
        let given = value.as_string().map(|text| text.to_string_lossy());
        choices
            .iter()
            .find(|(choice, _)| given.as_deref() == Some(*choice))
            .map(|(_, choice)| Some(*choice))
            .ok_or_else(|| {
                let names: Vec<_> = choices.iter().map(|(n, _)| format!("\"{n}\"")).collect();
                self.wrong(name, &one_of(&names), &value)
            })
    }

    pub fn hand(&self, name: &'static str) -> Result<Option<HandSel>, ApiError> {
        self.read(
            name,
            "h.hand.left, h.hand.right or h.hand.any",
            hand_selector,
        )
    }

    pub fn region(&self, name: &'static str) -> Result<Option<Region>, ApiError> {
        self.read(
            name,
            "a Region, a canvas item, { x, y, width, height } or { center = p, radius = r }",
            values::region,
        )
    }

    /// Fails on the first option no reader asked for.
    pub fn finish(&self) -> Result<(), ApiError> {
        let Some(table) = &self.table else {
            return Ok(());
        };
        let known = self.known.borrow();
        for pair in table.pairs::<Value, Value>() {
            let Ok((key, _)) = pair else { continue };
            let name = match &key {
                Value::String(name) => name.to_string_lossy(),
                other => {
                    return Err(ApiError::invalid(format!(
                        "{} takes named options, got {} as a name",
                        self.call,
                        values::describe(other)
                    )));
                }
            };
            if !known.iter().any(|k| *k == name) {
                let hint = closest(&name, &known)
                    .map(|best| format!("; did you mean `{best}`?"))
                    .unwrap_or_default();
                return Err(ApiError::invalid(format!(
                    "{} has no option `{name}`{hint}",
                    self.call
                )));
            }
        }
        Ok(())
    }
}

/// A Hand table, `h.hand.any`, or the name of a side.
pub(crate) fn hand_selector(value: &Value) -> Option<HandSel> {
    let side = match value {
        Value::Table(hand) => hand.raw_get::<Value>("side").ok()?,
        other => other.clone(),
    };
    match side.as_string()?.to_str().ok()?.as_ref() {
        "left" => Some(HandSel::Left),
        "right" => Some(HandSel::Right),
        "any" => Some(HandSel::Any),
        _ => None,
    }
}

pub(crate) fn role(value: &Value) -> Option<Role> {
    match hand_selector(value)? {
        HandSel::Left => Some(Role::Left),
        HandSel::Right => Some(Role::Right),
        HandSel::Any => None,
    }
}

pub(crate) fn one_of(names: &[String]) -> String {
    match names {
        [] => "nothing".into(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} or {last}", init.join(", ")),
    }
}

/// The known name that was most likely meant, if any is close.
pub(crate) fn closest<'a>(name: &str, known: &[&'a str]) -> Option<&'a str> {
    known
        .iter()
        .map(|candidate| (distance(name, candidate), *candidate))
        .filter(|(distance, candidate)| *distance <= 1 + candidate.len() / 4)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

/// Edits between two short names (Levenshtein).
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = diagonal + usize::from(x != *y);
            diagonal = row[j + 1];
            row[j + 1] = cost.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use mlua::Lua;

    use super::*;

    fn opts(lua: &Lua, source: &str) -> Opts {
        Opts::new("h.test", &lua.load(source).eval::<Value>().unwrap()).unwrap()
    }

    #[test]
    fn a_wrong_type_names_the_option_and_what_it_got() {
        let lua = Lua::new();
        let o = opts(&lua, "{ size = 'big' }");
        assert_eq!(
            o.number("size").unwrap_err().message,
            "`size` of h.test must be a number, got the string \"big\""
        );
        assert!(o.number("missing").unwrap().is_none());
        assert_eq!(
            o.require("missing", None::<f32>).unwrap_err().message,
            "h.test needs `missing`"
        );
        assert!(Opts::new("h.test", &Value::Boolean(true)).is_err());
    }

    #[test]
    fn a_misspelt_option_suggests_the_right_one() {
        let lua = Lua::new();
        let o = opts(&lua, "{ colour = 'red' }");
        let _ = (o.color("color"), o.number("size"));
        assert_eq!(
            o.finish().unwrap_err().message,
            "h.test has no option `colour`; did you mean `color`?"
        );
        let o = opts(&lua, "{ zebra = 1 }");
        let _ = (o.color("color"), o.number("size"));
        assert_eq!(
            o.finish().unwrap_err().message,
            "h.test has no option `zebra`"
        );
        assert!(opts(&lua, "{ 1, 2 }").finish().is_err());
        assert!(opts(&lua, "{}").finish().is_ok());
    }

    #[test]
    fn choices_list_what_is_possible() {
        let lua = Lua::new();
        let o = opts(&lua, "{ align = 'middle' }");
        let err = o
            .choice("align", &[("left", 0), ("center", 1), ("right", 2)])
            .unwrap_err();
        assert_eq!(
            err.message,
            "`align` of h.test must be \"left\", \"center\" or \"right\", \
             got the string \"middle\""
        );
    }

    #[test]
    fn sizes_may_be_one_number_or_two() {
        let lua = Lua::new();
        let size = |source: &str| {
            opts(&lua, source)
                .size("size")
                .map(|size| size.map(|s| s.map(|n| n.as_const().unwrap())))
        };
        assert_eq!(size("{ size = 5 }").unwrap(), Some([5.0, 5.0]));
        assert_eq!(size("{ size = { 5, 6 } }").unwrap(), Some([5.0, 6.0]));
        assert!(size("{ size = { 5 } }").is_err());
    }

    #[test]
    fn hands_may_be_tables_or_names() {
        let lua = Lua::new();
        let hand = |source: &str| hand_selector(&lua.load(source).eval::<Value>().unwrap());
        assert_eq!(hand("'left'"), Some(HandSel::Left));
        assert_eq!(hand("{ side = 'any' }"), Some(HandSel::Any));
        assert_eq!(hand("{ side = 'up' }"), None);
        assert_eq!(hand("7"), None);
    }
}
