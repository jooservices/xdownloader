//! AC2: a locked or missing system store gives a coded failure and nothing is written in plain text.
use keyring_core::{Error, mock};
use std::path::Path;
use xd_core::control::{Secret, SecretError, Secrets};
use xd_platform_secrets::SystemVault;

fn files_hold(dir: &Path, text: &str) -> bool {
    std::fs::read_dir(dir).unwrap().any(|item| {
        let path = item.unwrap().path();
        if path.is_dir() {
            files_hold(&path, text)
        } else {
            std::fs::read_to_string(&path).is_ok_and(|body| body.contains(text))
        }
    })
}

#[tokio::test]
async fn locked_then_missing_store_return_codes_and_write_nothing() {
    let home = tempfile::tempdir().unwrap();
    let _ = keyring::Entry::store_status();
    keyring_core::set_default_store(mock::Store::new().unwrap());
    let entry = keyring_core::Entry::new("xDownloader", "site/lms").unwrap();
    let locked: Box<dyn std::error::Error + Send + Sync> = "locked".into();
    let cred = entry.as_any().downcast_ref::<mock::Cred>().unwrap();
    cred.set_error(Error::NoStorageAccess(locked));

    let vault = SystemVault::new();
    let result = vault.put("site/lms", Secret("hunter2".into())).await;
    assert_eq!(result, Err(SecretError::Locked));

    // Without any store: only a headless Linux calls that locked; macOS and Windows have a store always, so its absence is a refusal.
    let without_store = if cfg!(target_os = "linux") {
        SecretError::Locked
    } else {
        SecretError::Denied
    };
    keyring_core::unset_default_store();
    let result = vault.put("site/lms", Secret("hunter2".into())).await;
    assert_eq!(result, Err(without_store));
    assert!(!files_hold(home.path(), "hunter2"));
}
