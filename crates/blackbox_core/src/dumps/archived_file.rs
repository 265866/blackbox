use std::fmt::{self, Display, Formatter};

use crate::byte_size::ByteSize;
use crate::dumps::archive_kind::ArchiveKind;
use crate::dumps::dump_analysis::DumpAnalysis;
use crate::time_zone::TimeZone;
use crate::utc_micros::UtcMicros;

/// A file the archive knows: copied into it, or for `MEMORY.DMP` and files past the size limit,
/// recorded by size and hash alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedFile {
    /// Its row.
    pub id: i64,
    /// What it is.
    pub kind: ArchiveKind,
    /// Where Windows kept it when it was first seen.
    pub source: String,
    /// Where the copy is, relative to the archive folder, or `None` when there is none.
    pub stored: Option<String>,
    /// Its size in bytes.
    pub size: u64,
    /// When Windows last wrote it.
    pub modified: UtcMicros,
    /// The SHA-256 of its contents, or of its first [`hashed_bytes`](Self::hashed_bytes).
    pub hash: String,
    /// How many bytes from its start `hash` covers, when that isn't the whole file.
    pub hashed_bytes: Option<u64>,
    /// Why there is no copy, such as the size limit or the archive's budget.
    pub note: Option<String>,
    /// What the debugger found in it, or why it found nothing, once it ran.
    pub analysis: Option<AnalysisResult>,
}

/// What a debugger run on a dump gave.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "one result is made per dump and moved once into the store, so the size of the \
              failed variant costs nothing worth a box"
)]
pub enum AnalysisResult {
    /// The fields of its `!analyze -v`.
    Analyzed(DumpAnalysis),
    /// Why there is none: the debugger timed out, failed, or printed no analysis.
    Failed(String),
}

/// A file found in Windows' folders, ready for the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewArchivedFile {
    /// What it is.
    pub kind: ArchiveKind,
    /// Where Windows keeps it.
    pub source: String,
    /// Where the copy is, relative to the archive folder, or `None`.
    pub stored: Option<String>,
    /// Its size in bytes.
    pub size: u64,
    /// When Windows last wrote it.
    pub modified: UtcMicros,
    /// The SHA-256 of its contents or of their start.
    pub hash: String,
    /// How many bytes `hash` covers, when not the whole file.
    pub hashed_bytes: Option<u64>,
    /// Why there is no copy.
    pub note: Option<String>,
}

/// A copied dump the debugger hasn't analyzed yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingAnalysis {
    /// The archived file's row.
    pub file: i64,
    /// Where the copy is, relative to the archive folder.
    pub stored: String,
}

/// A copy to delete to bring the archive within its budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvictedCopy {
    /// The archived file's row.
    pub file: i64,
    /// Where the copy is, relative to the archive folder.
    pub stored: String,
    /// Its size in bytes.
    pub size: u64,
}

/// An archived file as `show` prints it, at the times of a time zone.
#[derive(Debug, Clone, Copy)]
pub struct ArchivedFileLine<'file> {
    /// The file.
    pub file: &'file ArchivedFile,
    /// The clock to show its time on.
    pub zone: &'file dyn TimeZone,
}

impl Display for ArchivedFileLine<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let file = self.file;
        let prefix = match file.hashed_bytes {
            Some(bytes) => format!(" of its first {}", ByteSize(bytes)),
            None => String::new(),
        };
        writeln!(
            f,
            "  {} {}, {}, written {}",
            file.kind,
            file.source,
            ByteSize(file.size),
            file.modified.local_in(self.zone)
        )?;
        writeln!(f, "    SHA-256{prefix}: {}", file.hash)?;
        match (&file.stored, &file.note) {
            (Some(stored), _) => writeln!(f, "    Copy: archive\\{stored}")?,
            (None, Some(note)) => writeln!(f, "    Not copied: {note}")?,
            (None, None) => writeln!(f, "    Not copied")?,
        }
        match &file.analysis {
            Some(AnalysisResult::Analyzed(analysis)) => {
                writeln!(f, "    Analysis:")?;
                for line in analysis.to_string().lines() {
                    writeln!(f, "      {line}")?;
                }
            }
            Some(AnalysisResult::Failed(reason)) => writeln!(f, "    Analysis failed: {reason}")?,
            None if file
                .stored
                .as_deref()
                .is_some_and(|stored| stored.to_ascii_lowercase().ends_with(".dmp")) =>
            {
                writeln!(f, "    Analysis: not run yet")?;
            }
            None => {}
        }
        Ok(())
    }
}

/// What storing an archived file did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// It was new, and got this row.
    New(i64),
    /// A file with its hash was stored already, at this row, so its copy isn't needed.
    Duplicate(i64),
}

impl Recorded {
    /// The archived file's row.
    #[must_use]
    pub fn id(self) -> i64 {
        match self {
            Self::New(id) | Self::Duplicate(id) => id,
        }
    }
}
