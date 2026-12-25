//! Access: people on other devices sign in with a name and a password.
//!
//! A password is kept as an Argon2id hash ([`hash`], [`verify`]). A sign-in gives a session: 32
//! random bytes in the cookie `xdl_session`, of which only the SHA-256 hash is stored. A session
//! ends after 30 days without use, and when the password changes every other session of the user
//! ends. Wrong tries for a name or an address make the next tries wait ([`domain::throttle`]).
//!
//! The routes `/sessions`, `/sessions/current`, `/me/password`, `/clients` and `/setup` are in
//! [`routes`]; [`guard`] stands in front of every route of the engine and turns the cookie, or the
//! key of a client (`Authorization: Bearer xdl_...`), into an [`xd_api_kit::Actor`]. A key is shown
//! once, only its hash is stored, and deleting it ends its open event streams. A new engine has no
//! user: [`setup`] creates the administrator once, from this computer or with the code of the log.

mod clients;
pub mod domain;
mod http;
mod sessions;
mod store;

use xd_store_kit::{Migration, Pool, StoreError};

pub use clients::KeyId;
pub use domain::password::{hash, verify};
pub use http::setup::{User, note_remote, setup};
pub use http::{guard, routes};
pub use sessions::{Accounts, Clock, StartCodes};

/// The name of the module, the prefix of its tables and the name of its routes.
pub const MODULE: &str = "access";

const MIGRATIONS: [Migration; 3] = [
    Migration {
        module: MODULE,
        version: 1,
        sql: "CREATE TABLE access_user(id TEXT PRIMARY KEY, name TEXT UNIQUE, password_hash TEXT, role TEXT); \
          CREATE TABLE access_session(hash BLOB PRIMARY KEY, user TEXT, created_at INTEGER, used_at INTEGER)",
    },
    Migration {
        module: MODULE,
        version: 2,
        sql: "CREATE TABLE access_client(id TEXT PRIMARY KEY, name TEXT, kind TEXT, role TEXT, scope TEXT, \
              owner TEXT, hash BLOB UNIQUE, created_at INTEGER, last_used_at INTEGER)",
    },
    Migration {
        module: MODULE,
        version: 3,
        sql: "ALTER TABLE access_user ADD COLUMN roots TEXT NOT NULL DEFAULT '[]'; \
              ALTER TABLE access_user ADD COLUMN quota_bytes INTEGER; \
              ALTER TABLE access_user ADD COLUMN bytes_per_sec INTEGER; \
              ALTER TABLE access_user ADD COLUMN may_delete_files INTEGER NOT NULL DEFAULT 1; \
              ALTER TABLE access_user ADD COLUMN disabled INTEGER NOT NULL DEFAULT 0; \
              ALTER TABLE access_user ADD COLUMN last_seen_at INTEGER; \
              ALTER TABLE access_user ADD COLUMN remote INTEGER NOT NULL DEFAULT 1; \
              CREATE TABLE access_setup_code(code TEXT NOT NULL, expires_at INTEGER NOT NULL, tries_left INTEGER NOT NULL)",
    },
];

/// Creates the tables of the module when they are missing.
///
/// # Errors
/// The error of the store.
pub async fn prepare(pool: &Pool) -> Result<(), StoreError> {
    xd_store_kit::migrate(pool, MODULE, &MIGRATIONS).await?;
    note_remote(pool, std::env::var("XDOWNLOADER_REMOTE").ok()).await
}
