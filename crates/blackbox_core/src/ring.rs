//! The disk ring: a preallocated file of 4 KiB blocks that keeps the newest samples through a
//! crash or a power loss.
//!
//! Blocks 0 and 1 hold two copies of the header, blocks 2 to 17 the session's channel catalog,
//! and the rest the data ring. Each data block carries a sequence number and a CRC-32C, so
//! recovery takes the newest whole block and ignores one a power loss tore.

mod block;
mod block_device;
mod byte_cursor;
mod catalog;
mod crc32c;
mod data_block;
mod header;
#[cfg(test)]
pub(crate) mod memory_device;
mod ring_error;
mod ring_layout;
mod ring_snapshot;
mod ring_writer;
mod session_info;

pub use block::{BLOCK_SIZE, Block};
pub use block_device::BlockDevice;
pub(crate) use byte_cursor::{ByteCursor, ByteSink};
pub use catalog::Catalog;
pub(crate) use data_block::{DataBlockBuilder, decode_frame};
pub use ring_error::RingError;
pub use ring_layout::DEFAULT_RING_BLOCKS;
pub use ring_snapshot::RingSnapshot;
pub use ring_writer::{CommitReport, RingWriter};
pub use session_info::{PreviousSession, SessionEnd, SessionInfo};
