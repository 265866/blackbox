use std::path::Path;
use std::{fs, io};

use crate::dumps::archive_kind::ArchiveKind;
use crate::dumps::archive_scan::{self, ArchiveCandidate, ScanProblem};
use crate::dumps::archived_file::{EvictedCopy, NewArchivedFile, Recorded};
use crate::dumps::copied_file::{CopiedFile, Hashed};
use crate::incidents::{Store, StoreError};
use crate::utc_micros::UtcMicros;

/// How much the archive's copies may take together: 2 GiB. The oldest copies go first past it.
pub const ARCHIVE_BUDGET: u64 = 2 << 30;

/// The largest file copied: 512 MiB, a quarter of the budget. A larger one, such as a full live
/// kernel dump, is recorded by its size and the hash of its start, as `MEMORY.DMP` is.
pub const LARGEST_COPY: u64 = 512 << 20;

/// How much of the start of a file that isn't copied is hashed: 64 MiB, which holds the dump's
/// header with its bug check and time, and takes well under a second to read.
pub const HASHED_START: u64 = 64 << 20;

/// What the archive may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveLimits {
    /// The most its copies may take together, in bytes.
    pub budget: u64,
    /// The largest file it copies, in bytes.
    pub largest_copy: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            budget: ARCHIVE_BUDGET,
            largest_copy: LARGEST_COPY,
        }
    }
}

/// What one pass over the files Windows keeps did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchivePass {
    /// The files copied, by where Windows keeps them.
    pub copied: Vec<String>,
    /// The files recorded by size and hash without a copy.
    pub recorded: Vec<String>,
    /// Files whose contents the archive held already.
    pub duplicates: usize,
    /// Files archived before and unchanged since.
    pub unchanged: usize,
    /// New links between archived files and incidents.
    pub linked: usize,
    /// The copies deleted to stay within the budget.
    pub evicted: Vec<EvictedCopy>,
    /// The files that couldn't be read or copied, and why.
    pub failures: Vec<ScanProblem>,
}

