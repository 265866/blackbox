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
        let mut front = vec![Block::ZERO; usize::try_from(DATA_START).unwrap_or(usize::MAX)];
        device.read(0, &mut front).map_err(|source| RingError::Io {
            action: "reading the headers",
            source,
        })?;
        let header = current_header(&front, layout)?;
        let catalog = header.and_then(|header| read_catalog(&front, header));
        let slots = usize::try_from(layout.data_slots()).unwrap_or(usize::MAX);
        let mut data = vec![Block::ZERO; slots];
        let mut slot = 0;
        while slot < slots {
            let end = (slot + SCAN_CHUNK).min(slots);
            device
                .read(RingLayout::data_block(slot as u64), &mut data[slot..end])
                .map_err(|source| RingError::Io {
                    action: "reading the data blocks",
                    source,
                })?;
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
