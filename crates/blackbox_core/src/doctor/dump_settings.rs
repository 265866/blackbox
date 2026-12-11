use std::fmt::{self, Display, Formatter};
use std::path::PathBuf;

/// The registry key of the crash dump settings, under `HKEY_LOCAL_MACHINE`.
pub const CRASH_CONTROL_KEY: &str = r"SYSTEM\CurrentControlSet\Control\CrashControl";

/// The values under [`CRASH_CONTROL_KEY`] that decide whether a bug check leaves a dump, as
/// Microsoft's "Memory dump file options" documents them. Each is `None` when it isn't set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DumpSettings {
    /// `CrashDumpEnabled`: the kind of dump.
    pub crash_dump_enabled: Option<u32>,
    /// `FilterPages`, which with `CrashDumpEnabled` 1 makes an active memory dump.
    pub filter_pages: Option<u32>,
    /// `AutoReboot`: restart after writing the dump.
    pub auto_reboot: Option<u32>,
    /// `AlwaysKeepMemoryDump`: keep `MEMORY.DMP` at the next boot even when the disk is low on
    /// space.
    pub always_keep_memory_dump: Option<u32>,
    /// `MinidumpsCount`: how many small dumps Windows keeps.
    pub minidumps_count: Option<u32>,
    /// `DumpFile`, with its environment variables expanded.
    pub dump_file: Option<PathBuf>,
    /// `MinidumpDir`, with its environment variables expanded.
    pub minidump_dir: Option<PathBuf>,
    /// `DedicatedDumpFile`: a file that backs the dump in place of the page file.
    pub dedicated_dump_file: Option<PathBuf>,
    /// `DumpFileSize`: the dedicated dump file's size in MiB, 0 for Windows' choice.
    pub dump_file_size_mib: Option<u32>,
}

/// The kind of dump `CrashDumpEnabled` and `FilterPages` select.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DumpType {
    /// 0: no dump.
    None,
    /// 1: all of memory.
    Complete,
    /// 1 with `FilterPages` 1: memory in use, without pages the hypervisor and others don't
    /// need.
    Active,
    /// 2: kernel memory.
    Kernel,
    /// 3: the small dump alone.
    Small,
    /// 7: a kernel dump whose page file Windows sizes, Windows' default.
    Automatic,
    /// A value Microsoft doesn't document.
    Unknown(u32),
}

/// The default `MinidumpsCount` when it isn't set.
pub const DEFAULT_MINIDUMPS: u32 = 5;

impl DumpSettings {
    /// The kind of dump, Windows' default of automatic when `CrashDumpEnabled` isn't set.
    #[must_use]
    pub fn dump_type(&self) -> DumpType {
        match (self.crash_dump_enabled.unwrap_or(7), self.filter_pages) {
            (0, _) => DumpType::None,
            (1, Some(1)) => DumpType::Active,
            (1, _) => DumpType::Complete,
            (2, _) => DumpType::Kernel,
            (3, _) => DumpType::Small,
            (7, _) => DumpType::Automatic,
            (other, _) => DumpType::Unknown(other),
        }
    }

    /// How many small dumps Windows keeps.
    #[must_use]
    pub fn minidumps_kept(&self) -> u32 {
        self.minidumps_count.unwrap_or(DEFAULT_MINIDUMPS)
    }
}

impl DumpType {
    /// Whether a bug check writes `MEMORY.DMP`, which needs a page file or dedicated dump file
    /// as large as the dump.
    #[must_use]
    pub fn writes_memory_dump(self) -> bool {
        matches!(
            self,
            Self::Complete | Self::Active | Self::Kernel | Self::Automatic
        )
    }
}

impl Display for DumpType {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("none (0)"),
            Self::Complete => f.write_str("complete memory dump (1)"),
            Self::Active => f.write_str("active memory dump (1 with FilterPages 1)"),
            Self::Kernel => f.write_str("kernel memory dump (2)"),
            Self::Small => f.write_str("small memory dump (3)"),
            Self::Automatic => f.write_str("automatic memory dump (7)"),
            Self::Unknown(value) => write!(f, "undocumented value {value}"),
        }
    }
}
