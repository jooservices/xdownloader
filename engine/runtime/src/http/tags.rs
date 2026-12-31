//! The tags of the library mounted in the engine: `/tags` and `/tags/{name}`.
use std::collections::BTreeMap;

use http::Method;
use xd_api_kit::{Guarded, Role, Routes};

/// The guarded routes of the tags. Everybody who signed in sees the tags and their counts, only an
/// admin takes a tag off all downloads. The tables of the library are made before (see `desk` in
/// the assembly).
pub fn mount() -> Vec<Routes> {
    xd_api_kit::guard(vec![Guarded {
        routes: xd_feature_library::tags_routes(),
        needs: BTreeMap::from([
            ((Method::GET, "/tags"), Role::Viewer),
            ((Method::DELETE, "/tags/{name}"), Role::Admin),
        ]),
    }])
}
