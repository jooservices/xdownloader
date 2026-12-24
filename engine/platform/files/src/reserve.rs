//! How much space a download needs and when it must stop.

/// Free space that always stays on the disk: 200 MiB.
pub const RESERVE: u64 = 200 * 1024 * 1024;

/// Size of the data that is written between two reads of the free space: 64 MiB.
pub const BLOCK: u64 = 64 * 1024 * 1024;

/// Bytes that are missing before `left_to_load` fits and `reserve` stays free; `None` when it fits.
pub fn missing_space(left_to_load: u64, free: u64, reserve: u64) -> Option<u64> {
    let needed = left_to_load.saturating_add(reserve);
    needed.checked_sub(free).filter(|missing| *missing > 0)
}

/// True when a write of `len` bytes at `offset` starts or crosses a block of 64 MiB.
pub fn starts_block(offset: u64, len: u64) -> bool {
    offset.is_multiple_of(BLOCK) || offset % BLOCK + len > BLOCK
}
