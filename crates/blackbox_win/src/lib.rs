//! The Win32 and FFI calls behind `blackbox`, the one crate allowed unsafe code.
//!
//! It implements the traits `blackbox_core` defines: the sensor sources ([`PdhSource`],
//! [`NvmlSource`], [`AdlSource`], [`IgclSource`], [`D3dkmtSource`], [`NvmeSource`], and
//! [`PawnioSource`] through its worker process), the ring file ([`RingFile`]) and the timers
//! ([`StopEvent::ticker`]), plus the service dispatcher and installer. Each unsafe item says why
//! safe code can't do it, and each unsafe block why it holds.

mod adl_source;
mod background_mode;
mod board_worker;
mod bus_mutex;
mod console_stop;
mod cpu_facts;
mod crash_settings;
mod d3dkmt_source;
mod data_dir;
mod data_dir_error;
mod database_file;
mod debugger;
mod delete_at_reboot;
mod descriptor;
mod elevation;
mod event_log;
mod event_reader;
mod event_subscription;
mod file_access;
mod found;
mod hwinfo_source;
mod igcl_source;
mod kill_on_close_job;
mod library;
mod local_zone;
mod log_file;
mod lpc_monitor;
mod machine_snapshot;
mod message_file_error;
mod narrow;
mod nvme_source;
mod nvml_source;
mod opaque_handle;
mod opened_file;
mod opened_source;
mod opened_sources;
mod pawnio_module;
mod pawnio_registers;
mod pawnio_source;
mod pawnio_worker;
mod pdh_source;
mod registry;
mod ring_file;
mod service;
mod service_exit;
mod setup;
mod stop_event;
mod system_messages;
mod system_resources;
mod terminal_width;
mod tray;
mod unreadable_event;
mod wide;
mod win_error;

pub use adl_source::AdlSource;
pub use background_mode::enter_background_mode;
pub use board_worker::run_board_worker;
pub use console_stop::stop_on_console_events;
pub use crash_settings::{
    apply_registry_change, crash_evidence_sources, dump_settings, keyboard_crash_settings,
    registry_dword, restore_registry_value,
};
pub use d3dkmt_source::D3dkmtSource;
pub use data_dir::{
    has_trusted_owner, prepare_private_dir, prepare_protected_dir, program_data_dir,
    program_files_dir,
};
pub use data_dir_error::DataDirError;
pub use database_file::prepare_database_file;
pub use debugger::{Debugger, DebuggerError};
pub use delete_at_reboot::delete_at_reboot;
pub use elevation::Elevation;
pub use event_log::{register_event_source, report_to_event_log, unregister_event_source};
pub use event_reader::read_events;
pub use event_subscription::{EventSubscription, SubscribedEvent, SubscriptionWake};
pub use file_access::FileAccess;
pub use found::Found;
pub use igcl_source::IgclSource;
pub use local_zone::LocalZone;
pub use log_file::open_log_file;
pub use machine_snapshot::{boot_time, take_system_snapshot};
pub use message_file_error::MessageFileError;
pub use nvme_source::NvmeSource;
pub use nvml_source::{NvmlLane, NvmlSource};
pub use opened_file::OpenedFile;
pub use opened_source::OpenedSource;
pub use opened_sources::OpenedSources;
pub use pawnio_source::{PawnioSource, pawnio_doctor_state};
pub use pawnio_worker::run_pawnio_worker;
pub use pdh_source::PdhSource;
pub use ring_file::{RingFile, RingFileError};
pub use service::{SERVICE_NAME, install_service, run_service, service_state, uninstall_service};
pub use service_exit::ServiceExit;
pub use setup::Setup;
pub use stop_event::{PeriodicTimer, StopEvent};
pub use system_messages::SystemMessages;
pub use system_resources::{
    free_bytes, installed_memory, kernel_pool_bytes, paging_files, system_drive,
};
pub use terminal_width::{terminal_color, terminal_width};
pub use tray::{Tray, TrayEvent};
pub use unreadable_event::UnreadableEvent;
pub use win_error::WinError;
