//! The logic behind `blackbox`, apart from its binary so the binary's command-line and
//! runtime dependencies stay out of it.
//!
//! It makes no Windows calls. The sensor sources, the ring file and the timers implement the
//! traits defined here, [`Source`], [`BlockDevice`] and [`Ticker`], in `blackbox_win`.

mod adl_adapter;
mod adl_pm_log;
mod board;
mod byte_size;
mod channel;
mod clock;
mod counter_rate;
pub mod decode;
pub mod doctor;
pub mod dumps;
mod gpu_metric;
pub mod hwinfo;
mod igcl_item;
mod igcl_telemetry;
pub mod incidents;
mod mono_nanos;
mod nvme_health;
pub mod pawnio;
mod pci_location;
mod read_cost;
mod recorder;
mod ring;
mod sample;
mod schedule;
mod settings;
mod source;
mod status_report;
pub mod superio;
mod tail_table;
mod ticker;
mod time_zone;
mod unit;
mod utc_micros;
mod version_line;

pub use adl_adapter::{AdlAdapter, AdlGpu};
pub use adl_pm_log::{ADL_PM_LOG_SENSORS, AdlPmLog, AdlSensor};
pub use byte_size::ByteSize;
pub use channel::{Channel, ChannelId, Prominence};
pub use clock::{Clock, SystemClock};
pub use gpu_metric::{GpuMetric, GpuReadings};
pub use igcl_item::{IgclItem, IgclQuantity};
pub use igcl_telemetry::{IgclGpu, IgclTelemetry};
pub use mono_nanos::MonoNanos;
pub use nvme_health::{NVME_HEALTH_LOG_LEN, NvmeHealth, NvmeHealthValue, ShortNvmeLog};
pub use pci_location::PciLocation;
pub use read_cost::ReadCost;
pub use recorder::{
    COMMIT_PERIOD, FAST_PERIOD, RecordSummary, Recorder, RecorderError, STOP_DEADLINE,
};
pub use ring::{
    BLOCK_SIZE, Block, BlockDevice, Catalog, CommitReport, DEFAULT_RING_BLOCKS, PreviousSession,
    RingError, RingSnapshot, RingWriter, SessionEnd, SessionInfo,
};
pub use sample::{Sample, SampleFrame, SampleReading};
pub use settings::{BoardSetting, PawnioSetting, SETTINGS_FILE, Settings, SettingsError};
pub use source::{Source, SourceCadence, SourceError, SourceReport, SourceState};
pub use status_report::{StatusReport, WriterPresence};
pub use tail_table::{AgeDisplay, TailColumns, TailOptions, TailTable};
pub use ticker::{Tick, Ticker, TickerFor};
pub use time_zone::TimeZone;
pub use unit::Unit;
pub use utc_micros::{LocalTime, UtcMicros, UtcOffset};
pub use version_line::version_line;
