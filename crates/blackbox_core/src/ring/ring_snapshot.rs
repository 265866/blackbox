use std::time::Duration;

use crate::ring::block::{BLOCK_SIZE, Block};
use crate::ring::block_device::BlockDevice;
use crate::ring::catalog::Catalog;
use crate::ring::crc32c;
use crate::ring::data_block::DataBlock;
use crate::ring::header::{Header, HeaderRead};
use crate::ring::ring_error::RingError;
use crate::ring::ring_layout::{DATA_START, HEADER_COPIES, RingLayout};
use crate::ring::session_info::{PreviousSession, SessionEnd, SessionInfo};
use crate::sample::SampleFrame;
use crate::utc_micros::UtcMicros;

/// The data blocks read per device call while scanning, 1 MiB.
const SCAN_CHUNK: usize = 256;

/// A live read checks the last whole block and the slots after it in a 64 KiB window.
const REFRESH_BLOCKS: usize = 16;

/// Everything a ring holds, read once: what recovery after a crash and the `status` and `tail`
/// commands work from.
///
/// A block whose CRC fails, such as one torn by a power loss mid-write, is left out, so the
/// newest frames are those of the newest whole block.
#[derive(Debug)]
pub struct RingSnapshot {
    layout: RingLayout,
    header: Option<Header>,
    catalog: Option<Catalog>,
    data: Vec<Block>,
    valid: Vec<BlockRef>,
}

/// A whole data block: its sequence number and slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlockRef {
    pub(crate) seq: u64,
    pub(crate) slot: u64,
}

impl RingSnapshot {
    /// Reads and checks every block of `device`.
    ///
    /// # Errors
    ///
    /// Returns an error when the device fails, is too small, holds something other than a ring,
    /// or holds a ring of another size or format version.
    pub fn read<D: BlockDevice>(device: &mut D) -> Result<Self, RingError> {
        let layout = RingLayout::try_new(device.len_blocks())?;
        let front = read_front(device)?;
        let header = current_header(&front, layout)?;
        let catalog = header.and_then(|header| read_catalog(&front, header));
        let slots = usize::try_from(layout.data_slots()).unwrap_or(usize::MAX);
        let mut data = vec![Block::ZERO; slots];
        let mut slot = 0;
        while slot < slots {
            let end = (slot + SCAN_CHUNK).min(slots);
            read_data(device, slot, &mut data[slot..end])?;
            slot = end;
        }
        let mut valid: Vec<BlockRef> = data
            .iter()
            .zip(0_u64..)
            .filter_map(|(block, slot)| {
                DataBlock::valid_seq(block).map(|seq| BlockRef { seq, slot })
            })
            .collect();
        valid.sort_unstable_by_key(|block| block.seq);
        Ok(Self {
            layout,
            header,
            catalog,
            data,
            valid,
        })
    }

    /// Follows the recorder's sequential writes. A new session, a writer that has lapped the
    /// reader, or a gap in the new blocks requires a full scan. Use [`Self::read`] to recheck
    /// old blocks for damage outside the writer's path.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::read`], leaving this snapshot unchanged on failure.
    pub fn refresh<D: BlockDevice>(&mut self, device: &mut D) -> Result<(), RingError> {
        let layout = RingLayout::try_new(device.len_blocks())?;
        let front = read_front(device)?;
        let header = current_header(&front, layout)?;
        if self.layout != layout
            || self.header != header
            || self.catalog != header.and_then(|header| read_catalog(&front, header))
            || !self.follow(device)?
        {
            *self = Self::read(device)?;
        }
        Ok(())
    }

