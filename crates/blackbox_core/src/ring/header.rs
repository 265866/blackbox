use crate::ring::block::{BLOCK_SIZE, Block};
use crate::ring::byte_cursor::{ByteCursor, ByteSink};
use crate::ring::crc32c;
use crate::ring::session_info::{PreviousSession, SessionEnd, SessionInfo};
use crate::utc_micros::UtcMicros;

const MAGIC: &[u8; 8] = b"BLKBOXH1";

/// The ring format this version writes and reads.
pub(crate) const FORMAT_VERSION: u32 = 1;

/// Where a header block's CRC-32C sits: its last four bytes, over every byte before them.
const CRC_OFFSET: usize = BLOCK_SIZE - 4;

/// The ring's header, kept in two copies at blocks 0 and 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    /// The ring's size in blocks, which must match the device.
    pub(crate) total_blocks: u64,
    /// Counts header writes. The copy with the higher one is current.
    pub(crate) generation: u64,
    /// The length of the encoded catalog in bytes.
    pub(crate) catalog_len: u32,
    /// The CRC-32C of the encoded catalog.
    pub(crate) catalog_crc: u32,
    /// The current or last session.
    pub(crate) session: SessionInfo,
}

/// What a header block holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderRead {
    /// A whole header of this format.
    Valid(Header),
    /// Only zeros: never written.
    Blank,
    /// This format's magic with a bad checksum or fields: a write torn by a crash.
    Torn,
    /// A whole header of another format version.
    OtherVersion(u32),
    /// Something that isn't a ring header at all.
    Foreign,
}

impl Header {
    /// The block holding this header.
    pub(crate) fn encode(&self) -> Block {
        let mut sink = ByteSink::default();
        sink.raw(MAGIC);
        sink.u32(FORMAT_VERSION);
        sink.u32(u32::try_from(BLOCK_SIZE).unwrap_or(u32::MAX));
        sink.u64(self.total_blocks);
        sink.u64(self.generation);
        sink.u32(self.catalog_len);
        sink.u32(self.catalog_crc);
        sink.u32(self.session.session);
        sink.i64(self.session.started.micros());
        if let Some(at) = self.session.clean_stop {
            sink.u8(1);
            sink.i64(at.micros());
        } else {
            sink.u8(0);
            sink.i64(0);
        }
        let (kind, previous_session, time) = match self.session.previous {
            None => (0, 0, 0),
            Some(PreviousSession {
                session,
                end: SessionEnd::Clean { at },
            }) => (1, session, at.micros()),
            Some(PreviousSession {
                session,
                end:
                    SessionEnd::Unclean {
                        last_alive: Some(at),
                    },
            }) => (2, session, at.micros()),
            Some(PreviousSession {
                session,
                end: SessionEnd::Unclean { last_alive: None },
            }) => (3, session, 0),
        };
        sink.u8(kind);
        sink.u32(previous_session);
        sink.i64(time);
        let bytes = sink.into_bytes();
        let mut block = Block::ZERO;
        block.0[..bytes.len()].copy_from_slice(&bytes);
        let crc = crc32c::crc32c(&block.0[..CRC_OFFSET]);
        block.0[CRC_OFFSET..].copy_from_slice(&crc.to_le_bytes());
        block
    }

    /// What `block` holds.
    pub(crate) fn decode(block: &Block) -> HeaderRead {
        if block.is_zero() {
            return HeaderRead::Blank;
        }
        if &block.0[..MAGIC.len()] != MAGIC {
            return HeaderRead::Foreign;
        }
        let stored = u32::from_le_bytes([
            block.0[CRC_OFFSET],
            block.0[CRC_OFFSET + 1],
            block.0[CRC_OFFSET + 2],
            block.0[CRC_OFFSET + 3],
        ]);
        if stored != crc32c::crc32c(&block.0[..CRC_OFFSET]) {
            return HeaderRead::Torn;
        }
        let mut cursor = ByteCursor::new(&block.0[MAGIC.len()..CRC_OFFSET]);
        match cursor.u32() {
            Some(FORMAT_VERSION) => {}
            Some(version) => return HeaderRead::OtherVersion(version),
            None => return HeaderRead::Torn,
        }
        Self::decode_fields(&mut cursor).map_or(HeaderRead::Torn, HeaderRead::Valid)
    }

