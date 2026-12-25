//! What a run reports when it does not end well.
use std::fmt::Display;

/// A run that did not end well.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The tool could not do its work: no engine program, no port, a refused request.
    Setup(String),
    /// The promise is broken: after the kill the engine did not finish, or the file is wrong.
    Promise(String),
}

impl Failure {
    /// The exit code: 1 when the promise is broken, 2 when the tool could not run the test.
    pub const fn code(&self) -> u8 {
        match self {
            Self::Promise(_) => 1,
            Self::Setup(_) => 2,
        }
    }

    /// What went wrong.
    pub fn text(&self) -> &str {
        match self {
            Self::Promise(text) | Self::Setup(text) => text,
        }
    }
}

/// An error with the name of what failed in front of it: `connect: refused`.
pub fn failed<E: Display>(what: &str) -> impl FnOnce(E) -> String + '_ {
    move |error| format!("{what}: {error}")
}

/// A path as text with `/` between the parts, on every system.
pub fn show(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn it_has_one_exit_code_for_each_kind() {
        assert_eq!(Failure::Promise("a".into()).code(), 1);
        assert_eq!(Failure::Setup("b".into()).code(), 2);
        assert_eq!(Failure::Promise("a".into()).text(), "a");
        assert_eq!(Failure::Setup("b".into()).text(), "b");
    }

    #[test]
    fn it_puts_the_name_before_the_error() {
        assert_eq!(failed("connect")("refused"), "connect: refused");
    }

    #[test]
    fn it_shows_paths_with_a_slash() {
        assert_eq!(show(Path::new("a\\b/c")), "a/b/c");
    }
}
