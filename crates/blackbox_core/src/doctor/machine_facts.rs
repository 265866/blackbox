use std::path::PathBuf;
use std::time::Duration;

use crate::doctor::paging_file::PagingFile;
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
    /// The free bytes on the volume of `DumpFile`.
    pub dump_volume_free: Option<u64>,
    /// The size of `MEMORY.DMP` when it is there.
    pub memory_dump_size: Option<u64>,
    /// How many small dumps `MinidumpDir` holds, or why it couldn't be listed.
    pub minidumps: Result<usize, String>,
    /// The blackbox service.
    pub service: ServiceState,
    /// The recorder's ring.
    pub recorder: RecorderState,
    /// The debugger that analyzes dumps, when one is installed.
    pub debugger: Option<PathBuf>,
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
