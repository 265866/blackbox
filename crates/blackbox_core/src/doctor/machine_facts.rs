use std::path::PathBuf;
use std::time::Duration;

use crate::doctor::paging_file::PagingFile;
use crate::incidents::{EventKind, IncidentDetail};
use crate::status_report::WriterPresence;

/// What `doctor` reads about the machine besides the dump and crash key settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineFacts {
    /// The installed memory in bytes.
    pub ram_bytes: Option<u64>,
    /// The kernel's paged and nonpaged pools now, in bytes: the least a kernel dump holds.
    pub kernel_bytes: Option<u64>,
    /// The boot volume's drive, such as `C:`, where the page file that backs a dump must be.
    pub system_drive: String,
    /// The page files Windows uses now.
    pub paging_files: Vec<PagingFile>,
    /// The size of the file `DedicatedDumpFile` names, when it exists: Windows creates it at
    /// boot, so a value set since the last boot names no file yet.
    pub dedicated_dump_bytes: Option<u64>,
    /// The free bytes on the volume of `DumpFile`.
    pub dump_volume_free: Option<u64>,
    /// The blackbox service.
    pub service: ServiceState,
    /// The recorder's ring.
    pub recorder: RecorderState,
    /// The debugger that analyzes dumps, when one is installed.
    pub debugger: Option<PathBuf>,
    /// Whether the recorder can read CPU registers through the `PawnIO` driver.
    pub pawnio: PawnioState,
    /// The newest bug check the incident database holds, and whether its dump was written.
    pub last_bug_check: LastBugCheck,
}

/// The newest bug check the incident database holds, which shows whether a dump on this machine
/// was written in full the last time one was needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastBugCheck {
    /// There is no incident database, or it holds no bug check.
    None,
    /// The incident database couldn't be read.
    Unreadable(String),
    /// The newest bug check incident.
    Seen {
        /// Its number, which `blackbox show` takes.
        incident: i64,
        /// The volmgr event that says its dump couldn't be written, such as
        /// `volmgr 161: Dump file creation failed due to error during dump creation.`, or
        /// `None` when no such event belongs to it.
        dump_failed: Option<String>,
    },
}

impl LastBugCheck {
    /// What `detail`, the newest bug check incident, says about its dump: whether a volmgr 161
    /// or 46 event belongs to it.
    #[must_use]
    pub fn of(detail: &IncidentDetail) -> Self {
        let dump_failed = detail
            .events
            .iter()
            .find(|event| event.kind == EventKind::DumpFailed)
            .map(|event| {
                format!(
                    "{} {}: {}",
                    event.record.provider, event.record.event_id, event.summary
                )
            });
        Self::Seen {
            incident: detail.incident.id,
            dump_failed,
        }
    }
}

/// What `doctor` found about the optional `PawnIO` driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PawnioState {
    /// `pawnio = off` in `blackbox.conf`.
    TurnedOff,
    /// `blackbox.conf` couldn't be read or holds something else, which leaves `PawnIO` off.
    BadSettings {
        /// What is wrong with the file.
        reason: String,
    },
    /// No `PawnIO` device: the driver isn't installed.
    NotInstalled,
    /// The driver is installed, but this process isn't elevated, so it couldn't open it.
    NeedsElevation,
    /// A worker started, loaded its module and listed its channels.
    Ready {
        /// How many channels it reads.
        channels: usize,
        /// What it found, such as the driver version and the processor.
        detail: String,
    },
    /// The driver works, but blackbox reads nothing on this processor.
    NothingToRead {
        /// Why.
        reason: String,
    },
    /// The device or the worker failed.
    Failed {
        /// What failed.
        reason: String,
    },
}

/// The blackbox service's state in the service control manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceState {
    /// It isn't installed.
    NotInstalled,
    /// It runs.
    Running,
    /// It is installed in another state, such as `stopped`.
    Other(String),
    /// The service control manager couldn't be asked.
    Unknown(String),
}

/// What the recorder's ring says about how fresh its samples are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecorderState {
    /// There is no ring at the path.
    NoRing(PathBuf),
    /// The ring couldn't be read.
    Unreadable(String),
    /// The ring holds no sample yet.
    Empty,
    /// The newest sample's age, and whether a recorder writes the ring.
    Newest {
        /// How long ago the newest sample was taken.
        age: Duration,
        /// Whether a recorder has the ring open for writing.
        writer: WriterPresence,
    },
}
