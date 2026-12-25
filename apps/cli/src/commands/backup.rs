//! The words of `xdl backup`.
#[cfg(test)]
use super::coverage::CommandInfo;
use super::table::{Noun, Op, verb};

const LIST: Op = ("GET", "/backups");
const CREATE: Op = ("POST", "/backups");
const RESTORE: Op = ("POST", "/backups/{id}/restorations");
const SETTINGS_LIST: Op = ("GET", "/settings-backups");
const SETTINGS_CREATE: Op = ("POST", "/settings-backups");
const SETTINGS_RESTORE: Op = ("POST", "/settings-backups/{id}/restorations");

/// The words of `xdl backup`.
pub const NOUN: Noun = Noun {
    name: "backup",
    about: "Backups of the data and of the settings",
    verbs: &[
        verb!("list", "List the backups", LIST),
        verb!("create", "Make a backup", CREATE),
        verb!("restore", "Restore a backup", RESTORE),
        verb!(
            "settings-list",
            "List the backups of the settings",
            SETTINGS_LIST,
        ),
        verb!(
            "settings-create",
            "Make a backup of the settings",
            SETTINGS_CREATE,
        ),
        verb!(
            "settings-restore",
            "Restore a backup of the settings",
            SETTINGS_RESTORE,
        ),
    ],
};

/// The operations that `xdl backup` covers.
#[cfg(test)]
pub const INFO: CommandInfo = CommandInfo {
    name: "backup",
    operations: &[
        LIST,
        CREATE,
        RESTORE,
        SETTINGS_LIST,
        SETTINGS_CREATE,
        SETTINGS_RESTORE,
    ],
};
