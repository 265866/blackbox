//! The logic behind `blackbox`, apart from its binary so the binary's command-line and
//! runtime dependencies stay out of it.
//!
//! It makes no Windows calls. The sensor sources, the ring file and the timers implement the
//! traits defined here, [`Source`], [`BlockDevice`] and [`Ticker`], in `blackbox_win`.

mod board;
mod channel;
mod clock;
mod latency_histogram;
mod mono_nanos;
mod nvme_health;
mod recorder;
mod ring;
mod sample;
mod schedule;
mod source;
mod status_report;
mod storage_query;
mod tail_table;
mod ticker;
mod unit;
mod utc_micros;
mod version_line;

pub use channel::{Channel, ChannelId, Prominence};
pub use clock::{Clock, SystemClock};
pub use latency_histogram::LatencyHistogram;
pub use mono_nanos::MonoNanos;
pub use nvme_health::{NVME_HEALTH_LOG_LEN, NvmeHealth, NvmeHealthValue, ShortNvmeLog};
pub use recorder::{
    COMMIT_PERIOD, FAST_PERIOD, RecordSummary, Recorder, RecorderError, RecorderTickers,
    SLOW_PERIOD,
};
pub use ring::{
    BLOCK_SIZE, Block, BlockDevice, Catalog, CommitReport, DEFAULT_RING_BLOCKS, PreviousSession,
    RingError, RingSnapshot, RingWriter, SessionEnd, SessionInfo,
};
pub use sample::{Sample, SampleFrame, SampleReading};
pub use source::{Source, SourceCadence, SourceError, SourceReport, SourceState};
pub use status_report::{StatusReport, WriterPresence};
pub use storage_query::StorageQuery;
pub use tail_table::{AgeDisplay, TailColumns, TailOptions, TailTable, UtcOffsetChoice};
pub use ticker::{Tick, Ticker};
pub use unit::Unit;
pub use utc_micros::{LocalTime, UtcMicros, UtcOffset};
pub use version_line::version_line;
