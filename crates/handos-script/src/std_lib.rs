//! The parts of handOs that are written in Luau: the prelude, which builds the API, and the
//! standard library on top of it. Embedded in the binary and compiled once per process.

use std::{collections::HashMap, sync::OnceLock};

use crate::vm;

const PRELUDE: &str = include_str!("../../../runtime/prelude.luau");

/// Every module of `h.std` by name, as `handos api --std <name>` prints it.
pub const STD: [(&str, &str); 8] = [
    ("init", include_str!("../../../runtime/std/init.luau")),
    ("pointer", include_str!("../../../runtime/std/pointer.luau")),
    ("clutch", include_str!("../../../runtime/std/clutch.luau")),
    ("items", include_str!("../../../runtime/std/items.luau")),
    ("draw", include_str!("../../../runtime/std/draw.luau")),
    ("widgets", include_str!("../../../runtime/std/widgets.luau")),
    ("voice", include_str!("../../../runtime/std/voice.luau")),
    ("music", include_str!("../../../runtime/std/music.luau")),
];

/// The type definitions for editors (`handos api --types`).
pub const TYPES: &str = include_str!("../../../runtime/types/handos.d.luau");

/// The starter script `handos init` writes, which is also what runs when there is no script.
pub const STARTER: &str = include_str!("../../../runtime/starter.luau");

/// The compiled module, or `None` when there is no such module.
pub(crate) fn bytecode(name: &str) -> Option<&'static [u8]> {
    static CODE: OnceLock<HashMap<&'static str, Vec<u8>>> = OnceLock::new();
    CODE.get_or_init(|| {
        STD.iter()
            .chain([&("prelude", PRELUDE)])
            .filter_map(|(name, source)| match vm::compiler().compile(source) {
                Ok(code) => Some((*name, code)),
                Err(error) => {
                    // A test compiles all of them, so this does not happen in a release.
                    tracing::error!("the built-in module {name} does not compile: {error}");
                    None
                }
            })
            .collect()
    })
    .get(name)
    .map(Vec::as_slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_module_compiles() {
        for name in STD.iter().map(|(name, _)| *name).chain(["prelude"]) {
            assert!(bytecode(name).is_some(), "{name}");
        }
        assert!(bytecode("nope").is_none());
    }
}