    /// Only a contiguous run of new whole blocks after an unchanged newest block proves that
    /// the cached history still belongs to this ring. Before the first write, slot zero is next.
    fn follow<D: BlockDevice>(&mut self, device: &mut D) -> Result<bool, RingError> {
        let slots = self.data.len();
        let newest = self.newest_block_ref().unwrap_or(BlockRef {
            seq: 0,
            slot: self.layout.data_slots() - 1,
        });
        let start = usize::try_from(newest.slot).unwrap_or(0);
        let count = slots.min(REFRESH_BLOCKS);
        let mut window = vec![Block::ZERO; count];
        let (end, wrapped) = window.split_at_mut((slots - start).min(count));
        read_data(device, start, end)?;
        if !wrapped.is_empty() {
            read_data(device, 0, wrapped)?;
        }
        if window[0] != self.data[start] {
            return Ok(false);
        }
        let mut added = Vec::new();
        for (offset, block) in window.iter().enumerate().skip(1) {
            let slot = (start + offset) % slots;
            if *block == self.data[slot] {
                continue;
            }
            let Some(seq) = DataBlock::valid_seq(block) else {
                return Ok(false);
            };
            if offset != added.len() + 1 || newest.seq.checked_add(offset as u64) != Some(seq) {
                return Ok(false);
            }
            added.push(BlockRef {
                seq,
                slot: slot as u64,
            });
        }
        if added.is_empty() {
            return Ok(true);
        }
        if added.len() + 1 == count && count < slots {
            return Ok(false);
        }
        let capacity = self.layout.data_slots();
        let first = (newest.slot + 1) % capacity;
        self.valid
            .retain(|old| (old.slot + capacity - first) % capacity >= added.len() as u64);
        for (offset, block) in window.into_iter().enumerate().skip(1).take(added.len()) {
            self.data[(start + offset) % slots] = block;
        }
        self.valid.extend(added);
        Ok(true)
    }

    /// The current or last session, or `None` for a ring never started.
    #[must_use]
    pub fn session(&self) -> Option<&SessionInfo> {
        self.header.as_ref().map(|header| &header.session)
    }

    /// The catalog of the current or last session, or `None` when it was never written or its
    /// write was torn.
    #[must_use]
    pub fn catalog(&self) -> Option<&Catalog> {
        self.catalog.as_ref()
    }

    /// The number of data blocks the ring has.
    #[must_use]
    pub fn data_slots(&self) -> u64 {
        self.layout.data_slots()
    }

    /// The number of data blocks that hold whole frames.
    #[must_use]
    pub fn blocks_in_use(&self) -> usize {
        self.valid.len()
    }

    /// The newest frame of the newest whole block.
    #[must_use]
    pub fn newest_frame(&self) -> Option<SampleFrame> {
        self.decode(*self.valid.last()?)?.frames.pop()
    }

    /// The oldest frame of the oldest whole block.
    #[must_use]
    pub fn oldest_frame(&self) -> Option<SampleFrame> {
        self.decode(*self.valid.first()?)?.frames.into_iter().next()
    }

    /// The frames taken within `window` of the newest one, by wall-clock time, oldest first.
    #[must_use]
    pub fn frames_within(&self, window: Duration) -> Vec<SampleFrame> {
        let Some(newest) = self.newest_frame() else {
            return Vec::new();
        };
        let cutoff = newest.sample.utc.minus(window);
        let mut frames = Vec::new();
        for &block in self.valid.iter().rev() {
            let Some(decoded) = self.decode(block) else {
                continue;
            };
            let older = decoded
                .frames
                .last()
                .is_some_and(|frame| frame.sample.utc < cutoff);
            for frame in decoded.frames {
                if frame.sample.utc >= cutoff {
                    frames.push(frame);
                }
            }
            if older {
                break;
            }
        }
        frames.sort_unstable_by_key(|frame| frame.seq);
        frames
    }

    /// How the session the header records ended, as the next session records it: at its
    /// clean-shutdown marker, or without one at its newest frame. `None` for a ring never
    /// started.
    #[must_use]
    pub fn last_session_end(&self) -> Option<PreviousSession> {
        let session = self.header?.session;
        let end = match session.clean_stop {
            Some(at) => SessionEnd::Clean { at },
            None => SessionEnd::Unclean {
                last_alive: self
                    .newest_block()
                    .filter(|block| block.session == session.session)
                    .and_then(|block| block.frames.last().map(|frame| frame.sample.utc)),
            },
        };
        Some(PreviousSession {
            session: session.session,
            end,
        })
    }

