//! A vault in memory: the fake of the system store, for tests of other parts.
use async_trait::async_trait;
use std::{collections::BTreeMap, sync::Mutex};
use xd_core::control::{Secret, SecretError, Secrets};

/// Keeps secrets in memory only. It is a fake for tests and must not be used by the engine.
#[derive(Debug, Default)]
pub struct MemoryVault(Mutex<BTreeMap<String, String>>);

impl MemoryVault {
    /// An empty vault.
    pub fn new() -> Self {
        Self::default()
    }

    fn items(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, String>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[async_trait]
impl Secrets for MemoryVault {
    async fn open(&self, reference: &str) -> Result<Secret, SecretError> {
        let items = self.items();
        items
            .get(reference)
            .map(|value| Secret(value.clone()))
            .ok_or(SecretError::Missing)
    }

    async fn put(&self, name: &str, secret: Secret) -> Result<String, SecretError> {
        self.items().insert(name.to_owned(), secret.0);
        Ok(name.to_owned())
    }

    async fn remove(&self, reference: &str) -> Result<(), SecretError> {
        self.items().remove(reference);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn put_open_remove_round_trip() {
        let vault = MemoryVault::new();
        let reference = vault.put("node/a", Secret("v".into())).await.unwrap();
        assert_eq!(reference, "node/a");
        assert_eq!(vault.open("node/a").await.unwrap().0, "v");
        assert_eq!(vault.remove("node/a").await, Ok(()));
        assert_eq!(
            vault.open("node/a").await.unwrap_err(),
            SecretError::Missing
        );
    }

    #[tokio::test]
    async fn remove_of_an_unknown_name_is_ok() {
        assert_eq!(MemoryVault::new().remove("node/none").await, Ok(()));
    }

    #[tokio::test]
    async fn a_poisoned_lock_still_serves() {
        let vault = std::sync::Arc::new(MemoryVault::new());
        let same = vault.clone();
        let _ = std::thread::spawn(move || {
            let _guard = same.0.lock().unwrap();
            panic!("poison");
        })
        .join();
        vault.put("node/p", Secret("v".into())).await.unwrap();
        assert_eq!(vault.open("node/p").await.unwrap().0, "v");
    }
}
