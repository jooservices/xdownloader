//! Maps a source error to the stable code the supervisor stores.

use xd_core::{control::Failure, source::SourceError};

/// The code a source error gets: a broken connection is `source.interrupted`, an answer that asks
/// to wait is `source.busy`.
pub(super) fn failure_of(error: SourceError) -> Failure {
    match error {
        SourceError::Transient {
            reason: _,
            retry_after_secs: None,
        } => Failure::new("source.interrupted"),
        SourceError::Transient {
            reason: _,
            retry_after_secs: Some(seconds),
        } => Failure::new("source.busy").with("retry_after", seconds),
        SourceError::Changed => Failure::new("source.changed"),
        SourceError::AuthRequired => Failure::new("source.sign_in"),
        SourceError::Permanent(failure) => failure,
    }
}

#[cfg(test)]
mod tests {
    use super::failure_of;
    use xd_core::{control::Failure, source::SourceError};

    #[test]
    fn every_source_error_has_its_code() {
        assert_eq!(
            failure_of(SourceError::Transient {
                reason: xd_core::source::TransientReason::Interrupted,
                retry_after_secs: None
            })
            .code,
            "source.interrupted"
        );
        let busy = failure_of(SourceError::Transient {
            reason: xd_core::source::TransientReason::Interrupted,
            retry_after_secs: Some(7),
        });
        assert_eq!(busy.code, "source.busy");
        assert_eq!(busy.values["retry_after"], "7");
        assert_eq!(failure_of(SourceError::Changed).code, "source.changed");
        assert_eq!(failure_of(SourceError::AuthRequired).code, "source.sign_in");
        let permanent = SourceError::Permanent(Failure::new("source.missing"));
        assert_eq!(failure_of(permanent).code, "source.missing");
    }
}
