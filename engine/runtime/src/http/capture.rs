//! The capture feature mounted in the engine: browser clicks turned into downloads.
use xd_api_kit::Routes;
use xd_store_kit::{Pool, StoreError};

/// Prepares the capture tables and returns the guarded `/captures` and `/captures/{id}` routes.
///
/// # Errors
/// The error of the store.
pub async fn mount(pool: &Pool) -> Result<Vec<Routes>, StoreError> {
    xd_feature_capture::prepare(pool).await?;
    Ok(xd_api_kit::guard(vec![
        xd_feature_capture::http::captures::routes(),
    ]))
}
