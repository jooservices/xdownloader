//! Windows: the Credential Manager.
use keyring_core::Error;
use xd_core::control::SecretError;

/// Errors that need a decision of this system: every other failure is a refusal.
pub fn fallback(_error: &Error) -> SecretError {
    SecretError::Denied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_other_failure_is_denied() {
        assert_eq!(fallback(&Error::NoDefaultStore), SecretError::Denied);
    }
}
