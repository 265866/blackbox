//! The Win32 and FFI calls behind `blackbox`, the one crate allowed unsafe code.
//!
//! It implements the traits `blackbox_core` defines: the sensor sources ([`PdhSource`],
//! [`NvmlSource`], [`D3dkmtSource`], [`NvmeSource`]), the ring file ([`RingFile`]) and the
//! timers ([`StopEvent::ticker`]), plus the service dispatcher and installer. Each unsafe item
//! says why safe code can't do it, and each unsafe block why it holds.

mod console_stop;
mod d3dkmt_source;
mod data_dir;
mod data_dir_error;
mod elevation;
mod local_offset;
mod nvme_source;
mod nvml_source;
mod opaque_handle;
mod opened_source;
mod opened_sources;
mod pdh_source;
mod ring_file;
mod service;
mod service_exit;
mod stop_event;
mod wide;
mod win_error;

pub use console_stop::stop_on_console_events;
pub use d3dkmt_source::D3dkmtSource;
pub use data_dir::{prepare_protected_dir, program_data_dir};
pub use data_dir_error::DataDirError;
pub use elevation::Elevation;
pub use local_offset::local_offset;
pub use nvme_source::NvmeSource;
pub use nvml_source::{NvmlLane, NvmlSource};
pub use opened_source::OpenedSource;
pub use opened_sources::OpenedSources;
pub use pdh_source::{PdhLane, PdhSource};
pub use ring_file::{RingFile, RingFileError};
pub use service::{SERVICE_NAME, install_service, run_service, uninstall_service};
pub use service_exit::ServiceExit;
pub use stop_event::{PeriodicTimer, StopEvent};
pub use win_error::WinError;