    /// The frames taken from `from` to `to`, both included, by wall-clock time, oldest first.
    #[must_use]
    pub fn frames_between(&self, from: UtcMicros, to: UtcMicros) -> Vec<SampleFrame> {
        let mut frames = Vec::new();
        for &block in self.valid.iter().rev() {
            let Some(decoded) = self.decode(block) else {
                continue;
            };
            let older = decoded
                .frames
                .last()
                .is_some_and(|frame| frame.sample.utc < from);
            for frame in decoded.frames {
                if (from..=to).contains(&frame.sample.utc) {
                    frames.push(frame);
                }
            }
            if older {
                break;
            }
        }
        frames.sort_unstable_by_key(|frame| frame.seq);
        frames
    }

    /// The header the ring holds, for the writer.
    pub(crate) fn header(&self) -> Option<&Header> {
        self.header.as_ref()
    }

    /// The newest whole data block, for the writer.
    pub(crate) fn newest_block(&self) -> Option<DataBlock> {
        self.decode(*self.valid.last()?)
    }

    /// The slot of the newest whole data block, for the writer.
    pub(crate) fn newest_block_ref(&self) -> Option<BlockRef> {
        self.valid.last().copied()
    }

    fn decode(&self, block: BlockRef) -> Option<DataBlock> {
        DataBlock::decode(self.data.get(usize::try_from(block.slot).ok()?)?)
    }
}

fn read_front<D: BlockDevice>(device: &mut D) -> Result<Vec<Block>, RingError> {
    let mut front = vec![Block::ZERO; usize::try_from(DATA_START).unwrap_or(usize::MAX)];
    device.read(0, &mut front).map_err(|source| RingError::Io {
        action: "reading the headers",
        source,
    })?;
    Ok(front)
}

fn read_data<D: BlockDevice>(
    device: &mut D,
    slot: usize,
    blocks: &mut [Block],
) -> Result<(), RingError> {
    device
        .read(RingLayout::data_block(slot as u64), blocks)
        .map_err(|source| RingError::Io {
            action: "reading the data blocks",
            source,
        })
}

/// The newer of the two header copies, or `None` for a ring never started.
fn current_header(front: &[Block], layout: RingLayout) -> Result<Option<Header>, RingError> {
    let mut newest: Option<Header> = None;
    let mut foreign = false;
    for block in front
        .iter()
        .take(usize::try_from(HEADER_COPIES).unwrap_or(2))
    {
        match Header::decode(block) {
            HeaderRead::Valid(header) => {
                if newest.is_none_or(|current| header.generation > current.generation) {
                    newest = Some(header);
                }
            }
            HeaderRead::OtherVersion(version) => {
                return Err(RingError::UnsupportedVersion { version });
            }
            HeaderRead::Foreign => foreign = true,
            HeaderRead::Blank | HeaderRead::Torn => {}
        }
    }
    match newest {
        Some(header) if header.total_blocks != layout.total() => Err(RingError::SizeMismatch {
            recorded: header.total_blocks,
            found: layout.total(),
        }),
        Some(header) => Ok(Some(header)),
        None if foreign => Err(RingError::NotARing),
        None => Ok(None),
    }
}

/// The catalog `header` describes, or `None` when its bytes don't match.
fn read_catalog(front: &[Block], header: Header) -> Option<Catalog> {
    let len = usize::try_from(header.catalog_len).ok()?;
    let start = usize::try_from(HEADER_COPIES).ok()?;
    let mut bytes = Vec::with_capacity(len);
    for block in front.get(start..)? {
        bytes.extend_from_slice(&block.0);
        if bytes.len() >= len {
            break;
        }
    }
    let bytes = bytes.get(..len)?;
    if crc32c::crc32c(bytes) != header.catalog_crc {
        return None;
    }
    Catalog::decode(bytes)
}

/// The catalog's bytes split into whole blocks.
pub(crate) fn catalog_blocks(bytes: &[u8]) -> Vec<Block> {
    bytes
        .chunks(BLOCK_SIZE)
        .map(|chunk| {
            let mut block = Block::ZERO;
            block.0[..chunk.len()].copy_from_slice(chunk);
            block
        })
        .collect()
}
