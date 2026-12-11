/// Reads little-endian fields from a byte slice in order. Every read past the end returns
/// `None`, so a decoder can't index out of bounds on a damaged block.
#[derive(Debug)]
pub(crate) struct ByteCursor<'bytes> {
    bytes: &'bytes [u8],
    position: usize,
}

impl<'bytes> ByteCursor<'bytes> {
    /// A cursor at the start of `bytes`.
    pub(crate) fn new(bytes: &'bytes [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    /// The number of bytes read so far.
    pub(crate) fn position(&self) -> usize {
        self.position
    }

    /// The next `len` bytes.
    pub(crate) fn take(&mut self, len: usize) -> Option<&'bytes [u8]> {
        let end = self.position.checked_add(len)?;
        let slice = self.bytes.get(self.position..end)?;
        self.position = end;
        Some(slice)
    }

    /// The next `N` bytes as an array.
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    /// The next byte.
    pub(crate) fn u8(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }

    /// The next `u16`.
    pub(crate) fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.array()?))
    }

    /// The next `u32`.
    pub(crate) fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.array()?))
    }

    /// The next `u64`.
    pub(crate) fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.array()?))
    }

    /// The next `i64`.
    pub(crate) fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.array()?))
    }

    /// The next `f32`.
    pub(crate) fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.array()?))
    }

    /// A string of at most 255 bytes, written after its length byte.
    pub(crate) fn short_string(&mut self) -> Option<String> {
        let len = usize::from(self.u8()?);
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }

    /// A string of at most 65535 bytes, written after its two-byte length.
    pub(crate) fn long_string(&mut self) -> Option<String> {
        let len = usize::from(self.u16()?);
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }
}

/// Appends little-endian fields to a buffer.
#[derive(Debug, Default)]
pub(crate) struct ByteSink {
    bytes: Vec<u8>,
}

impl ByteSink {
    /// The bytes written so far.
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Appends `bytes` as they are.
    pub(crate) fn raw(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// Appends a byte.
    pub(crate) fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    /// Appends a `u16`.
    pub(crate) fn u16(&mut self, value: u16) {
        self.raw(&value.to_le_bytes());
    }

    /// Appends a `u32`.
    pub(crate) fn u32(&mut self, value: u32) {
        self.raw(&value.to_le_bytes());
    }

    /// Appends a `u64`.
    pub(crate) fn u64(&mut self, value: u64) {
        self.raw(&value.to_le_bytes());
    }

    /// Appends an `i64`.
    pub(crate) fn i64(&mut self, value: i64) {
        self.raw(&value.to_le_bytes());
    }

    /// Appends `text` after its length byte, cut at a character boundary to 255 bytes.
    pub(crate) fn short_string(&mut self, text: &str) {
        let text = truncated(text, usize::from(u8::MAX));
        self.u8(u8::try_from(text.len()).unwrap_or(u8::MAX));
        self.raw(text.as_bytes());
    }

    /// Appends `text` after its two-byte length, cut at a character boundary to 65535 bytes.
    pub(crate) fn long_string(&mut self, text: &str) {
        let text = truncated(text, usize::from(u16::MAX));
        self.u16(u16::try_from(text.len()).unwrap_or(u16::MAX));
        self.raw(text.as_bytes());
    }
}

/// `text` cut to at most `max` bytes at a character boundary.
fn truncated(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::{ByteCursor, ByteSink};

    #[test]
    fn fields_read_back_in_order() {
        let mut sink = ByteSink::default();
        sink.u8(7);
        sink.u16(0x1234);
        sink.u32(0xdead_beef);
        sink.u64(u64::MAX - 1);
        sink.i64(-42);
        sink.raw(&1.5_f32.to_le_bytes());
        sink.short_string("cpu.package.power");
        sink.long_string("a reason");
        let bytes = sink.into_bytes();
        let mut cursor = ByteCursor::new(&bytes);
        assert_eq!(cursor.u8(), Some(7), "u8");
        assert_eq!(cursor.u16(), Some(0x1234), "u16");
        assert_eq!(cursor.u32(), Some(0xdead_beef), "u32");
        assert_eq!(cursor.u64(), Some(u64::MAX - 1), "u64");
        assert_eq!(cursor.i64(), Some(-42), "i64");
        assert_eq!(cursor.f32(), Some(1.5), "f32");
        assert_eq!(
            cursor.short_string().as_deref(),
            Some("cpu.package.power"),
            "short"
        );
        assert_eq!(cursor.long_string().as_deref(), Some("a reason"), "long");
        assert_eq!(cursor.position(), bytes.len(), "everything read");
        assert_eq!(cursor.u8(), None, "nothing past the end");
    }

    #[test]
    fn a_long_string_is_cut_at_a_character_boundary() {
        let mut sink = ByteSink::default();
        let text = "é".repeat(200);
        sink.short_string(&text);
        let bytes = sink.into_bytes();
        let read = ByteCursor::new(&bytes).short_string().expect("valid UTF-8");
        assert_eq!(read.len(), 254, "127 two-byte characters fit in 255 bytes");
    }

    #[test]
    fn a_length_past_the_end_reads_nothing() {
        let bytes = [10, b'a', b'b'];
        assert_eq!(
            ByteCursor::new(&bytes).short_string(),
            None,
            "length 10, 2 bytes"
        );
    }
}
