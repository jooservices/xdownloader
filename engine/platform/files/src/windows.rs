use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;

const SHARE_READ: u32 = 0x1;
const SHARE_WRITE: u32 = 0x2;
const SHARE_DELETE: u32 = 0x4;
const ACCESS_DENIED: i32 = 5;
const SHARING_VIOLATION: i32 = 32;
const LOCK_VIOLATION: i32 = 33;

/// Lets other programs read, write and delete the file while it is open.
pub(super) fn share(options: &mut OpenOptions) {
    options.share_mode(SHARE_READ | SHARE_WRITE | SHARE_DELETE);
}

/// True when another program holds the file so a rename may succeed later.
pub(super) fn is_in_use(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_a_file_held_by_another_program() {
        share(&mut OpenOptions::new());
        assert!(is_in_use(&io::Error::from_raw_os_error(32)));
        assert!(!is_in_use(&io::Error::from_raw_os_error(2)));
    }
}
