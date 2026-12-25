//! The words of `xdl settings`.
#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, guarded, verb};

const MODULES: Op = ("GET", "/modules");
const MODULE: Op = ("PATCH", "/modules/{id}");
const GET: Op = ("GET", "/modules/{id}/settings");
const SET: Op = ("PATCH", "/modules/{id}/settings");

/// The words of `xdl settings`.
pub const NOUN: Noun = Noun {
    name: "settings",
    about: "The modules and their settings",
    verbs: &[
        verb!("modules", "List the modules", MODULES),
        verb!("module", "Switch a module on or off", MODULE),
        verb!("get", "Show the settings of a module", GET),
        guarded!(
            "set",
            "Change the settings of a module",
            SET,
            Some("/modules/{id}/settings")
        ),
    ],
};

/// The operations that `xdl settings` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "settings",
    operations: &[MODULES, MODULE, GET, SET],
};
