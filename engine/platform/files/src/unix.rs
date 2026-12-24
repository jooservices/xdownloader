use std::fs::OpenOptions;
use std::io;

/// Unix has no sharing modes; every open already allows others to read, write and delete.
pub(super) fn share(_options: &mut OpenOptions) {}

/// A rename on Unix never waits for another program.
pub(super) fn is_in_use(_error: &io::Error) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_waits_on_unix() {
        share(&mut OpenOptions::new());
        assert!(!is_in_use(&io::Error::from(
            io::ErrorKind::PermissionDenied
        )));
    }
}
