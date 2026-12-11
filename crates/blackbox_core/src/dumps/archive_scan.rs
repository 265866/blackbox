use std::fs::{self, DirEntry, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::dumps::archive_kind::ArchiveKind;
use crate::utc_micros::UtcMicros;

/// The prefixes of the Windows Error Reporting folders of kernel reports, compared without
/// regard to case.
const KERNEL_REPORT_PREFIXES: [&str; 3] = ["kernel_", "livekernelevent", "bluescreen"];

/// A place Windows keeps crash evidence, and what to take from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveSource {
    /// What it holds.
    pub kind: ArchiveKind,
    /// The folder, or for [`ArchiveKind::MemoryDump`] the file.
    pub path: PathBuf,
}

/// A file found in an [`ArchiveSource`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveCandidate {
    /// What it is.
    pub kind: ArchiveKind,
    /// Where it is.
    pub path: PathBuf,
    /// Its size in bytes.
    pub size: u64,
    /// When it was last written.
    pub modified: UtcMicros,
    /// The folder it belongs to: the report folder's name for an error report's file, else the
    /// name of the folder it is in.
    pub folder: String,
}

/// A path the scan couldn't read, and why, such as access denied without elevation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanProblem {
    /// The folder or file.
    pub path: PathBuf,
    /// Why.
    pub error: String,
}

/// What a scan found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchiveScan {
    /// The files to archive.
    pub candidates: Vec<ArchiveCandidate>,
    /// What couldn't be read.
    pub problems: Vec<ScanProblem>,
    /// Files and folders left out because `trusted` refused their owner.
    pub untrusted: Vec<PathBuf>,
}

impl ArchiveScan {
    /// The files of every source: the `.dmp` files of a minidump folder; those of a live kernel
    /// report folder and of each folder in it; every file of each kernel report folder in a
    /// Windows Error Reporting folder; and the memory dump itself, when it is there. A link is
    /// never followed, and a missing source is no problem: Windows creates them on first use.
    ///
    /// `trusted` decides whether an error report folder or a file in one may be taken, by its
    /// owner: users can create folders under `ReportQueue` and `ReportArchive`, and a folder they
    /// made must not fill the archive or push real dumps out of it. Only administrators can write
    /// the minidump and live kernel report folders, so their files aren't asked about.
    pub fn of(sources: &[ArchiveSource], trusted: &dyn Fn(&Path) -> Result<bool, String>) -> Self {
        let mut scan = Self::default();
        for source in sources {
            match source.kind {
                ArchiveKind::MemoryDump => scan.memory_dump(&source.path),
                ArchiveKind::Minidump => scan.dumps_in(source.kind, &source.path, trusted),
                ArchiveKind::LiveKernelDump => {
                    scan.dumps_in(source.kind, &source.path, trusted);
                    for folder in scan.subfolders(&source.path, |_| true) {
                        scan.dumps_in(source.kind, &folder, trusted);
                    }
                }
                ArchiveKind::WerReport => {
                    let reports = scan.subfolders(&source.path, |name| {
                        let name = name.to_ascii_lowercase();
                        KERNEL_REPORT_PREFIXES
                            .iter()
                            .any(|prefix| name.starts_with(prefix))
                    });
                    for report in reports {
                        if scan.allowed(&report, trusted) {
                            scan.files_in(&report, trusted);
                        }
                    }
                }
            }
        }
        scan
    }

    fn problem(&mut self, path: &Path, error: &io::Error) {
        if self.problems.iter().any(|problem| problem.path == path) {
            return;
        }
        self.problems.push(ScanProblem {
            path: path.to_owned(),
            error: error.to_string(),
        });
    }

    fn allowed(&mut self, path: &Path, trusted: &dyn Fn(&Path) -> Result<bool, String>) -> bool {
        match trusted(path) {
            Ok(true) => true,
            Ok(false) => {
                self.untrusted.push(path.to_owned());
                false
            }
            Err(error) => {
                self.problems.push(ScanProblem {
                    path: path.to_owned(),
                    error,
                });
                false
            }
        }
    }

    /// The entries of `folder`, or `None` when it is missing or can't be listed.
    fn entries(&mut self, folder: &Path) -> Option<Vec<DirEntry>> {
        match fs::read_dir(folder) {
            Ok(entries) => {
                let mut listed = Vec::new();
                for entry in entries {
                    match entry {
                        Ok(entry) => listed.push(entry),
                        Err(error) => self.problem(folder, &error),
                    }
                }
                listed.sort_by_key(DirEntry::file_name);
                Some(listed)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                self.problem(folder, &error);
                None
            }
        }
    }

    /// The folders in `folder`, not links, whose names `keep` accepts.
    fn subfolders(&mut self, folder: &Path, keep: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        let Some(entries) = self.entries(folder) else {
            return Vec::new();
        };
        entries
            .into_iter()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter(|entry| entry.file_name().to_str().is_some_and(&keep))
            .map(|entry| entry.path())
            .collect()
    }

    fn dumps_in(
        &mut self,
        kind: ArchiveKind,
        folder: &Path,
        trusted: &dyn Fn(&Path) -> Result<bool, String>,
    ) {
        self.take_files(kind, folder, trusted, |name| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("dmp"))
        });
    }

    fn files_in(&mut self, report: &Path, trusted: &dyn Fn(&Path) -> Result<bool, String>) {
        self.take_files(ArchiveKind::WerReport, report, trusted, |_| true);
    }

    fn take_files(
        &mut self,
        kind: ArchiveKind,
        folder: &Path,
        trusted: &dyn Fn(&Path) -> Result<bool, String>,
        keep: impl Fn(&str) -> bool,
    ) {
        let Some(entries) = self.entries(folder) else {
            return;
        };
        let folder_name = folder
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        for entry in entries {
            let path = entry.path();
            if !entry.file_name().to_str().is_some_and(&keep) {
                continue;
            }
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    self.problem(&path, &error);
                    continue;
                }
            };
            if !metadata.is_file() {
                continue;
            }
            if kind == ArchiveKind::WerReport && !self.allowed(&path, trusted) {
                continue;
            }
            self.candidates.push(ArchiveCandidate {
                kind,
                size: metadata.len(),
                modified: modified(&metadata),
                folder: folder_name.clone(),
                path,
            });
        }
    }

    fn memory_dump(&mut self, path: &Path) {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => self.candidates.push(ArchiveCandidate {
                kind: ArchiveKind::MemoryDump,
                path: path.to_owned(),
                size: metadata.len(),
                modified: modified(&metadata),
                folder: path
                    .parent()
                    .and_then(Path::file_name)
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            }),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => self.problem(path, &error),
        }
    }
}

/// When `metadata`'s file was last written, or the epoch when the file system doesn't say.
pub(crate) fn modified(metadata: &Metadata) -> UtcMicros {
    let micros = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|since| i64::try_from(since.as_micros()).ok())
        .unwrap_or(0);
    UtcMicros::from_micros(micros)
}
