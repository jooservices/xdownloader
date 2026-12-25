//! Routes, errors, ETag, idempotency and events of the REST API.
//!
//! A module gives its [`Routes`]; [`assemble`] puts them under `/api/v1` and returns the router and
//! the OpenAPI description that the Web UI is generated from. [`compare`] checks the description
//! against the approved file `api/openapi.yaml`.

mod actor;
mod compare;
mod etag;
mod events;
mod idempotency;
mod page;
mod problem;
mod routes;
mod run;

use std::sync::Arc;

use xd_core::control::{Downloads, Events};
use xd_store_kit::Pool;

pub use actor::{Actor, Guarded, Role, Via, guard, may};
pub use compare::compare;
pub use etag::{IfMatch, etag};
pub use events::{Live, Progress, ProgressHub};
pub use idempotency::{once, scope};
pub use page::{DEFAULT_LIMIT, MAX_LIMIT, Page, limit};
pub use problem::Problem;
pub use routes::{Routes, Switch, assemble, assemble_guarded, assemble_with, document};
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
