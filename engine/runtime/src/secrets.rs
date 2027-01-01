//! Chooses the secret store of the engine from the environment.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use xd_core::control::Secrets;
use xd_platform_secrets::{KeyFileVault, SystemVault};

use crate::Env;

/// Environment variable holding the path to the 64-hex key file outside the home folder.
pub const KEY_FILE_VARIABLE: &str = "XDOWNLOADER_SECRETS_KEY_FILE";

/// Which secret store the engine uses.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SecretsChoice {
    /// Encrypted file `secrets.bin` in the home folder unlocked by the key file at this path.
    KeyFile(PathBuf),
    /// Secret store of the operating system.
    System,
}

/// Decides between the key-file vault and the system store from `env`.
pub(crate) fn secrets_choice(env: Env<'_>) -> SecretsChoice {
    match env(KEY_FILE_VARIABLE).filter(|v| !v.is_empty()) {
        Some(path) => SecretsChoice::KeyFile(PathBuf::from(path)),
        None => SecretsChoice::System,
    }
}

/// Builds the chosen secret store without performing any file I/O.
pub(crate) fn build(choice: SecretsChoice, home: &Path) -> Arc<dyn Secrets> {
    match choice {
        SecretsChoice::KeyFile(path) => Arc::new(KeyFileVault::new(home, &path)),
        SecretsChoice::System => Arc::new(SystemVault::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use xd_core::control::{Secret, SecretError};

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn choice_uses_key_file_when_set_and_non_empty_else_system() {
        let set = env(&[(KEY_FILE_VARIABLE, "/keys/secrets.key")]);
        assert_eq!(
            secrets_choice(&set),
            SecretsChoice::KeyFile(PathBuf::from("/keys/secrets.key"))
        );

        let empty = env(&[(KEY_FILE_VARIABLE, "")]);
        assert_eq!(secrets_choice(&empty), SecretsChoice::System);

        let unset = env(&[]);
        assert_eq!(secrets_choice(&unset), SecretsChoice::System);
    }

    #[tokio::test]
    async fn build_key_file_does_no_io_and_starts_with_missing_key() {
        let home = tempfile::tempdir().unwrap();
        let keys = tempfile::tempdir().unwrap();
        let missing_dir = keys.path().join("absent");
        let missing_key = missing_dir.join("secrets.key");

        let vault = build(SecretsChoice::KeyFile(missing_key.clone()), home.path());
        assert!(!missing_dir.exists());
        assert_eq!(
            vault.open("site/a").await.unwrap_err(),
            SecretError::Missing
        );
        assert_eq!(
            vault.put("site/a", Secret("v".into())).await.unwrap_err(),
            SecretError::Locked
        );
        assert!(!missing_dir.exists());

        let _system = build(SecretsChoice::System, home.path());
    }
}
