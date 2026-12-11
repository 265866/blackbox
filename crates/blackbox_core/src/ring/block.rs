use std::fmt::{self, Debug, Formatter};

/// The size of every read and write of the ring, and its alignment in memory. Unbuffered
/// Windows I/O needs both to be a multiple of the volume's sector size, and 4096 is a multiple of
/// every sector size in use.
pub const BLOCK_SIZE: usize = 4096;

/// One block of the ring, aligned in memory so it can go straight to an unbuffered write.
#[derive(Clone, PartialEq, Eq)]
#[repr(C, align(4096))]
pub struct Block(pub [u8; BLOCK_SIZE]);

impl Block {
    /// A block of zeros.
    pub const ZERO: Self = Self([0; BLOCK_SIZE]);

    /// Whether every byte is zero, as in a block never written.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.0.iter().all(|&byte| byte == 0)
    }
}

impl Debug for Block {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Block")
            .field("zero", &self.is_zero())
            .finish_non_exhaustive()
    }
}
