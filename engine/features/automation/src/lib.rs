//! Feature `automation`: new entries of feeds, podcasts and channels are loaded by themselves.
//!
//! [`app::feed`] reads a feed and tells which entries are new. The ids that were seen are kept in
//! the table `automation_seen`, created by [`prepare`].

pub mod app;

use xd_store_kit::{Migration, Pool, StoreError};

/// The name of the module and the prefix of its tables.
pub const MODULE: &str = "automation";

const MIGRATIONS: [Migration; 1] = [Migration {
    module: MODULE,
    version: 1,
    sql: "CREATE TABLE automation_seen(subscription TEXT, item TEXT, \
          PRIMARY KEY(subscription, item))",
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
