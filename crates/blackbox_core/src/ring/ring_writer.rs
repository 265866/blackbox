use crate::ring::block::{BLOCK_SIZE, Block};
use crate::ring::block_device::BlockDevice;
use crate::ring::catalog::Catalog;
use crate::ring::crc32c;
use crate::ring::data_block::DataBlockBuilder;
use crate::ring::header::Header;
use crate::ring::ring_error::RingError;
use crate::ring::ring_layout::{CATALOG_BLOCKS, HEADER_COPIES, RingLayout};
use crate::ring::ring_snapshot::{self, RingSnapshot};
use crate::ring::session_info::{PreviousSession, SessionEnd, SessionInfo};
use crate::sample::Sample;
use crate::utc_micros::UtcMicros;

/// Writes a session's samples into the ring.
///
/// [`RingWriter::open`] recovers the ring's state, records how the last session ended and
/// starts a new one. Each [`RingWriter::commit`] writes its samples into new blocks after the
/// newest, never over a block that holds the newest data, so a commit torn by a power loss
/// costs at most that commit. [`RingWriter::finish`] writes the clean-shutdown marker and
/// consumes the writer, so nothing can be committed after it.
#[derive(Debug)]
pub struct RingWriter<D: BlockDevice> {
    device: D,
    layout: RingLayout,
    header: Header,
    next_slot: u64,
    next_block_seq: u64,
    next_frame_seq: u64,
}

/// What one commit wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitReport {
    /// The number of blocks written.
    pub blocks: usize,
    /// The number of frames written.
    pub frames: usize,
}

impl<D: BlockDevice> RingWriter<D> {
    /// Opens the ring on `device`, which may be all zeros for a new ring, and starts a session
    /// at `now` recording `catalog`.
    ///
    /// # Errors
    ///
    /// Returns an error when the device fails, the catalog doesn't fit, or the device holds
    /// something [`RingSnapshot::read`] refuses.
    pub fn open(mut device: D, catalog: &Catalog, now: UtcMicros) -> Result<Self, RingError> {
        let snapshot = RingSnapshot::read(&mut device)?;
        let layout = RingLayout::try_new(device.len_blocks())?;
        let newest = snapshot.newest_block();
        let previous = snapshot.header().map(|header| {
            let session = header.session;
            let end = match session.clean_stop {
                Some(at) => SessionEnd::Clean { at },
                None => SessionEnd::Unclean {
                    last_alive: newest
                        .as_ref()
                        .filter(|block| block.session == session.session)
                        .and_then(|block| block.frames.last())
                        .map(|frame| frame.sample.utc),
                },
            };
            PreviousSession {
                session: session.session,
                end,
            }
        });
        let catalog_bytes = catalog.encode();
        let capacity = usize::try_from(CATALOG_BLOCKS).unwrap_or(0) * BLOCK_SIZE;
        if catalog_bytes.len() > capacity {
            return Err(RingError::CatalogTooLarge {
                bytes: catalog_bytes.len(),
            });
        }
        device
            .write(
                HEADER_COPIES,
                &ring_snapshot::catalog_blocks(&catalog_bytes),
            )
            .map_err(|source| RingError::Io {
                action: "writing the catalog",
                source,
            })?;
        let header = Header {
            total_blocks: layout.total(),
            generation: snapshot.header().map_or(1, |header| header.generation + 1),
            catalog_len: u32::try_from(catalog_bytes.len()).unwrap_or(u32::MAX),
            catalog_crc: crc32c::crc32c(&catalog_bytes),
            session: SessionInfo {
                session: previous.map_or(1, |previous| previous.session.wrapping_add(1)),
                started: now,
                clean_stop: None,
                previous,
            },
        };
        write_header(&mut device, &header)?;
        let newest_ref = snapshot.newest_block_ref();
        Ok(Self {
            device,
            layout,
            header,
            next_slot: newest_ref.map_or(0, |block| (block.slot + 1) % layout.data_slots()),
            next_block_seq: newest_ref.map_or(1, |block| block.seq + 1),
            next_frame_seq: newest
                .and_then(|block| block.frames.last().map(|frame| frame.seq + 1))
                .unwrap_or(1),
        })
    }

