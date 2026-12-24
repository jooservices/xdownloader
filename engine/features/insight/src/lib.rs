//! Feature `insight`: measures where a download loses time and names the bottleneck.
#![deny(missing_docs)]

pub mod app;
pub mod domain;
pub mod http;
pub mod store;

use xd_store_kit::{Pool, StoreError};

/// The name of the module, the prefix of its tables and the name of its routes.
pub const MODULE: &str = "insight";

/// Creates the tables of the module when they are missing.
///
/// # Errors
/// The error of the store.
pub async fn prepare(pool: &Pool) -> Result<(), StoreError> {
    xd_store_kit::migrate(
        pool,
        MODULE,
        &[store::log::MIGRATION, store::daily::MIGRATION],
    )
    .await
    .map(|_| ())
}
