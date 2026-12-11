use crate::channel::ChannelId;
use crate::mono_nanos::MonoNanos;
use crate::ring::block::{BLOCK_SIZE, Block};
use crate::ring::byte_cursor::ByteCursor;
use crate::ring::crc32c;
use crate::sample::{Sample, SampleFrame, SampleReading};
use crate::utc_micros::UtcMicros;

const MAGIC: &[u8; 4] = b"BBD1";

/// The bytes before a data block's frames: magic, CRC-32C, block sequence number, session,
/// frame count and payload length.
const HEADER_LEN: usize = 24;

/// The bytes a block has for frames.
const PAYLOAD_CAPACITY: usize = BLOCK_SIZE - HEADER_LEN;

/// The bytes of a frame before its readings: sequence number, monotonic time, wall-clock time
/// and reading count.
const FRAME_HEADER_LEN: usize = 26;

/// The bytes of one reading: channel id, value and age.
const READING_LEN: usize = 12;

/// One data block of the ring: the frames of one commit, or of part of a large one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DataBlock {
    /// The block's sequence number, one more than the block written before it.
    pub(crate) seq: u64,
    /// The session that wrote it.
    pub(crate) session: u32,
    /// Its frames, in sequence order.
    pub(crate) frames: Vec<SampleFrame>,
}

impl DataBlock {
    /// The sequence number of `block` if it is a whole data block, checked by its CRC, without
    /// decoding its frames.
    pub(crate) fn valid_seq(block: &Block) -> Option<u64> {
        if &block.0[..MAGIC.len()] != MAGIC {
            return None;
        }
        let mut cursor = ByteCursor::new(&block.0[4..]);
        let stored = cursor.u32()?;
        if stored != block_crc(block) {
            return None;
        }
        cursor.u64()
    }

    /// The data block in `block`, or `None` when it isn't a whole one, as after a torn write.
    pub(crate) fn decode(block: &Block) -> Option<Self> {
        let seq = Self::valid_seq(block)?;
        let mut cursor = ByteCursor::new(&block.0[16..HEADER_LEN]);
        let session = cursor.u32()?;
        let frame_count = cursor.u16()?;
        let payload_len = usize::from(cursor.u16()?);
        let payload = block
            .0
            .get(HEADER_LEN..HEADER_LEN.checked_add(payload_len)?)?;
        let mut cursor = ByteCursor::new(payload);
        let mut frames = Vec::with_capacity(usize::from(frame_count));
        for _ in 0..frame_count {
            frames.push(decode_frame(&mut cursor, session)?);
        }
        (cursor.position() == payload.len()).then_some(Self {
            seq,
            session,
            frames,
        })
    }
}

/// Packs frames into one data block.
#[derive(Debug)]
pub(crate) struct DataBlockBuilder {
    block: Block,
    used: usize,
    frames: u16,
}

impl DataBlockBuilder {
    /// An empty data block numbered `seq`, written by `session`.
    pub(crate) fn new(seq: u64, session: u32) -> Self {
        let mut block = Block::ZERO;
        block.0[..4].copy_from_slice(MAGIC);
        block.0[8..16].copy_from_slice(&seq.to_le_bytes());
        block.0[16..20].copy_from_slice(&session.to_le_bytes());
        Self {
            block,
            used: 0,
            frames: 0,
        }
    }

    /// Whether the block holds no frame yet.
    pub(crate) fn is_empty(&self) -> bool {
        self.frames == 0
    }

    /// Whether a sample of `readings` readings could ever fit in a block.
    pub(crate) fn fits_alone(readings: usize) -> bool {
        frame_len(readings).is_some_and(|len| len <= PAYLOAD_CAPACITY)
    }

    /// Appends `sample` as frame `seq`, or returns `false` when it doesn't fit.
    pub(crate) fn push(&mut self, seq: u64, sample: &Sample) -> bool {
        let Some(len) = frame_len(sample.readings.len()) else {
            return false;
        };
        let Ok(count) = u16::try_from(sample.readings.len()) else {
            return false;
        };
        if self.used + len > PAYLOAD_CAPACITY || self.frames == u16::MAX {
            return false;
        }
        let start = HEADER_LEN + self.used;
        let out = &mut self.block.0[start..start + len];
        out[0..8].copy_from_slice(&seq.to_le_bytes());
        out[8..16].copy_from_slice(&sample.mono.nanos().to_le_bytes());
        out[16..24].copy_from_slice(&sample.utc.micros().to_le_bytes());
        out[24..26].copy_from_slice(&count.to_le_bytes());
        let (slots, _) = out[FRAME_HEADER_LEN..].as_chunks_mut::<READING_LEN>();
        for (reading, bytes) in sample.readings.iter().zip(slots) {
            bytes[0..4].copy_from_slice(&reading.channel.raw().to_le_bytes());
            bytes[4..8].copy_from_slice(&reading.value.to_le_bytes());
            bytes[8..12].copy_from_slice(&reading.age_ms.to_le_bytes());
        }
        self.used += len;
        self.frames += 1;
        true
    }

