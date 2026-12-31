//! The routes of the module `library`.

mod categories;
mod groups;
mod preferences;
mod remotes;
mod search;
mod storage;
mod tags;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Extension;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::Routes;
use xd_core::lane::Lanes;
use xd_net_kit::Listing;

/// What the routes of the connections need besides the database: who can show the folders of each
/// kind of server, and the lanes to reach them.
pub struct Remotes {
    listings: BTreeMap<String, Arc<dyn Listing>>,
    lanes: Arc<dyn Lanes>,
}

impl Remotes {
    /// `listings` are the kinds of server that can be listed, by the name of the protocol.
    #[must_use]
    pub fn new(listings: BTreeMap<String, Arc<dyn Listing>>, lanes: Arc<dyn Lanes>) -> Self {
        Self { listings, lanes }
    }
}

/// The routes of the module `library` for the saved connections, without the `/api/v1` prefix.
#[must_use]
pub fn routes(remotes: Arc<Remotes>) -> Routes {
    let router = OpenApiRouter::new()
        .routes(routes!(remotes::list, remotes::add))
        .routes(routes!(remotes::change, remotes::remove))
        .routes(routes!(remotes::entries))
        .layer(Extension(remotes));
    Routes {
        module: crate::MODULE,
        router,
    }
}

/// Saved filters, without the `/api/v1` prefix.
#[must_use]
pub fn saved_filter_routes() -> Routes {
    search::routes()
}

pub use categories::categories_routes;
pub use groups::{DesiredState, Group, groups_routes, open_group, progress};
pub use preferences::{Preferences, preferences_routes};
pub use storage::{Local, Storage, storage_routes};
pub use tags::tags_routes;
