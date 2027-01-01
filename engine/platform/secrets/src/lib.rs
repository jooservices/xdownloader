//! Secret store of the system: Credential Manager, Keychain or Secret Service, one entry per secret under the service name `xDownloader`.
#![deny(missing_docs)]
use async_trait::async_trait;
use keyring_core::{Entry, Error};
use xd_core::control::{Secret, SecretError, Secrets};

pub mod file;
pub mod linux;
pub mod macos;
pub mod memory;
pub mod owner;
pub mod windows;

pub use file::{KeyFileVault, parse_hex_key};
pub use memory::MemoryVault;
pub use owner::owner_only;

#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(target_os = "windows")]
use windows as system;

/// The service name of every entry.
const SERVICE: &str = "xDownloader";

/// The secrets of the user, kept by the system. The value is never written to a file by us.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemVault;

impl SystemVault {
    /// A handle to the store of the system; the store itself is opened on first use.
    pub fn new() -> Self {
        Self
    }
}

/// Translates the error of a system into a coded failure.
pub fn translate(error: Error) -> SecretError {
    match error {
        Error::NoEntry => SecretError::Missing,
        Error::NoStorageAccess(_) => SecretError::Locked,
        other => system::fallback(&other),
    }
}

fn entry(name: &str) -> Result<Entry, SecretError> {
    // Starts the store of the system once; without one, the next line reports it.
    let _ = keyring::Entry::store_status();
    Entry::new(SERVICE, name).map_err(translate)
}

/// The calls of the system block (D-Bus, Keychain), so they run on a thread made for it.
async fn blocking<T, F>(job: F) -> Result<T, SecretError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, SecretError> + Send + 'static,
{
    tokio::task::spawn_blocking(job)
        .await
        .unwrap_or(Err(SecretError::Denied))
}

#[async_trait]
impl Secrets for SystemVault {
    async fn open(&self, reference: &str) -> Result<Secret, SecretError> {
        let reference = reference.to_owned();
        blocking(move || {
            let value = entry(&reference)?.get_password().map_err(translate)?;
            Ok(Secret(value))
        })
        .await
    }

    async fn put(&self, name: &str, secret: Secret) -> Result<String, SecretError> {
        let name = name.to_owned();
        blocking(move || {
            entry(&name)?.set_password(&secret.0).map_err(translate)?;
            Ok(name)
        })
        .await
    }

    async fn remove(&self, reference: &str) -> Result<(), SecretError> {
        let reference = reference.to_owned();
        blocking(move || match entry(&reference)?.delete_credential() {
            Err(Error::NoEntry) => Ok(()),
            other => other.map_err(translate),
        })
        .await
    }
}

#[cfg(test)]
mod tests;