    /// The session this writer records.
    #[must_use]
    pub fn session(&self) -> &SessionInfo {
        &self.header.session
    }

    /// Writes `samples` as the next frames and returns once the device reports them durable.
    /// On an error nothing advances, so committing the same samples again writes them in the
    /// same place.
    ///
    /// # Errors
    ///
    /// Returns an error when the device fails, a sample has more readings than a block holds,
    /// or the samples need more blocks than the ring has.
    pub fn commit(&mut self, samples: &[Sample]) -> Result<CommitReport, RingError> {
        let session = self.header.session.session;
        let mut blocks = Vec::new();
        let mut builder = DataBlockBuilder::new(self.next_block_seq, session);
        let mut frame_seq = self.next_frame_seq;
        for sample in samples {
            if !DataBlockBuilder::fits_alone(sample.readings.len()) {
                return Err(RingError::SampleTooLarge {
                    readings: sample.readings.len(),
                });
            }
            if !builder.push(frame_seq, sample) {
                let block_seq = self.next_block_seq + blocks.len() as u64 + 1;
                blocks.push(builder.finish());
                builder = DataBlockBuilder::new(block_seq, session);
                if !builder.push(frame_seq, sample) {
                    return Err(RingError::SampleTooLarge {
                        readings: sample.readings.len(),
                    });
                }
            }
            frame_seq += 1;
        }
        if !builder.is_empty() {
            blocks.push(builder.finish());
        }
        let count = blocks.len() as u64;
        if count > self.layout.data_slots() {
            return Err(RingError::CommitTooLarge {
                blocks: blocks.len(),
            });
        }
        self.write_data(&blocks)?;
        self.next_slot = (self.next_slot + count) % self.layout.data_slots();
        self.next_block_seq += count;
        self.next_frame_seq = frame_seq;
        Ok(CommitReport {
            blocks: blocks.len(),
            frames: samples.len(),
        })
    }

    /// Writes the clean-shutdown marker, stamped `at`, and returns the device.
    ///
    /// # Errors
    ///
    /// Returns an error when the device fails. The ring then reads as stopped uncleanly.
    pub fn finish(mut self, at: UtcMicros) -> Result<D, RingError> {
        self.header.session.clean_stop = Some(at);
        self.header.generation += 1;
        write_header(&mut self.device, &self.header)?;
        Ok(self.device)
    }

    /// Writes `blocks` from the next slot on, in two writes when they wrap past the end.
    fn write_data(&mut self, blocks: &[Block]) -> Result<(), RingError> {
        let to_end = usize::try_from(self.layout.data_slots() - self.next_slot).unwrap_or(0);
        let (before_wrap, after_wrap) = blocks.split_at(blocks.len().min(to_end));
        let io_error = |source| RingError::Io {
            action: "writing data blocks",
            source,
        };
        self.device
            .write(RingLayout::data_block(self.next_slot), before_wrap)
            .map_err(io_error)?;
        if !after_wrap.is_empty() {
            self.device
                .write(RingLayout::data_block(0), after_wrap)
                .map_err(io_error)?;
        }
        Ok(())
    }
}

/// Writes `header` into the copy its generation picks, so the other copy stays whole.
fn write_header<D: BlockDevice>(device: &mut D, header: &Header) -> Result<(), RingError> {
    device
        .write(header.generation % HEADER_COPIES, &[header.encode()])
        .map_err(|source| RingError::Io {
            action: "writing the header",
            source,
        })
}

#[cfg(test)]
mod tests {
    use std::ops::Range;
    use std::time::Duration;

