//! The groups (bundles of downloads) of the library mounted in the engine: `/groups` and
//! `/groups/{id}`.
use std::collections::BTreeMap;

use http::Method;
use xd_api_kit::{Guarded, Role, Routes};

/// The guarded routes of the groups. Viewers see their own bundles; members and admins create,
/// change and remove bundles. The tables of the library are made before (see `desk` in the
/// assembly).
pub fn mount() -> Vec<Routes> {
    xd_api_kit::guard(vec![Guarded {
        routes: xd_feature_library::groups_routes(),
        needs: BTreeMap::from([
            ((Method::GET, "/groups"), Role::Viewer),
            ((Method::POST, "/groups"), Role::Member),
            ((Method::PATCH, "/groups/{id}"), Role::Member),
            ((Method::DELETE, "/groups/{id}"), Role::Member),
        ]),
    }])
}
