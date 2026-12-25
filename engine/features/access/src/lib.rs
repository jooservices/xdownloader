//! Access: people on other devices sign in with a name and a password.
//!
//! A password is kept as an Argon2id hash ([`hash`], [`verify`]). A sign-in gives a session: 32
//! random bytes in the cookie `xdl_session`, of which only the SHA-256 hash is stored. A session
//! ends after 30 days without use, and when the password changes every other session of the user
//! ends. Wrong tries for a name or an address make the next tries wait ([`domain::throttle`]).
//!
//! The routes `/sessions`, `/sessions/current` and `/me/password` are in [`routes`]; [`guard`]
//! stands in front of every route of the engine and turns the cookie into an
//! [`xd_api_kit::Actor`].

pub mod domain;
mod http;
mod sessions;
mod store;

use xd_store_kit::{Migration, Pool, StoreError};

pub use domain::password::{hash, verify};
pub use http::{guard, routes};
pub use sessions::{Accounts, Clock, StartCodes};

/// The name of the module, the prefix of its tables and the name of its routes.
pub const MODULE: &str = "access";

const MIGRATIONS: [Migration; 1] = [Migration {
    module: MODULE,
    version: 1,
    sql: "CREATE TABLE access_user(id TEXT PRIMARY KEY, name TEXT UNIQUE, password_hash TEXT, role TEXT); \
          CREATE TABLE access_session(hash BLOB PRIMARY KEY, user TEXT, created_at INTEGER, used_at INTEGER)",
}];

/// Creates the tables of the module when they are missing.
///
/// # Errors
/// The error of the store.
pub async fn prepare(pool: &Pool) -> Result<(), StoreError> {
    xd_store_kit::migrate(pool, MODULE, &MIGRATIONS)
        .await
        .map(|_| ())
}
