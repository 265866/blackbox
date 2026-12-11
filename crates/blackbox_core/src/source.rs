use std::fmt::Debug;
use std::num::NonZeroU32;
use std::time::Duration;

use crate::channel::Channel;
use crate::recorder::FAST_PERIOD;

/// A sensor source, such as the Windows performance counters or NVML.
///
/// The recorder reads each source on a worker thread of its own, every
/// [`SourceCadence::period`]. A source that fails is marked unavailable and retried with a
/// growing delay, and one whose read never returns only leaves its channels to age; neither
/// stops the recorder.
pub trait Source: Send + Debug {
    /// The short name shown in `blackbox status`, such as `pdh`.
    fn name(&self) -> &str;

    /// How often the recorder reads it.
    fn cadence(&self) -> SourceCadence;

    /// The channels it found on this machine, in the order [`Source::sample`] fills them.
    fn channels(&self) -> &[Channel];

    /// Reads every channel once into `values`, which holds one slot per channel in the order of
    /// [`Source::channels`], each `None` beforehand. A channel left `None` has no value this
    /// time, such as a rate counter on its first read.
    ///
    /// # Errors
    ///
    /// Returns an error when the source as a whole can't be read, such as when its driver
    /// stopped answering. The recorder then marks every channel of the source unavailable.
    fn sample(&mut self, values: &mut [Option<f64>]) -> Result<(), SourceError>;
}

/// How often a source is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceCadence {
    /// Every [`FAST_PERIOD`], 100 ms.
    Fast,
    /// Motherboard hardware monitors, every half second.
    HalfSecond,
    /// Every `every` seconds.
    Slow {
        /// Seconds between reads.
        every: NonZeroU32,
    },
}

impl SourceCadence {
    /// The time between reads.
    #[must_use]
    pub fn period(self) -> Duration {
        match self {
            Self::Fast => FAST_PERIOD,
            Self::HalfSecond => Duration::from_millis(500),
            Self::Slow { every } => Duration::from_secs(u64::from(every.get())),
        }
    }
}

/// Why a source can't be read.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SourceError {
    message: String,
}

impl SourceError {
    /// An error that says what failed, such as `PdhCollectQueryData returned 0x800007d5`.
    pub fn new(message: String) -> Self {
        Self { message }
    }
}

/// What opening a source found on this machine, kept in the ring for `blackbox status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceReport {
    /// The source's name, such as `nvml`.
    pub name: String,
    /// Whether it records, and why not.
    pub state: SourceState,
    /// What it found, such as the GPU or drive models, or an empty string.
    pub detail: String,
}

/// Whether a source records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceState {
    /// It opened and records this many channels.
    Available {
        /// The number of channels it found.
        channels: u16,
    },
    /// This machine has nothing for it to read, such as NVML without an NVIDIA driver. Not a
    /// fault.
    Absent {
        /// What is missing.
        reason: String,
    },
    /// It should work here but failed to open.
    Failed {
        /// What failed.
        reason: String,
    },
}
