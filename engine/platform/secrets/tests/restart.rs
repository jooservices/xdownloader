//! AC1: a saved secret can be opened by its reference after a restart (a new process).
use keyring_core::sample::Store;
use std::process::Command;
use xd_core::control::{Secret, Secrets};
use xd_platform_secrets::SystemVault;

const FILE: &str = "XD_SECRETS_TEST_FILE";

/// Starts the real store first so that it cannot replace the one of the test later.
fn use_store_in(path: &str) -> std::sync::Arc<Store> {
    let _ = keyring::Entry::store_status();
    let store = Store::new_with_backing(path).unwrap();
    keyring_core::set_default_store(store.clone());
    store
}

#[tokio::test]
async fn a_new_process_opens_what_the_old_one_put() {
    let Ok(path) = std::env::var(FILE) else {
        return parent().await;
    };
    use_store_in(&path);
    let secret = SystemVault::new().open("site/lms").await.unwrap();
    assert_eq!(secret.0, "hunter2");
}

async fn parent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.ron").to_str().unwrap().to_owned();
    let store = use_store_in(&path);
    let reference = SystemVault::new()
        .put("site/lms", Secret("hunter2".into()))
        .await
        .unwrap();
    assert_eq!(reference, "site/lms");
    store.save().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_new_process_opens_what_the_old_one_put"])
        .env(FILE, &path)
        .status()
        .unwrap();
    assert!(status.success());
}
