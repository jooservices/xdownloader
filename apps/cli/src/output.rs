//! What a script can trust: the exit code of every kind of failure. The documents go to stdout and
//! the messages and the progress to stderr; that split is made where they are written.
use crate::client::CliError;

/// The exit codes of `xdl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Done = 0,
    Failed = 1,
    Usage = 2,
    NoEngine = 3,
    NotFound = 4,
    Refused = 5,
}

/// The code that Ctrl-C ends the wait with: 128 and the signal 2.
pub const INTERRUPTED: u8 = 130;

/// The exit code of an error, as a number: `Interrupted` is 130, the other errors are an `Exit`.
#[must_use]
pub const fn code_of(error: &CliError) -> u8 {
    match error {
        CliError::Interrupted => INTERRUPTED,
        other => exit_of(other) as u8,
    }
}

/// Usage 2; no engine 3; API 404 is 4; API 401 and 403 are 5; every other API error, and a failed
/// download that `--wait` saw, is 1. `Interrupted` is 1 here and 130 in `code_of`.
#[must_use]
pub const fn exit_of(error: &CliError) -> Exit {
    match error {
        CliError::Usage(_) => Exit::Usage,
        CliError::NoEngine(_) => Exit::NoEngine,
        CliError::Api { status: 404, .. } => Exit::NotFound,
        CliError::Api {
            status: 401 | 403, ..
        } => Exit::Refused,
        CliError::Api { .. } | CliError::Interrupted => Exit::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(status: u16) -> CliError {
        CliError::Api {
            status,
            code: "x".into(),
        }
    }

    #[test]
    fn test_ac1_every_failure_class_has_its_code() {
        let all = [
            (CliError::Usage(String::new()), Exit::Usage, 2),
            (CliError::NoEngine(String::new()), Exit::NoEngine, 3),
            (api(404), Exit::NotFound, 4),
            (api(401), Exit::Refused, 5),
            (api(403), Exit::Refused, 5),
            (api(200), Exit::Failed, 1),
            (api(422), Exit::Failed, 1),
            (api(500), Exit::Failed, 1),
        ];
        for (error, exit, code) in all {
            assert_eq!(exit_of(&error), exit, "{error:?}");
            assert_eq!(code_of(&error), code, "{error:?}");
        }
        assert_eq!(Exit::Done as u8, 0);
    }

    #[test]
    fn test_ac1_an_interrupted_wait_ends_with_130() {
        assert_eq!(code_of(&CliError::Interrupted), 130);
    }
}