    /// The finished block, with its frame count, payload length and CRC filled in.
    pub(crate) fn finish(mut self) -> Block {
        self.block.0[20..22].copy_from_slice(&self.frames.to_le_bytes());
        let used = u16::try_from(self.used).unwrap_or(u16::MAX);
        self.block.0[22..24].copy_from_slice(&used.to_le_bytes());
        let crc = block_crc(&self.block);
        self.block.0[4..8].copy_from_slice(&crc.to_le_bytes());
        self.block
    }
}

/// The encoded length of a frame of `readings` readings.
fn frame_len(readings: usize) -> Option<usize> {
    readings
        .checked_mul(READING_LEN)?
        .checked_add(FRAME_HEADER_LEN)
}

/// The CRC-32C of a data block with its CRC field taken as zero.
fn block_crc(block: &Block) -> u32 {
    let mut copy = block.0;
    copy[4..8].fill(0);
    crc32c::crc32c(&copy)
}

/// The next frame of `cursor`, written by `session`.
pub(crate) fn decode_frame(cursor: &mut ByteCursor<'_>, session: u32) -> Option<SampleFrame> {
    let seq = cursor.u64()?;
    let mono = MonoNanos::from_nanos(cursor.u64()?);
    let utc = UtcMicros::from_micros(cursor.i64()?);
    let count = cursor.u16()?;
    let mut readings = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        readings.push(SampleReading {
            channel: ChannelId::from_raw(cursor.u32()?),
            value: cursor.f32()?,
            age_ms: cursor.u32()?,
        });
    }
    Some(SampleFrame {
        seq,
        session,
        sample: Sample {
            mono,
            utc,
            readings,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{DataBlock, DataBlockBuilder};
    use crate::channel::ChannelId;
    use crate::mono_nanos::MonoNanos;
    use crate::sample::{Sample, SampleFrame, SampleReading};
    use crate::utc_micros::UtcMicros;

    fn sample(readings: usize) -> Sample {
        Sample {
            mono: MonoNanos::from_nanos(100_000_000),
            utc: UtcMicros::from_micros(1_700_000_000_000_000),
            readings: (0..readings)
                .map(|index| SampleReading {
                    channel: ChannelId::from_raw(u32::try_from(index).expect("small")),
                    value: 1.25,
                    age_ms: 250,
                })
                .collect(),
        }
    }

    #[test]
    fn frames_round_trip_through_a_block() {
        let mut builder = DataBlockBuilder::new(77, 3);
        assert!(builder.push(10, &sample(5)), "the first frame fits");
        assert!(builder.push(11, &sample(0)), "an empty frame fits");
        let block = builder.finish();
        assert_eq!(DataBlock::valid_seq(&block), Some(77), "valid");
        let decoded = DataBlock::decode(&block).expect("a whole block");
        assert_eq!(decoded.seq, 77, "block seq");
        assert_eq!(decoded.session, 3, "session");
        assert_eq!(
            decoded.frames,
            [
                SampleFrame {
                    seq: 10,
                    session: 3,
                    sample: sample(5)
                },
                SampleFrame {
                    seq: 11,
                    session: 3,
                    sample: sample(0)
                },
            ],
            "both frames"
        );
    }

    #[test]
    fn a_full_block_refuses_the_next_frame() {
        let mut builder = DataBlockBuilder::new(1, 1);
        let mut pushed = 0;
        while builder.push(pushed, &sample(100)) {
            pushed += 1;
        }
        assert_eq!(pushed, 3, "three frames of 1226 bytes fit in 4072");
        assert!(!DataBlockBuilder::fits_alone(400), "400 readings never fit");
        assert!(DataBlockBuilder::fits_alone(337), "337 readings fit alone");
    }

    #[test]
    fn a_torn_block_is_rejected() {
        let mut builder = DataBlockBuilder::new(5, 1);
        assert!(builder.push(1, &sample(20)), "fits");
        let mut block = builder.finish();
        block.0[100] ^= 0xff;
        assert_eq!(DataBlock::valid_seq(&block), None, "the CRC fails");
        assert_eq!(DataBlock::decode(&block), None, "nothing decodes");
    }
}
