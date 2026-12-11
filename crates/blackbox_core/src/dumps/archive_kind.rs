use std::fmt::{self, Display, Formatter};

/// Where an archived file came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchiveKind {
    /// A small dump from `MinidumpDir`, written at the boot after a bug check.
    Minidump,
    /// A dump under `LiveKernelReports`, written when a kernel component failed and Windows
    /// recovered.
    LiveKernelDump,
    /// A file of a Windows Error Reporting folder of a kernel report: `Kernel_*`,
    /// `LiveKernelEvent*` or `BlueScreen*` under `ReportQueue` or `ReportArchive`.
    WerReport,
    /// `MEMORY.DMP`, recorded by size and hash but not copied, since it is as large as the
    /// kernel's memory.
    MemoryDump,
}

impl ArchiveKind {
    /// The name the store keeps.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minidump => "minidump",
            Self::LiveKernelDump => "live_kernel_dump",
            Self::WerReport => "wer_report",
            Self::MemoryDump => "memory_dump",
        }
    }

    /// The kind the store's name `text` stands for.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Minidump,
            Self::LiveKernelDump,
            Self::WerReport,
            Self::MemoryDump,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == text)
    }

    /// Whether the debugger analyzes a copy of this kind: the small and live kernel dumps.
    #[must_use]
    pub fn is_analyzed(self) -> bool {
        matches!(self, Self::Minidump | Self::LiveKernelDump)
    }
}

impl Display for ArchiveKind {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Minidump => "small dump",
            Self::LiveKernelDump => "live kernel dump",
            Self::WerReport => "error report file",
            Self::MemoryDump => "MEMORY.DMP",
        })
    }
}
