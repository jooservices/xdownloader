//! People who sign in with a name and a password: the module of access, mounted in the engine.
use std::sync::Arc;

use xd_api_kit::Routes;
use xd_feature_access::Accounts;
use xd_store_kit::{Pool, StoreError};

use super::Access;
use super::start_code::Codes;

/// Makes the tables of access, lets `access` accept the cookie of a signed-in person, and returns
/// the routes `/sessions` and `/me/password`. The start codes of the engine are the ones that
/// `POST /sessions` accepts, and the cookie gets `Secure` when the engine is served over HTTPS.
///
/// # Errors
/// The error of the store.
pub async fn mount(access: &Arc<Access>, pool: &Pool) -> Result<Routes, StoreError> {
    xd_feature_access::prepare(pool).await?;
    let accounts = Accounts::new(pool.clone(), Arc::new(Codes(Arc::downgrade(access))));
    let accounts = Arc::new(if access.is_https() {
        accounts.over_https()
    } else {
        accounts
    });
    access.use_accounts(accounts.clone());
    Ok(xd_feature_access::routes(accounts))
}
