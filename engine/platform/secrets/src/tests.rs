use super::*;
use keyring_core::mock::{Cred, Store};
use std::sync::Once;

static START: Once = Once::new();

/// Puts the mock in place of the system store, after the real one had its chance to start.
fn mock() {
    START.call_once(|| {
        let _ = keyring::Entry::store_status();
        keyring_core::set_default_store(Store::new().unwrap());
    });
}

fn fail_next(name: &str, error: Error) {
    mock();
    let entry = Entry::new(SERVICE, name).unwrap();
    entry
        .as_any()
        .downcast_ref::<Cred>()
        .unwrap()
        .set_error(error);
}

fn platform() -> Box<dyn std::error::Error + Send + Sync> {
    "platform".into()
}

#[tokio::test]
async fn put_then_open_gives_the_value_back() {
    mock();
    let vault = SystemVault::new();
    let reference = vault.put("site/unit-a", Secret("hunter2".into())).await;
    assert_eq!(reference.as_deref(), Ok("site/unit-a"));
    assert_eq!(vault.open("site/unit-a").await.unwrap().0, "hunter2");
}

#[tokio::test]
async fn open_of_an_unknown_name_is_missing() {
    mock();
    let result = SystemVault.open("node/unit-unknown").await;
    assert_eq!(result.unwrap_err(), SecretError::Missing);
}

#[tokio::test]
async fn remove_forgets_the_value() {
    mock();
    let vault = SystemVault::new();
    vault.put("proxy/unit-b", Secret("x".into())).await.unwrap();
    assert_eq!(vault.remove("proxy/unit-b").await, Ok(()));
    let result = vault.open("proxy/unit-b").await;
    assert_eq!(result.unwrap_err(), SecretError::Missing);
}

#[tokio::test]
async fn remove_of_an_unknown_name_is_missing() {
    mock();
    let result = SystemVault::new().remove("proxy/unit-none").await;
    assert_eq!(result, Err(SecretError::Missing));
}

#[tokio::test]
async fn a_locked_store_is_locked_for_every_call() {
    let vault = SystemVault::new();
    fail_next("site/unit-l1", Error::NoStorageAccess(platform()));
    assert_eq!(
        vault.open("site/unit-l1").await.unwrap_err(),
        SecretError::Locked
    );
    fail_next("site/unit-l2", Error::NoStorageAccess(platform()));
    let put = vault.put("site/unit-l2", Secret("x".into())).await;
    assert_eq!(put, Err(SecretError::Locked));
    fail_next("site/unit-l3", Error::NoStorageAccess(platform()));
    assert_eq!(vault.remove("site/unit-l3").await, Err(SecretError::Locked));
}

#[tokio::test]
async fn a_refusal_of_the_system_is_denied() {
    fail_next("site/unit-d", Error::PlatformFailure(platform()));
    let result = SystemVault::new().open("site/unit-d").await;
    assert_eq!(result.unwrap_err(), SecretError::Denied);
}

#[tokio::test]
async fn a_panic_of_the_system_call_is_denied() {
    let result: Result<(), SecretError> = blocking(|| panic!("system call died")).await;
    assert_eq!(result, Err(SecretError::Denied));
}

#[test]
fn translate_follows_the_table() {
    assert_eq!(translate(Error::NoEntry), SecretError::Missing);
    assert_eq!(
        translate(Error::NoStorageAccess(platform())),
        SecretError::Locked
    );
    assert_eq!(translate(Error::BadEncoding(vec![])), SecretError::Denied);
}

#[test]
fn the_service_name_is_fixed() {
    assert_eq!(SERVICE, "xDownloader");
}
