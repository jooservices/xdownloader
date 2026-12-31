//! The categories of the library mounted in the engine: `/categories` and `/categories/{id}`.
use std::collections::BTreeMap;
use std::sync::Arc;

use http::Method;
use xd_api_kit::{Guarded, Role, Routes};
use xd_platform_files::DiskFiles;

/// The guarded routes of the categories; `files` holds the folders a category may use. Everybody
/// who signed in sees them, only an admin changes them (Rights, engine rules). The tables of the
/// library are made before (see `desk` in the assembly).
pub fn mount(files: Arc<DiskFiles>) -> Vec<Routes> {
    xd_api_kit::guard(vec![Guarded {
        routes: xd_feature_library::categories_routes(files),
        needs: BTreeMap::from([
            ((Method::GET, "/categories"), Role::Viewer),
            ((Method::POST, "/categories"), Role::Admin),
            ((Method::PATCH, "/categories/{id}"), Role::Admin),
            ((Method::DELETE, "/categories/{id}"), Role::Admin),
        ]),
    }])
}