    /// The fields after the format version.
    fn decode_fields(cursor: &mut ByteCursor<'_>) -> Option<Self> {
        let block_size = cursor.u32()?;
        if usize::try_from(block_size).ok()? != BLOCK_SIZE {
            return None;
        }
        let total_blocks = cursor.u64()?;
        let generation = cursor.u64()?;
        let catalog_len = cursor.u32()?;
        let catalog_crc = cursor.u32()?;
        let session = cursor.u32()?;
        let started = UtcMicros::from_micros(cursor.i64()?);
        let stopped = cursor.u8()?;
        let stopped_at = UtcMicros::from_micros(cursor.i64()?);
        let clean_stop = match stopped {
            0 => None,
            1 => Some(stopped_at),
            _ => return None,
        };
        let kind = cursor.u8()?;
        let previous_session = cursor.u32()?;
        let time = UtcMicros::from_micros(cursor.i64()?);
        let end = match kind {
            0 => None,
            1 => Some(SessionEnd::Clean { at: time }),
            2 => Some(SessionEnd::Unclean {
                last_alive: Some(time),
            }),
            3 => Some(SessionEnd::Unclean { last_alive: None }),
            _ => return None,
        };
        let previous = end.map(|end| PreviousSession {
            session: previous_session,
            end,
        });
        Some(Self {
            total_blocks,
            generation,
            catalog_len,
            catalog_crc,
            session: SessionInfo {
                session,
                started,
                clean_stop,
                previous,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Header, HeaderRead};
    use crate::ring::block::Block;
    use crate::ring::session_info::{PreviousSession, SessionEnd, SessionInfo};
    use crate::utc_micros::UtcMicros;

    fn header(previous: Option<PreviousSession>, clean_stop: Option<UtcMicros>) -> Header {
        Header {
            total_blocks: 64,
            generation: 9,
            catalog_len: 300,
            catalog_crc: 0x1234_5678,
            session: SessionInfo {
                session: 4,
                started: UtcMicros::from_micros(1_000_000),
                clean_stop,
                previous,
            },
        }
    }

    #[test]
    fn every_session_end_round_trips() {
        let ends = [
            None,
            Some(SessionEnd::Clean {
                at: UtcMicros::from_micros(5),
            }),
            Some(SessionEnd::Unclean {
                last_alive: Some(UtcMicros::from_micros(6)),
            }),
            Some(SessionEnd::Unclean { last_alive: None }),
        ];
        for end in ends {
            let previous = end.map(|end| PreviousSession { session: 3, end });
            for clean_stop in [None, Some(UtcMicros::from_micros(2_000_000))] {
                let header = header(previous, clean_stop);
                assert_eq!(
                    Header::decode(&header.encode()),
                    HeaderRead::Valid(header),
                    "{previous:?} {clean_stop:?}"
                );
            }
        }
    }

    #[test]
    fn a_changed_byte_reads_as_torn() {
        let mut block = header(None, None).encode();
        block.0[40] ^= 0x01;
        assert_eq!(
            Header::decode(&block),
            HeaderRead::Torn,
            "checksum mismatch"
        );
    }

    #[test]
    fn zeros_are_blank_and_other_bytes_foreign() {
        assert_eq!(Header::decode(&Block::ZERO), HeaderRead::Blank, "zeros");
        let mut block = Block::ZERO;
        block.0[0] = b'M';
        block.0[1] = b'Z';
        assert_eq!(Header::decode(&block), HeaderRead::Foreign, "an executable");
    }
}
