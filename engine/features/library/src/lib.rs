//! Library: the user saves connections to servers and looks through their folders like on the own
//! computer.
//!
//! The routes of `/remotes` are in [`routes`]. A kind of server shows its folders through the
//! trait [`xd_net_kit::Listing`]; the module that knows the kind gives it to [`Remotes`].

mod app;
mod category_store;
pub mod domain;
mod http;
mod remote;
mod roots;
mod store;

use xd_store_kit::{Migration, Pool, StoreError};

pub use app::after::{
    Completed, CompletedLookup, LISTENER as AFTER_LISTENER, ORDER, Runner, StepResult,
    opening_risk, result_of, save_result,
};
pub use app::duplicates::{Record, groups};
pub use app::move_file::{MOVE_SUFFIX, move_file, sweep_moves};
pub use app::remove::{Removed, TrashedFile, remove_files, restore};
pub use app::tidy::{
    Presence, Record as TidyRecord, TIDY_EVERY, Tidy, expired, presence, presence_of,
};
pub use app::transfer::{
    ListFile, ListItem, Reading, Row, VERSION, duplicate_flags, inspect, read, write_csv,
    write_json,
};
pub use domain::category::{Categories, CategoryRow, Clock, choose};
pub use domain::filter::{Clause, fold, parse};
pub use domain::recent_folders::{SETTINGS_SCHEMA, remember, remembered};
pub use http::{
    DesiredState, Group, Local, Preferences, Remotes, Storage, categories_routes, groups_routes,
    open_group, preferences_routes, progress, routes, saved_filter_routes, storage_routes,
    tags_routes,
};
pub use store::{Tag, Text, TextChange, clean_tag, save_text, text_of};

/// The name of the module, the prefix of its tables and the name of its routes.
pub const MODULE: &str = "library";

const MIGRATIONS: [Migration; 12] = [
    Migration {
        module: MODULE,
        version: 1,
        sql: "CREATE TABLE library_remote(id TEXT PRIMARY KEY, owner TEXT, json TEXT)",
    },
    Migration {
        module: MODULE,
        version: 2,
        sql: "CREATE TABLE library_duplicate(download_id TEXT PRIMARY KEY, group_no INTEGER)",
    },
    Migration {
        module: MODULE,
        version: 3,
        sql: "CREATE TABLE library_root(id TEXT PRIMARY KEY, path TEXT)",
    },
    Migration {
        module: MODULE,
        version: 4,
        sql: "CREATE TABLE library_saved_filter(id TEXT PRIMARY KEY, owner TEXT, name TEXT, filter TEXT, pinned INTEGER)",
    },
    Migration {
        module: MODULE,
        version: 5,
        sql: "CREATE TABLE library_search(download_id TEXT PRIMARY KEY, folded TEXT)",
    },
    Migration {
        module: MODULE,
        version: 6,
        sql: "CREATE TABLE library_preference(owner TEXT PRIMARY KEY, json TEXT)",
    },
    Migration {
        module: MODULE,
        version: 7,
        sql: "CREATE TABLE library_category(id TEXT PRIMARY KEY, name TEXT, extensions TEXT, sites TEXT, root TEXT, pattern TEXT, position INTEGER);
INSERT INTO library_category VALUES
('c_video', 'Video', '[\"mp4\",\"mkv\",\"avi\",\"mov\",\"webm\"]', '[]', 'downloads', 'Video', 0),
('c_music', 'Nhạc', '[\"mp3\",\"flac\",\"m4a\",\"ogg\",\"wav\"]', '[]', 'downloads', 'Nhạc', 1),
('c_docs', 'Tài liệu', '[\"pdf\",\"doc\",\"docx\",\"xls\",\"xlsx\",\"ppt\",\"pptx\",\"txt\",\"epub\"]', '[]', 'downloads', 'Tài liệu', 2),
('c_software', 'Phần mềm', '[\"exe\",\"msi\",\"dmg\",\"pkg\",\"deb\",\"rpm\",\"appimage\",\"apk\"]', '[]', 'downloads', 'Phần mềm', 3),
('c_archive', 'File nén', '[\"zip\",\"rar\",\"7z\",\"tar\",\"gz\",\"bz2\",\"xz\",\"iso\"]', '[]', 'downloads', 'File nén', 4),
('c_other', 'Khác', '[]', '[]', 'downloads', 'Khác', 5)",
    },
    Migration {
        module: MODULE,
        version: 8,
        sql: "CREATE TABLE library_tag(download_id TEXT, name TEXT, PRIMARY KEY(download_id, name))",
    },
    Migration {
        module: MODULE,
        version: 9,
        sql: "CREATE TABLE library_note(download_id TEXT PRIMARY KEY, text TEXT, page_url TEXT)",
    },
    Migration {
        module: MODULE,
        version: 10,
        sql: "CREATE TABLE library_result(download_id TEXT PRIMARY KEY, verified TEXT, scan TEXT, failure_json TEXT)",
    },
    Migration {
        module: MODULE,
        version: 11,
        sql: "CREATE TABLE library_group(id TEXT PRIMARY KEY, owner TEXT, name TEXT)",
    },
    Migration {
        module: MODULE,
        version: 12,
        sql: "CREATE TABLE library_presence(download_id TEXT PRIMARY KEY, presence TEXT, finished_at INTEGER)",
    },
];

/// Creates the tables of the module when they are missing.
///
/// # Errors
/// The error of the store.
pub async fn prepare(pool: &Pool) -> Result<(), StoreError> {
    xd_store_kit::migrate(pool, MODULE, &MIGRATIONS)
        .await
        .map(|_| ())
}