impl ArchivePass {
    /// Archives `candidates` into the folder `archive`, then links every archived file to its
    /// incidents and deletes the oldest copies past `limits.budget`. A file seen before with
    /// the same size and time is skipped without reading it, and a copy whose contents the
    /// archive holds already is deleted before it takes a name, and so is one of a file whose
    /// size or time changed since the scan, which Windows is still writing. A copy goes in a
    /// folder named for its report or the folder Windows keeps it in. Windows' files are only
    /// read, never changed or deleted. `stop` is asked between files, so a stop ends the pass early.
    ///
    /// # Errors
    ///
    /// Returns an error when the store fails; a file that can't be read or copied is a failure
    /// in the result, and the pass goes on.
    pub fn run(
        store: &mut Store,
        archive: &Path,
        candidates: &[ArchiveCandidate],
        limits: ArchiveLimits,
        now: UtcMicros,
        stop: &dyn Fn() -> bool,
    ) -> Result<Self, StoreError> {
        let mut pass = Self::default();
        remove_partials(archive);
        for candidate in candidates {
            if stop() {
                return Ok(pass);
            }
            let source = candidate.path.display().to_string();
            if store.knows_archive_source(&source, candidate.size, candidate.modified)? {
                pass.unchanged += 1;
                continue;
            }
            let copy =
                candidate.kind != ArchiveKind::MemoryDump && candidate.size <= limits.largest_copy;
            let outcome = if copy {
                pass.copy(store, archive, candidate, &source, now)
            } else {
                pass.record_only(store, candidate, &source, limits, now)
            };
            if let Err(error) = outcome {
                pass.failures.push(ScanProblem {
                    path: candidate.path.clone(),
                    error: error.to_string(),
                });
            }
        }
        pass.linked = store.link_archived_files()?;
        for copy in store.copies_over_budget(limits.budget)? {
            match fs::remove_file(archive.join(&copy.stored)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    pass.failures.push(ScanProblem {
                        path: archive.join(&copy.stored),
                        error: format!(
                            "the copy couldn't be deleted to stay within the budget: {error}"
                        ),
                    });
                    continue;
                }
            }
            store.forget_copy(
                copy.file,
                &format!(
                    "its copy was deleted to keep the archive within {} MiB, oldest first",
                    limits.budget >> 20
                ),
            )?;
            pass.evicted.push(copy);
        }
        Ok(pass)
    }

    fn copy(
        &mut self,
        store: &mut Store,
        archive: &Path,
        candidate: &ArchiveCandidate,
        source: &str,
        now: UtcMicros,
    ) -> Result<(), CopyError> {
        let folder = safe_name(&candidate.folder);
        let name = candidate.path.file_name().map_or_else(
            || "file".to_owned(),
            |name| safe_name(&name.to_string_lossy()),
        );
        let copied = CopiedFile::copy(&candidate.path, &archive.join(&folder), &name)?;
        let now_on_disk = fs::symlink_metadata(&candidate.path);
        let unchanged = copied.size == candidate.size
            && now_on_disk.as_ref().is_ok_and(|metadata| {
                metadata.len() == candidate.size
                    && archive_scan::modified(metadata) == candidate.modified
            });
        if !unchanged {
            remove_copy(&copied.path);
            return Err(CopyError::Io(io::Error::other(
                "it changed while it was copied, so a later pass takes it once Windows finishes it",
            )));
        }
        let stored = if store.knows_archived_hash(&copied.hash)? {
            remove_copy(&copied.path);
            None
        } else {
            copied
                .finish()?
                .file_name()
                .map(|stored| format!("{folder}\\{}", stored.to_string_lossy()))
        };
        let recorded = store.record_archived(
            &NewArchivedFile {
                kind: candidate.kind,
                source: source.to_owned(),
                stored: stored.clone(),
                size: copied.size,
                modified: candidate.modified,
                hash: copied.hash,
                hashed_bytes: None,
                note: None,
            },
            now,
        );
        match recorded {
            Ok(Recorded::New(_)) => self.copied.push(source.to_owned()),
            Ok(Recorded::Duplicate(_)) => self.duplicates += 1,
            Err(error) => {
                if let Some(stored) = stored {
                    remove_copy(&archive.join(stored));
                }
                return Err(error.into());
            }
        }
        Ok(())
    }

    fn record_only(
        &mut self,
        store: &mut Store,
        candidate: &ArchiveCandidate,
        source: &str,
        limits: ArchiveLimits,
        now: UtcMicros,
    ) -> Result<(), CopyError> {
        let Hashed {
            hash,
            bytes: hashed,
        } = CopiedFile::hash_prefix(&candidate.path, HASHED_START)?;
        let note = if candidate.kind == ArchiveKind::MemoryDump {
            "MEMORY.DMP is as large as the kernel's memory, so only its size and hash are kept"
                .to_owned()
        } else {
            format!(
                "it is larger than the {} MiB a copy may be",
                limits.largest_copy >> 20
            )
        };
        let recorded = store.record_archived(
            &NewArchivedFile {
                kind: candidate.kind,
                source: source.to_owned(),
                stored: None,
                size: candidate.size,
                modified: candidate.modified,
                hash,
                hashed_bytes: (hashed < candidate.size).then_some(hashed),
                note: Some(note),
            },
            now,
        )?;
        match recorded {
            Recorded::New(_) => self.recorded.push(source.to_owned()),
            Recorded::Duplicate(_) => self.duplicates += 1,
        }
        Ok(())
    }
}

/// Why a file couldn't be archived.
#[must_use]
#[derive(Debug, thiserror::Error)]
enum CopyError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Store(#[from] StoreError),
}

/// `name` with the characters a folder or file name can't hold replaced, and never `.` or `..`.
fn safe_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|character| match character {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other if other.is_control() => '_',
            other => other,
        })
        .collect();
    match safe.trim_matches('.') {
        "" => "unnamed".to_owned(),
        _ => safe,
    }
}

fn remove_copy(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        tracing::warn!(path = %path.display(), %error, "a copy couldn't be deleted");
    }
}

/// Removes the `.partial` files a pass that a crash cut short left in the archive's folders.
fn remove_partials(archive: &Path) {
    let Ok(folders) = fs::read_dir(archive) else {
        return;
    };
    for folder in folders.flatten() {
        if !folder.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Ok(files) = fs::read_dir(folder.path()) else {
            continue;
        };
        for file in files.flatten() {
            let partial = file
                .path()
                .extension()
                .is_some_and(|extension| extension == "partial");
            if partial && let Err(error) = fs::remove_file(file.path()) {
                tracing::warn!(path = %file.path().display(), %error, "a partial copy stays");
            }
        }
    }
}
