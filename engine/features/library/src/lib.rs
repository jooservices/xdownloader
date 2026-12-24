//! Library: the user saves connections to servers and looks through their folders like on the own
//! computer.
//!
//! The routes of `/remotes` are in [`routes`]. A kind of server shows its folders through the
//! trait [`xd_net_kit::Listing`]; the module that knows the kind gives it to [`Remotes`].

mod app;
mod http;
mod remote;
mod roots;
mod store;

use xd_store_kit::{Migration, Pool, StoreError};

pub use app::duplicates::{Record, groups};
pub use http::{Local, Remotes, Storage, routes, storage_routes};

/// The name of the module, the prefix of its tables and the name of its routes.
pub const MODULE: &str = "library";

const MIGRATIONS: [Migration; 3] = [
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
