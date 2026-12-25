//! Feature `capture`: links that come from the browser.
//!
//! The pure rules live in [`domain`], the use cases in [`app`], the routes in [`http`] and the
//! table `capture_item` in `store`; [`prepare`] creates it.
#![deny(missing_docs)]

pub mod app;
pub mod domain;
pub mod http;
mod schema;
mod store;

use xd_store_kit::{Pool, StoreError};

pub use store::MODULE;

/// Creates the tables of the module when they are missing.
///
/// # Errors
/// The error of the store.
pub async fn prepare(pool: &Pool) -> Result<(), StoreError> {
    xd_store_kit::migrate(pool, MODULE, &store::MIGRATIONS)
        .await
        .map(|_| ())
}
