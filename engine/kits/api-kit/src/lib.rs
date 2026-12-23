//! Routes, errors, ETag, idempotency and events of the REST API.
//!
//! A module gives its [`Routes`]; [`assemble`] puts them under `/api/v1` and returns the router and
//! the OpenAPI description that the Web UI is generated from. [`compare`] checks the description
//! against the approved file `api/openapi.yaml`.

mod compare;
mod routes;
mod run;

use std::sync::Arc;

use xd_core::control::{Downloads, Events};
use xd_store_kit::Pool;

pub use compare::compare;
pub use routes::{Routes, Switch, assemble, assemble_with, document};
pub use run::run;

/// What every route of every module can reach.
#[derive(Clone)]
pub struct ApiState {
    /// Commands to the core.
    pub downloads: Arc<dyn Downloads>,
    /// The database.
    pub pool: Pool,
    /// Where modules listen while the engine runs.
    pub events: Events,
}
