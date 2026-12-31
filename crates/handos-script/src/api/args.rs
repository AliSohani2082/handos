//! Positional arguments of a host function, read with messages that name them.

use handos_model::{ApiError, Id, Num, Point, Role, Trigger};
use mlua::{Function, Table, Value};

use crate::{
    opts::{self, Opts},
    values,
};

pub(crate) struct Args {
    /// What the script called, for messages: `h.signal.lerp`.
    pub call: &'static str,
    pub values: Vec<Value>,
}

impl Args {
    /// The argument at `index`, `Nil` when it was left out.
    pub fn value(&self, index: usize) -> Value {
        self.values.get(index).cloned().unwrap_or(Value::Nil)
    }

    pub fn given(&self, index: usize) -> bool {
        self.values.get(index).is_some_and(|value| !value.is_nil())
    }

    pub fn wrong(&self, name: &str, expected: &str, got: &Value) -> ApiError {
        ApiError::invalid(format!(
            "`{name}` of {} must be {expected}, got {}",
            self.call,
            values::describe(got)
        ))
    }

    /// A required argument.
    pub fn read<T>(
        &self,
        index: usize,
        name: &str,
        expected: &str,
        convert: impl FnOnce(&Value) -> Option<T>,
    ) -> Result<T, ApiError> {
        let value = self.value(index);
        convert(&value).ok_or_else(|| self.wrong(name, expected, &value))
    }

    /// An argument that may be left out.
    pub fn maybe<T>(
        &self,
        index: usize,
        name: &str,
        expected: &str,
        convert: impl FnOnce(&Value) -> Option<T>,
    ) -> Result<Option<T>, ApiError> {
        if self.given(index) {
            self.read(index, name, expected, convert).map(Some)
        } else {
            Ok(None)
        }
    }

    pub fn point(&self, index: usize, name: &str) -> Result<Point, ApiError> {
        self.read(
            index,
            name,
            "a Point such as h.hand.right.index.tip",
            values::point,
        )
    }

    pub fn num(&self, index: usize, name: &str) -> Result<Num, ApiError> {
        self.read(index, name, "a number or a Number signal", values::num)
    }

    pub fn number(&self, index: usize, name: &str) -> Result<f32, ApiError> {
        self.read(index, name, "a number", values::finite)
    }

    /// A duration: a number that is not negative.
    pub fn seconds(&self, index: usize, name: &str) -> Result<f32, ApiError> {
        self.read(index, name, "a number of seconds", |value| {
            values::seconds(value)
        })
    }

    pub fn string(&self, index: usize, name: &str) -> Result<String, ApiError> {
        self.read(index, name, "a string", |value| {
            Some(value.as_string()?.to_str().ok()?.to_owned())
        })
    }

    pub fn function(&self, index: usize, name: &str) -> Result<Function, ApiError> {
        self.read(index, name, "a function", |value| {
            value.as_function().cloned()
        })
    }

    pub fn trigger(&self, index: usize, name: &str) -> Result<Trigger, ApiError> {
        self.read(
            index,
            name,
            "a trigger such as h.gesture.pinch({ … })",
            values::trigger,
        )
    }

    pub fn role(&self, index: usize) -> Result<Role, ApiError> {
        self.read(index, "hand", "h.hand.left or h.hand.right", opts::role)
    }

    /// An item handle; its id and the handle itself.
    pub fn item(&self, index: usize) -> Result<(Id, Table), ApiError> {
        self.read(index, "item", "a canvas item", |value| {
            Some((values::item(value)?, value.as_table()?.clone()))
        })
    }

    pub fn id(&self, index: usize) -> Result<Id, ApiError> {
        self.read(index, "handle", "a handle", values::id)
    }

    pub fn opts(&self, index: usize) -> Result<Opts, ApiError> {
        Opts::new(self.call, &self.value(index))
    }
}
