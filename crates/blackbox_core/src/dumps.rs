//! The crash archive and dump analysis: copies of the dumps and error reports Windows keeps,
//! deduplicated by their contents within a size budget, and the fields of the debugger's
//! `!analyze -v` on each dump, read from its text without a table of what codes mean.
//!
//! The file system work here is plain reading and copying; finding Windows' folders, checking
//! owners and running the debugger are `blackbox_win`'s.

mod archive_kind;
mod archive_pass;
mod archive_scan;
mod archived_file;
mod copied_file;
mod dump_analysis;

#[cfg(test)]
mod tests;

pub use archive_kind::ArchiveKind;
pub use archive_pass::{ARCHIVE_BUDGET, ArchiveLimits, ArchivePass, HASHED_START, LARGEST_COPY};
pub use archive_scan::{ArchiveCandidate, ArchiveScan, ArchiveSource, ScanProblem};
pub use archived_file::{
    AnalysisResult, ArchivedFile, ArchivedFileLine, EvictedCopy, NewArchivedFile, PendingAnalysis,
    Recorded,
};
pub use copied_file::{CopiedFile, Hashed};
pub use dump_analysis::{DumpAnalysis, NoAnalysis, TOP_FRAMES};
