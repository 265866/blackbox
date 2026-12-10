use std::io;

use crate::ring::block::Block;

/// Storage the ring lives on, addressed in whole [`Block`]s: a preallocated file opened
/// unbuffered and write-through on Windows, or memory in tests.
pub trait BlockDevice {
    /// The number of blocks it holds. It never grows.
    fn len_blocks(&self) -> u64;

    /// Reads `blocks.len()` blocks starting at block `first`.
    ///
    /// # Errors
    ///
    /// Returns the I/O error, or one of kind `InvalidInput` for a range past the end.
    fn read(&mut self, first: u64, blocks: &mut [Block]) -> io::Result<()>;

    /// Writes `blocks` starting at block `first`, and returns once they are durable.
    ///
    /// # Errors
    ///
    /// Returns the I/O error, or one of kind `InvalidInput` for a range past the end.
    fn write(&mut self, first: u64, blocks: &[Block]) -> io::Result<()>;
}

impl<T: BlockDevice + ?Sized> BlockDevice for &mut T {
    fn len_blocks(&self) -> u64 {
        (**self).len_blocks()
    }

    fn read(&mut self, first: u64, blocks: &mut [Block]) -> io::Result<()> {
        (**self).read(first, blocks)
    }

    fn write(&mut self, first: u64, blocks: &[Block]) -> io::Result<()> {
        (**self).write(first, blocks)
    }
}
