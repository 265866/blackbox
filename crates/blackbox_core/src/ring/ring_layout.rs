use crate::ring::ring_error::RingError;

/// The number of header copies at the start of the ring. Each update writes the copy the last
/// update didn't, so a torn header write always leaves the other copy whole.
pub(crate) const HEADER_COPIES: u64 = 2;

/// The blocks after the headers that hold the session's channel catalog, 64 KiB.
pub(crate) const CATALOG_BLOCKS: u64 = 16;

/// The first block of the data ring.
pub(crate) const DATA_START: u64 = HEADER_COPIES + CATALOG_BLOCKS;

/// The ring's size in blocks when nothing else is asked for: 32 MiB. Each 250 ms commit writes
/// one 4 KiB block while a sample fits in a third of one, which holds about 34 minutes.
pub const DEFAULT_RING_BLOCKS: u64 = 8192;

/// Where each part of a ring of a given size sits, in blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RingLayout {
    total: u64,
}

impl RingLayout {
    /// The layout of a ring `total` blocks long.
    pub(crate) fn try_new(total: u64) -> Result<Self, RingError> {
        if total < DATA_START + 2 {
            return Err(RingError::TooSmall { blocks: total });
        }
        Ok(Self { total })
    }

    /// The ring's size in blocks.
    pub(crate) fn total(self) -> u64 {
        self.total
    }

    /// The number of data blocks.
    pub(crate) fn data_slots(self) -> u64 {
        self.total - DATA_START
    }

    /// The block that data slot `slot` lives in.
    pub(crate) fn data_block(slot: u64) -> u64 {
        DATA_START + slot
    }
}