    use super::RingWriter;
    use crate::channel::{Channel, ChannelId, Prominence};
    use crate::mono_nanos::MonoNanos;
    use crate::ring::block::Block;
    use crate::ring::catalog::Catalog;
    use crate::ring::memory_device::{MemoryDevice, WriteCall};
    use crate::ring::ring_error::RingError;
    use crate::ring::ring_layout::DATA_START;
    use crate::ring::ring_snapshot::RingSnapshot;
    use crate::ring::session_info::{PreviousSession, SessionEnd};
    use crate::sample::{Sample, SampleReading};
    use crate::unit::Unit;
    use crate::utc_micros::UtcMicros;

    /// The wall-clock time of the made-up samples' epoch, 2030-01-01.
    const START_MICROS: i64 = 1_893_456_000_000_000;

    fn catalog() -> Catalog {
        Catalog {
            channels: vec![Channel::new(
                "test.power",
                Unit::Watts,
                "test",
                Prominence::Summary,
            )],
            sources: Vec::new(),
        }
    }

    /// A made-up sample taken `index` ticks of 100 ms after the epoch, with `readings` readings
    /// whose value is the index.
    #[expect(
        clippy::cast_precision_loss,
        reason = "test indexes stay far below 2^24, where a float is exact"
    )]
    fn sample(index: u64, readings: usize) -> Sample {
        let channel = ChannelId::of_key("test.power");
        Sample {
            mono: MonoNanos::from_nanos(index * 100_000_000),
            utc: at(index),
            readings: vec![
                SampleReading {
                    channel,
                    value: index as f32,
                    age_ms: 0,
                };
                readings
            ],
        }
    }

    fn at(index: u64) -> UtcMicros {
        UtcMicros::from_micros(START_MICROS + i64::try_from(index).expect("small") * 100_000)
    }

    fn samples(range: Range<u64>) -> Vec<Sample> {
        range.map(|index| sample(index, 1)).collect()
    }

    fn snapshot(device: &mut MemoryDevice) -> RingSnapshot {
        RingSnapshot::read(device).expect("a readable ring")
    }

    fn frame_values(snapshot: &RingSnapshot, window: Duration) -> Vec<f32> {
        snapshot
            .frames_within(window)
            .iter()
            .map(|frame| frame.sample.readings[0].value)
            .collect()
    }

    #[test]
    fn frames_written_by_a_session_read_back_in_order() {
        let mut device = MemoryDevice::new(64);
        let mut writer = RingWriter::open(&mut device, &catalog(), at(0)).expect("open");
        assert_eq!(writer.session().session, 1, "the first session");
        writer.commit(&samples(0..3)).expect("commit");
        writer.commit(&samples(3..5)).expect("commit");
        writer.finish(at(5)).expect("finish");

        let snapshot = snapshot(&mut device);
        let session = snapshot.session().expect("a session");
        assert_eq!(session.clean_stop, Some(at(5)), "the clean-shutdown marker");
        assert_eq!(snapshot.catalog(), Some(&catalog()), "the catalog");
        assert_eq!(snapshot.blocks_in_use(), 2, "one block per commit");
        assert_eq!(
            frame_values(&snapshot, Duration::from_secs(10)),
            [0.0, 1.0, 2.0, 3.0, 4.0],
            "every frame"
        );
        let newest = snapshot.newest_frame().expect("frames");
        assert_eq!(newest.seq, 5, "frames count from 1");
        assert_eq!(
            frame_values(&snapshot, Duration::from_millis(150)),
            [3.0, 4.0],
            "the window holds the frames within 150 ms of the newest"
        );
    }

    #[test]
    fn writes_wrap_around_and_keep_the_newest_blocks() {
        let mut device = MemoryDevice::new(usize::try_from(DATA_START).expect("small") + 4);
        let mut writer = RingWriter::open(&mut device, &catalog(), at(0)).expect("open");
        for index in 0..6 {
            writer.commit(&samples(index..index + 1)).expect("commit");
        }
        writer.finish(at(6)).expect("finish");

        let snapshot = snapshot(&mut device);
        assert_eq!(snapshot.blocks_in_use(), 4, "every slot holds a block");
        assert_eq!(
            frame_values(&snapshot, Duration::from_secs(60)),
            [2.0, 3.0, 4.0, 5.0],
            "the two oldest blocks were overwritten"
        );
        assert_eq!(
            snapshot.oldest_frame().map(|frame| frame.seq),
            Some(3),
            "the oldest frame left"
        );
    }

    #[test]
    fn one_commit_that_wraps_is_written_in_two_parts() {
        let mut device = MemoryDevice::new(usize::try_from(DATA_START).expect("small") + 4);
        let mut writer = RingWriter::open(&mut device, &catalog(), at(0)).expect("open");
        writer.commit(&samples(0..1)).expect("commit");
        writer.commit(&samples(1..2)).expect("commit");
        writer.commit(&samples(2..3)).expect("commit");
        let large: Vec<Sample> = (3..12).map(|index| sample(index, 100)).collect();
        let report = writer.commit(&large).expect("commit");
        assert_eq!(report.blocks, 3, "100 readings fit three to a block");
        writer.finish(at(12)).expect("finish");
        assert_eq!(
            device.writes[device.writes.len() - 3..device.writes.len() - 1],
            [
                WriteCall {
                    first: DATA_START + 3,
                    len: 1
                },
                WriteCall {
                    first: DATA_START,
                    len: 2
                },
            ],
            "the last slot, then from the first"
        );
        let snapshot = snapshot(&mut device);
        assert_eq!(
            snapshot
                .frames_within(Duration::from_secs(60))
                .iter()
                .map(|frame| frame.seq)
                .collect::<Vec<_>>(),
            [3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
            "the third commit and the wrapped one"
        );
    }

    #[test]
    fn a_torn_final_block_leaves_the_frames_before_it() {
        let mut device = MemoryDevice::new(64);
        {
            let mut writer = RingWriter::open(&mut device, &catalog(), at(0)).expect("open");
            writer.commit(&samples(0..3)).expect("commit");
            writer.commit(&samples(3..6)).expect("commit");
        }
        let torn = usize::try_from(DATA_START + 1).expect("small");
        device.blocks[torn].0[64..].fill(0);

        let snapshot = snapshot(&mut device);
        assert_eq!(snapshot.blocks_in_use(), 1, "the torn block fails its CRC");
        assert_eq!(
            snapshot.newest_frame().map(|frame| frame.seq),
            Some(3),
            "the newest whole frame is the first commit's last"
        );
    }

    #[test]
    fn a_flipped_bit_fails_the_crc() {
        let mut device = MemoryDevice::new(64);
        let mut writer = RingWriter::open(&mut device, &catalog(), at(0)).expect("open");
        writer.commit(&samples(0..2)).expect("commit");
        writer.commit(&samples(2..4)).expect("commit");
        writer.finish(at(4)).expect("finish");
        let first = usize::try_from(DATA_START).expect("small");
        device.blocks[first].0[60] ^= 0x10;

        let snapshot = snapshot(&mut device);
        assert_eq!(
            snapshot.blocks_in_use(),
            1,
            "only the second block is whole"
        );
        assert_eq!(
            frame_values(&snapshot, Duration::from_secs(60)),
            [2.0, 3.0],
            "the damaged block's frames are gone, not misread"
        );
    }

    #[test]
    fn recovery_continues_after_the_newest_valid_sequence() {
        let mut device = MemoryDevice::new(usize::try_from(DATA_START).expect("small") + 8);
        {
            let mut writer = RingWriter::open(&mut device, &catalog(), at(0)).expect("open");
            for index in 0..10 {
                writer.commit(&samples(index..index + 1)).expect("commit");
            }
        }

        let mut writer = RingWriter::open(&mut device, &catalog(), at(20)).expect("reopen");
        assert_eq!(writer.session().session, 2, "the second session");
        assert_eq!(
            writer.session().previous,
            Some(PreviousSession {
                session: 1,
                end: SessionEnd::Unclean {
                    last_alive: Some(at(9))
                },
            }),
            "the first session had no clean-shutdown marker"
        );
        writer.commit(&samples(20..21)).expect("commit");
        writer.finish(at(21)).expect("finish");

        let snapshot = snapshot(&mut device);
        let newest = snapshot.newest_frame().expect("frames");
        assert_eq!(newest.seq, 11, "the frame after the newest recovered one");
        assert_eq!(newest.session, 2, "written by the second session");
        assert_eq!(
            device.writes.last(),
            Some(&WriteCall { first: 1, len: 1 }),
            "the clean-stop header goes to the copy the start didn't use"
        );
    }

    #[test]
    fn a_clean_stop_is_reported_to_the_next_session() {
        let mut device = MemoryDevice::new(64);
        let writer = RingWriter::open(&mut device, &catalog(), at(0)).expect("open");
        writer.finish(at(3)).expect("finish");
        let writer = RingWriter::open(&mut device, &catalog(), at(5)).expect("reopen");
        assert_eq!(
            writer.session().previous,
            Some(PreviousSession {
                session: 1,
                end: SessionEnd::Clean { at: at(3) },
            }),
            "the marker"
        );
    }

    #[test]
    fn a_torn_header_falls_back_to_the_other_copy() {
        let mut device = MemoryDevice::new(64);
        let writer = RingWriter::open(&mut device, &catalog(), at(0)).expect("open");
        writer.finish(at(3)).expect("finish");
        device.blocks[1].0[100..].fill(0xee);
        device.blocks[1].0[..8].copy_from_slice(b"BLKBOXH1");
        let snapshot = snapshot(&mut device);
        assert_eq!(
            snapshot.session().and_then(|session| session.clean_stop),
            Some(at(3)),
            "copy 0, written by finish, survives a torn write of copy 1"
        );
    }

    #[test]
    fn a_failed_write_advances_nothing() {
        let mut device = MemoryDevice::new(64);
        {
            let mut writer = RingWriter::open(&mut device, &catalog(), at(0)).expect("open");
            writer.commit(&samples(0..1)).expect("commit");
            writer.device.fail_writes = true;
            assert!(
                matches!(writer.commit(&samples(1..2)), Err(RingError::Io { .. })),
                "the device refuses"
            );
            writer.device.fail_writes = false;
            writer.commit(&samples(1..2)).expect("the retry");
            writer.finish(at(2)).expect("finish");
        }
        let snapshot = snapshot(&mut device);
        assert_eq!(
            snapshot
                .frames_within(Duration::from_secs(60))
                .iter()
                .map(|frame| frame.seq)
                .collect::<Vec<_>>(),
            [1, 2],
            "no gap in the sequence"
        );
    }

    #[test]
    fn foreign_contents_and_other_sizes_are_refused() {
        let mut foreign = MemoryDevice::new(64);
        foreign.blocks[0].0[..2].copy_from_slice(b"MZ");
        assert!(
            matches!(RingSnapshot::read(&mut foreign), Err(RingError::NotARing)),
            "not a ring"
        );

        let mut device = MemoryDevice::new(64);
        RingWriter::open(&mut device, &catalog(), at(0))
            .expect("open")
            .finish(at(1))
            .expect("finish");
        device.blocks.push(Block::ZERO);
        assert!(
            matches!(
                RingSnapshot::read(&mut device),
                Err(RingError::SizeMismatch {
                    recorded: 64,
                    found: 65
                })
            ),
            "the file grew"
        );
    }

    #[test]
    fn a_sample_larger_than_a_block_is_refused() {
        let mut device = MemoryDevice::new(64);
        let mut writer = RingWriter::open(&mut device, &catalog(), at(0)).expect("open");
        assert!(
            matches!(
                writer.commit(&[sample(0, 400)]),
                Err(RingError::SampleTooLarge { readings: 400 })
            ),
            "400 readings"
        );
    }
}
