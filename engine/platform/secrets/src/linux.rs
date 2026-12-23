//! Linux: the Secret Service over D-Bus.
use keyring_core::Error;
use xd_core::control::SecretError;

/// Errors that need a decision of this system. A headless Linux without Secret Service has no default store, which means locked.
pub fn fallback(error: &Error) -> SecretError {
    match error {
        Error::NoDefaultStore => SecretError::Locked,
        _ => SecretError::Denied,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_secret_service_is_locked() {
        assert_eq!(fallback(&Error::NoDefaultStore), SecretError::Locked);
    }

    #[test]
    fn other_failures_are_denied() {
        assert_eq!(
            fallback(&Error::TooLong("x".into(), 1)),
            SecretError::Denied
        );
    }
}
