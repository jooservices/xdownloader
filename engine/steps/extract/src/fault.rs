//! Why one try to unpack did not work.

/// What went wrong inside one try. The step turns it into a code.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// The archive needs a password, or the one tried was not right.
    Password,
    /// The data does not fit: damaged, or a password that was not right.
    Data,
    /// The archive is damaged.
    Damaged,
    /// A limit was passed: `ratio`, `entries` or `bytes`.
    TooLarge(&'static str),
    /// The engine asked to stop.
    Stopped,
    /// The disk refused.
    Disk,
    /// unrar took too long: the limit in seconds.
    TimedOut(u64),
    /// unrar did not start or ended with this code, `-1` when there is none.
    Failed(i32),
}
