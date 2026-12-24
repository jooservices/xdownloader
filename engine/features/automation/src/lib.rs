//! Feature `automation`: new entries of feeds, podcasts and channels are loaded by themselves.
//!
//! [`app::feed`] reads a feed and tells which entries are new. The ids that were seen are kept in
//! the table `automation_seen`, created by [`prepare`].

pub mod app;
mod http;
mod store;

use xd_store_kit::{Migration, Pool, StoreError};

pub use app::delivery::{FAILED, Sender, deliver_due, run};
pub use app::webhook::signature;
pub use http::routes as webhook_routes;
pub use store::Webhook;

/// The name of the module and the prefix of its tables.
pub const MODULE: &str = "automation";

const MIGRATIONS: [Migration; 2] = [
    Migration {
        module: MODULE,
        version: 1,
        sql: "CREATE TABLE automation_seen(subscription TEXT, item TEXT, \
              PRIMARY KEY(subscription, item))",
    },
    Migration {
        module: MODULE,
        version: 2,
        sql: "CREATE TABLE automation_webhook(id TEXT PRIMARY KEY, json TEXT, secret_ref TEXT); \
              CREATE TABLE automation_delivery(webhook TEXT, event_id INTEGER, tries INTEGER, \
              next_at INTEGER, PRIMARY KEY(webhook, event_id))",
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
