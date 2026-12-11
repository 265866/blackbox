use crate::decode::cper_error::CperError;
use crate::decode::guid::Guid;

/// Reads little-endian fields at fixed offsets of one part of a CPER record, such as its
/// header or one section. The caller checks the part's length once against the layout's size,
/// so a field read can't fail afterwards; each read still returns a [`CperError`] rather than
/// panicking if a layout and its size disagree.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FixedLayout<'bytes> {
    bytes: &'bytes [u8],
    part: &'static str,
}

impl<'bytes> FixedLayout<'bytes> {
    /// The layout over `bytes`, which must hold at least `size` bytes.
    pub(crate) fn try_new(
        bytes: &'bytes [u8],
        size: usize,
        part: &'static str,
    ) -> Result<Self, CperError> {
        if bytes.len() < size {
            return Err(CperError::Truncated {
                part,
                needed: size,
                len: bytes.len(),
            });
        }
        Ok(Self { bytes, part })
    }

    /// The `N` bytes at `offset`.
    pub(crate) fn array<const N: usize>(&self, offset: usize) -> Result<[u8; N], CperError> {
        offset
            .checked_add(N)
            .and_then(|end| self.bytes.get(offset..end))
            .and_then(|slice| slice.try_into().ok())
            .ok_or(CperError::Truncated {
                part: self.part,
                needed: offset.saturating_add(N),
                len: self.bytes.len(),
            })
    }

    /// The byte at `offset`.
    pub(crate) fn u8(&self, offset: usize) -> Result<u8, CperError> {
        Ok(self.array::<1>(offset)?[0])
    }

    /// The `u16` at `offset`.
    pub(crate) fn u16(&self, offset: usize) -> Result<u16, CperError> {
        Ok(u16::from_le_bytes(self.array(offset)?))
    }

    /// The `u32` at `offset`.
    pub(crate) fn u32(&self, offset: usize) -> Result<u32, CperError> {
        Ok(u32::from_le_bytes(self.array(offset)?))
    }

    /// The `u64` at `offset`.
    pub(crate) fn u64(&self, offset: usize) -> Result<u64, CperError> {
        Ok(u64::from_le_bytes(self.array(offset)?))
    }

    /// The GUID at `offset`.
    pub(crate) fn guid(&self, offset: usize) -> Result<Guid, CperError> {
        Ok(Guid::from_bytes(self.array(offset)?))
    }

    /// The ASCII text in the `len` bytes at `offset`, up to its first NUL, with any byte
    /// outside printable ASCII shown as `?`.
    pub(crate) fn ascii(&self, offset: usize, len: usize) -> Result<String, CperError> {
        let bytes = offset
            .checked_add(len)
            .and_then(|end| self.bytes.get(offset..end))
            .ok_or(CperError::Truncated {
                part: self.part,
                needed: offset.saturating_add(len),
                len: self.bytes.len(),
            })?;
        Ok(bytes
            .iter()
            .take_while(|&&byte| byte != 0)
            .map(|&byte| {
                if byte.is_ascii_graphic() || byte == b' ' {
                    char::from(byte)
                } else {
                    '?'
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::FixedLayout;
    use crate::decode::cper_error::CperError;

    #[test]
    fn fields_read_at_their_offsets() {
        let bytes = [1, 2, 3, 4, 5, 6, 7, 8, b'A', b'B', 0, b'C'];
        let layout = FixedLayout::try_new(&bytes, 12, "test").expect("long enough");
        assert_eq!(layout.u8(0), Ok(1), "u8");
        assert_eq!(layout.u16(0), Ok(0x0201), "u16");
        assert_eq!(layout.u32(0), Ok(0x0403_0201), "u32");
        assert_eq!(layout.u64(0), Ok(0x0807_0605_0403_0201), "u64");
        assert_eq!(layout.ascii(8, 4).as_deref(), Ok("AB"), "up to the NUL");
    }

    #[test]
    fn a_read_past_the_end_is_an_error() {
        let bytes = [0; 4];
        assert_eq!(
            FixedLayout::try_new(&bytes, 8, "header").map(|_| ()),
            Err(CperError::Truncated {
                part: "header",
                needed: 8,
                len: 4
            }),
            "shorter than the layout"
        );
        let layout = FixedLayout::try_new(&bytes, 4, "header").expect("long enough");
        assert!(layout.u64(0).is_err(), "a field the size check missed");
        assert!(layout.u32(usize::MAX).is_err(), "an offset that overflows");
        assert!(layout.ascii(2, 4).is_err(), "text past the end");
    }
}
