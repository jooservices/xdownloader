//! What an archive may grow to.
use crate::fault::Fault;

/// The limits of one unpacking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// How many times the packed size may be written.
    pub ratio: u64,
    /// How many entries an archive may have.
    pub entries: u64,
    /// How many bytes may be written.
    pub bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            ratio: 100,
            entries: 100_000,
            bytes: 50_000_000_000,
        }
    }
}

/// What is left of the limits while an archive is unpacked.
pub(crate) struct Budget {
    entries: u64,
    entries_seen: u64,
    bytes: u64,
    bytes_seen: u64,
    which: &'static str,
}

impl Budget {
    /// The limits for an archive of `packed` bytes: the smaller of the ratio and the bytes counts.
    pub(crate) fn new(limits: Limits, packed: u64) -> Self {
        let by_ratio = packed.saturating_mul(limits.ratio);
        let (bytes, which) = if by_ratio <= limits.bytes {
            (by_ratio, "ratio")
        } else {
            (limits.bytes, "bytes")
        };
        Self {
            entries: limits.entries,
            entries_seen: 0,
            bytes,
            bytes_seen: 0,
            which,
        }
    }

    /// Counts one more entry.
    pub(crate) fn entry(&mut self) -> Result<(), Fault> {
        self.entries_seen += 1;
        if self.entries_seen > self.entries {
            return Err(Fault::TooLarge("entries"));
        }
        Ok(())
    }

    /// Counts `count` more bytes.
    pub(crate) fn bytes(&mut self, count: u64) -> Result<(), Fault> {
        self.bytes_seen = self.bytes_seen.saturating_add(count);
        if self.bytes_seen > self.bytes {
            return Err(Fault::TooLarge(self.which));
        }
        Ok(())
    }
}
