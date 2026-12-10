use std::io;

/// Why the ring can't be opened or written.
#[must_use]
#[derive(Debug, thiserror::Error)]
pub enum RingError {
    /// The device failed.
    #[error("{action} failed: {source}")]
    Io {
        /// What the ring was doing, such as `reading the headers`.
        action: &'static str,
        /// The device's error.
        source: io::Error,
    },
    /// The device is too small to hold the headers, the catalog and two data blocks.
    #[error("the ring holds {blocks} blocks, fewer than the 20 it needs")]
    TooSmall {
        /// Its size in blocks.
        blocks: u64,
    },
    /// The device holds data that isn't a ring.
    #[error("the file holds something other than a blackbox ring; move it away or delete it")]
    NotARing,
    /// The device's size differs from the size its header records.
    #[error(
        "the ring's header records {recorded} blocks but the file holds {found}; move it away or delete it"
    )]
    SizeMismatch {
        /// The size the header records.
        recorded: u64,
        /// The device's size.
        found: u64,
    },
    /// The ring was written by a version of blackbox with another format.
    #[error("the ring has format version {version}, which this blackbox can't read")]
    UnsupportedVersion {
        /// The format version in its header.
        version: u32,
    },
    /// A sample has more readings than one block holds.
    #[error("a sample of {readings} readings is larger than a ring block")]
    SampleTooLarge {
        /// The number of readings.
        readings: usize,
    },
    /// The channel catalog is larger than the space for it.
    #[error("the channel catalog takes {bytes} bytes, more than the 64 KiB the ring has for it")]
    CatalogTooLarge {
        /// Its encoded size.
        bytes: usize,
    },
    /// One commit holds more blocks than the ring.
    #[error("one commit of {blocks} blocks is larger than the ring")]
    CommitTooLarge {
        /// The number of blocks.
        blocks: usize,
    },
}
