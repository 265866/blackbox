use std::io;
use std::ops::Range;

use crate::ring::block::Block;
use crate::ring::block_device::BlockDevice;

/// A ring device in memory, for tests, that can fail its reads and writes on request.
#[derive(Debug)]
pub(crate) struct MemoryDevice {
    pub(crate) blocks: Vec<Block>,
    pub(crate) blocks_read: usize,
    pub(crate) fail_read_at: Option<u64>,
    pub(crate) fail_writes: bool,
    pub(crate) writes: Vec<WriteCall>,
}

/// One call to [`MemoryDevice::write`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WriteCall {
    pub(crate) first: u64,
    pub(crate) len: usize,
}

impl MemoryDevice {
    /// A device of `len` zero blocks.
    pub(crate) fn new(len: usize) -> Self {
        Self {
            blocks: vec![Block::ZERO; len],
            blocks_read: 0,
            fail_read_at: None,
            fail_writes: false,
            writes: Vec::new(),
        }
    }

    fn range(&self, first: u64, len: usize) -> io::Result<Range<usize>> {
        let start = usize::try_from(first).map_err(|_| io::ErrorKind::InvalidInput)?;
        let end = start
            .checked_add(len)
            .filter(|&end| end <= self.blocks.len())
            .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(start..end)
    }
}

impl BlockDevice for MemoryDevice {
    fn len_blocks(&self) -> u64 {
        self.blocks.len() as u64
    }

    fn read(&mut self, first: u64, blocks: &mut [Block]) -> io::Result<()> {
        if self.fail_read_at == Some(first) {
            return Err(io::Error::other("the test device refuses this read"));
        }
        let range = self.range(first, blocks.len())?;
        self.blocks_read += blocks.len();
        blocks.clone_from_slice(&self.blocks[range]);
        Ok(())
    }

    fn write(&mut self, first: u64, blocks: &[Block]) -> io::Result<()> {
        if self.fail_writes {
            return Err(io::Error::other("the test device refuses writes"));
        }
        let range = self.range(first, blocks.len())?;
        self.blocks[range].clone_from_slice(blocks);
        self.writes.push(WriteCall {
            first,
            len: blocks.len(),
        });
        Ok(())
    }
}
