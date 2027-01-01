//! AC2: a secret saved with `KeyFileVault` can be opened in a new process with the same paths.
use std::path::Path;
use std::process::Command;

use xd_core::control::{Secret, Secrets};
use xd_platform_secrets::KeyFileVault;

const HOME_ENV: &str = "XD_KEYFILE_TEST_HOME";
const KEY_ENV: &str = "XD_KEYFILE_TEST_KEY";
const ENTRY: &str = "site/lms.hust.edu.vn";
const VALUE: &str = "Passw0rd!x1";

#[tokio::test]
async fn a_new_process_opens_what_the_old_one_put() {
    let (Ok(home), Ok(key)) = (std::env::var(HOME_ENV), std::env::var(KEY_ENV)) else {
        return parent().await;
    };
    let vault = KeyFileVault::new(Path::new(&home), Path::new(&key));
    let secret = vault.open(ENTRY).await.unwrap();
    assert_eq!(secret.0, VALUE);
}

async fn parent() {
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let key_file = keys.path().join("secrets.key");

    let vault = KeyFileVault::new(home.path(), &key_file);
    let reference = vault.put(ENTRY, Secret(VALUE.into())).await.unwrap();
    assert_eq!(reference, ENTRY);

    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_new_process_opens_what_the_old_one_put"])
        .env(HOME_ENV, home.path())
        .env(KEY_ENV, &key_file)
        .status()
        .unwrap();
    assert!(status.success());
}
