use std::path::Path;

use rusqlite::{Connection, Row, params};

use crate::decode::{EventMessage, EventRecord};
use crate::dumps::{
    AnalysisResult, ArchiveKind, ArchivedFile, DumpAnalysis, EvictedCopy, NewArchivedFile,
    PendingAnalysis, Recorded,
};
use crate::incidents::incident::Incident;
use crate::incidents::store::{SETTLE, Store};
use crate::incidents::store_error::StoreError;
use crate::utc_micros::UtcMicros;

/// Version 2 adds the crash archive: the files copied or recorded, the paths Windows kept them
/// at, which incidents they belong to, and what the debugger found in each dump.
pub(super) const SCHEMA_V2: &str = "CREATE TABLE archived_files (
        id INTEGER PRIMARY KEY,
        kind TEXT NOT NULL,
        hash TEXT NOT NULL UNIQUE,
        hashed_bytes INTEGER,
        size INTEGER NOT NULL,
        modified_us INTEGER NOT NULL,
        source_path TEXT NOT NULL,
        stored_path TEXT,
        note TEXT,
        archived_us INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE archive_sources (
        source_path TEXT PRIMARY KEY COLLATE NOCASE,
        size INTEGER NOT NULL,
        modified_us INTEGER NOT NULL,
        file_id INTEGER NOT NULL REFERENCES archived_files (id) ON DELETE CASCADE
    ) STRICT;
    CREATE INDEX archive_sources_by_file ON archive_sources (file_id);
    CREATE TABLE incident_files (
        incident_id INTEGER NOT NULL REFERENCES incidents (id) ON DELETE CASCADE,
        file_id INTEGER NOT NULL REFERENCES archived_files (id) ON DELETE CASCADE,
        PRIMARY KEY (incident_id, file_id)
    ) STRICT;
    CREATE INDEX incident_files_by_file ON incident_files (file_id);
    CREATE TABLE dump_analyses (
        file_id INTEGER PRIMARY KEY REFERENCES archived_files (id) ON DELETE CASCADE,
        analyzed_us INTEGER NOT NULL,
        debugger TEXT NOT NULL,
        error TEXT,
        bug_check_code TEXT,
        parameters TEXT,
        exception_code TEXT,
        failure_bucket TEXT,
        module TEXT,
        image TEXT,
        image_version TEXT,
        process TEXT,
        symbol TEXT,
        stack TEXT
    ) STRICT;";

/// The incident classes whose small dump or `MEMORY.DMP` an unnamed file written at the boot
/// after may be: the bug checks.
const BUG_CHECK_CLASSES: &str =
    "'bug_check_with_dump', 'bug_check_without_dump', 'manual_crash', 'power_button_bug_check'";

/// The columns [`read_file`] reads, in order, with the analysis joined in.
const FILE_COLUMNS: &str = "archived_files.id, kind, source_path, stored_path, size, modified_us, \
     hash, hashed_bytes, note, error, bug_check_code, parameters, exception_code, failure_bucket, \
     module, image, image_version, process, symbol, stack, dump_analyses.file_id";

impl Store {
    /// Whether the file at `source` was archived already as it is now, by its size and time,
    /// so it isn't read again.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails or the database predates the archive.
    pub fn knows_archive_source(
        &self,
        source: &str,
        size: u64,
        modified: UtcMicros,
    ) -> Result<bool, StoreError> {
        self.require_archive()?;
        self.connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM archive_sources WHERE source_path = ?1 \
                 AND size = ?2 AND modified_us = ?3)",
                params![normalize(source), to_i64(size), modified.micros()],
                |row| row.get(0),
            )
            .map_err(StoreError::sqlite("looking up an archived file"))
    }

    /// The incident a file Windows keeps at `source`, of `kind` and written at `modified`,
    /// belongs to, as [`link_archived_files`](Self::link_archived_files) finds it, so its copy
    /// can go in that incident's folder.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn incident_for_source(
        &self,
        source: &str,
        kind: ArchiveKind,
        modified: UtcMicros,
    ) -> Result<Option<i64>, StoreError> {
        let action = "matching a file to its incident";
        let named = NamedPaths::load(&self.connection).map_err(StoreError::sqlite(action))?;
        let incidents = incidents_of(&self.connection, &named, &normalize(source), kind, modified)
            .map_err(StoreError::sqlite(action))?;
        Ok(incidents.first().copied())
    }

    /// Stores `file` as archived at `now`, or, when a file with its hash is stored already,
    /// records `file`'s path as another place of that one. Either way the path's size and time
    /// are kept, so it isn't read again until it changes.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn record_archived(
        &mut self,
        file: &NewArchivedFile,
        now: UtcMicros,
    ) -> Result<Recorded, StoreError> {
        use rusqlite::OptionalExtension as _;

        self.require_archive()?;
        let action = "storing an archived file";
        let transaction = self
            .connection
            .transaction()
            .map_err(StoreError::sqlite(action))?;
        let known: Option<i64> = transaction
            .query_row(
                "SELECT id FROM archived_files WHERE hash = ?1",
                params![file.hash],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::sqlite(action))?;
        let recorded = if let Some(id) = known {
            Recorded::Duplicate(id)
        } else {
            transaction
                .execute(
                    "INSERT INTO archived_files (kind, hash, hashed_bytes, size, modified_us, \
                     source_path, stored_path, note, archived_us) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        file.kind.as_str(),
                        file.hash,
                        file.hashed_bytes.map(to_i64),
                        to_i64(file.size),
                        file.modified.micros(),
                        file.source,
                        file.stored,
                        file.note,
                        now.micros()
                    ],
                )
                .map_err(StoreError::sqlite(action))?;
            Recorded::New(transaction.last_insert_rowid())
        };
        transaction
            .execute(
                "INSERT INTO archive_sources (source_path, size, modified_us, file_id) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT (source_path) DO UPDATE SET \
                 size = excluded.size, modified_us = excluded.modified_us, \
                 file_id = excluded.file_id",
                params![
                    normalize(&file.source),
                    to_i64(file.size),
                    file.modified.micros(),
                    recorded.id()
                ],
            )
            .and_then(|_| transaction.commit())
            .map_err(StoreError::sqlite(action))?;
        Ok(recorded)
    }

    /// Links every archived file to the incidents it belongs to, and returns how many links are
    /// new. A file belongs to the incidents holding a Windows Error Reporting or `BugCheck`
    /// event that names it: by its path in `AttachedFiles` or `BugCheck` 1001's dump path, or by
    /// its report folder, whose name `StorePath` ends with, whether the folder is still queued
    /// or archived since. A small dump or `MEMORY.DMP` no event names belongs to the bug check
    /// whose next boot started at most [`SETTLE`] before Windows wrote it.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn link_archived_files(&mut self) -> Result<usize, StoreError> {
        self.require_archive()?;
        let action = "linking archived files to incidents";
        let transaction = self
            .connection
            .transaction()
            .map_err(StoreError::sqlite(action))?;
        let named = NamedPaths::load(&transaction).map_err(StoreError::sqlite(action))?;
        let sources: Vec<SourceRow> = {
            let mut statement = transaction
                .prepare(
                    "SELECT archive_sources.source_path, archive_sources.file_id, kind, \
                     archive_sources.modified_us FROM archive_sources \
                     JOIN archived_files ON archived_files.id = archive_sources.file_id",
                )
                .map_err(StoreError::sqlite(action))?;
            let rows: Result<Vec<SourceRow>, rusqlite::Error> = statement
                .query_map([], SourceRow::read)
                .and_then(Iterator::collect);
            rows.map_err(StoreError::sqlite(action))?
        };
        let mut added = 0;
        for source in sources {
            let Some(kind) = ArchiveKind::parse(&source.kind) else {
                continue;
            };
            let incidents = incidents_of(
                &transaction,
                &named,
                &source.path,
                kind,
                UtcMicros::from_micros(source.modified_us),
            )
            .map_err(StoreError::sqlite(action))?;
            for incident in incidents {
                added += transaction
                    .execute(
                        "INSERT OR IGNORE INTO incident_files (incident_id, file_id) \
                         VALUES (?1, ?2)",
                        params![incident, source.file],
                    )
                    .map_err(StoreError::sqlite(action))?;
            }
        }
        transaction.commit().map_err(StoreError::sqlite(action))?;
        Ok(added)
    }

    /// The copies to delete, oldest written first, for the newest copies to fit in `budget`
    /// bytes.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn copies_over_budget(&self, budget: u64) -> Result<Vec<EvictedCopy>, StoreError> {
        self.require_archive()?;
        let action = "listing archived copies";
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, stored_path, size FROM archived_files WHERE stored_path IS NOT NULL \
                 ORDER BY modified_us DESC, id DESC",
            )
            .map_err(StoreError::sqlite(action))?;
        let copies: Result<Vec<EvictedCopy>, rusqlite::Error> = statement
            .query_map([], |row| {
                Ok(EvictedCopy {
                    file: row.get(0)?,
                    stored: row.get(1)?,
                    size: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                })
            })
            .and_then(Iterator::collect);
        let mut total = 0_u64;
        let mut over = Vec::new();
        for copy in copies.map_err(StoreError::sqlite(action))? {
            total = total.saturating_add(copy.size);
            if total > budget {
                over.push(copy);
            }
        }
        over.reverse();
        Ok(over)
    }

    /// Records that the copy of `file` is gone, and why, keeping its hash and size.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn forget_copy(&mut self, file: i64, note: &str) -> Result<(), StoreError> {
        self.require_archive()?;
        self.connection
            .execute(
                "UPDATE archived_files SET stored_path = NULL, note = ?2 WHERE id = ?1",
                params![file, note],
            )
            .map(|_| ())
            .map_err(StoreError::sqlite("recording an evicted copy"))
    }

    /// The copied dumps the debugger hasn't analyzed, oldest first.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn pending_analyses(&self) -> Result<Vec<PendingAnalysis>, StoreError> {
        self.require_archive()?;
        let action = "listing dumps to analyze";
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, stored_path FROM archived_files WHERE stored_path IS NOT NULL \
                 AND kind IN ('minidump', 'live_kernel_dump') \
                 AND id NOT IN (SELECT file_id FROM dump_analyses) ORDER BY modified_us, id",
            )
            .map_err(StoreError::sqlite(action))?;
        let pending: Result<Vec<PendingAnalysis>, rusqlite::Error> = statement
            .query_map([], |row| {
                Ok(PendingAnalysis {
                    file: row.get(0)?,
                    stored: row.get(1)?,
                })
            })
            .and_then(Iterator::collect);
        pending.map_err(StoreError::sqlite(action))
    }

    /// Stores what `debugger` found in the dump of `file` at `now`.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn save_analysis(
        &mut self,
        file: i64,
        debugger: &str,
        result: &AnalysisResult,
        now: UtcMicros,
    ) -> Result<(), StoreError> {
        self.require_archive()?;
        let empty = DumpAnalysis::default();
        let (analysis, error) = match result {
            AnalysisResult::Analyzed(analysis) => (analysis, None),
            AnalysisResult::Failed(reason) => (&empty, Some(reason.as_str())),
        };
        self.connection
            .execute(
                "INSERT OR REPLACE INTO dump_analyses (file_id, analyzed_us, debugger, error, \
                 bug_check_code, parameters, exception_code, failure_bucket, module, image, \
                 image_version, process, symbol, stack) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    file,
                    now.micros(),
                    debugger,
                    error,
                    analysis.bug_check_code,
                    (!analysis.parameters.is_empty()).then(|| analysis.parameters.join(" ")),
                    analysis.exception_code,
                    analysis.failure_bucket,
                    analysis.module,
                    analysis.image,
                    analysis.image_version,
                    analysis.process,
                    analysis.symbol,
                    (!analysis.stack.is_empty()).then(|| analysis.stack.join("\n")),
                ],
            )
            .map(|_| ())
            .map_err(StoreError::sqlite("storing a dump analysis"))
    }

    /// The archived files of `incident`, small dumps first, with what the debugger found in
    /// them. A database from before the archive has none.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn incident_files(&self, incident: i64) -> Result<Vec<ArchivedFile>, StoreError> {
        files_of(&self.connection, self.version, incident)
            .map_err(StoreError::sqlite("reading an incident's archived files"))
    }

    /// Adds to `incident`'s fingerprint what the debugger found in its first analyzed dump, a
    /// small dump before a live one: the failure bucket, module and version, where they hold
    /// no address.
    pub(super) fn add_analysis_to(
        connection: &Connection,
        version: i64,
        incident: &mut Incident,
    ) -> rusqlite::Result<()> {
        let files = files_of(connection, version, incident.id)?;
        let analysis = files.iter().find_map(|file| match &file.analysis {
            Some(AnalysisResult::Analyzed(analysis)) => Some(analysis),
            Some(AnalysisResult::Failed(_)) | None => None,
        });
        if let Some(analysis) = analysis {
            for term in analysis.search_terms() {
                incident.fingerprint.search = format!("{} {term}", incident.fingerprint.search);
            }
            for part in analysis.grouping_parts() {
                incident.fingerprint.grouping_key =
                    format!("{}|{part}", incident.fingerprint.grouping_key);
            }
        }
        Ok(())
    }

    fn require_archive(&self) -> Result<(), StoreError> {
        if self.version >= 2 {
            Ok(())
        } else {
            Err(StoreError::NoArchive)
        }
    }
}

/// The archived files of `incident`, in a database at schema `version`.
fn files_of(
    connection: &Connection,
    version: i64,
    incident: i64,
) -> rusqlite::Result<Vec<ArchivedFile>> {
    if version < 2 {
        return Ok(Vec::new());
    }
    let mut statement = connection.prepare(&format!(
        "SELECT {FILE_COLUMNS} FROM incident_files \
         JOIN archived_files ON archived_files.id = incident_files.file_id \
         LEFT JOIN dump_analyses ON dump_analyses.file_id = archived_files.id \
         WHERE incident_id = ?1 \
         ORDER BY kind = 'minidump' DESC, kind = 'live_kernel_dump' DESC, modified_us, \
         archived_files.id"
    ))?;
    let files: rusqlite::Result<Vec<Option<ArchivedFile>>> = statement
        .query_map(params![incident], read_file)
        .and_then(Iterator::collect);
    Ok(files?.into_iter().flatten().collect())
}

/// An archived file's row with its analysis, or `None` for a kind no version wrote.
fn read_file(row: &Row<'_>) -> rusqlite::Result<Option<ArchivedFile>> {
    let kind: String = row.get(1)?;
    let Some(kind) = ArchiveKind::parse(&kind) else {
        return Ok(None);
    };
    let analyzed: Option<i64> = row.get(20)?;
    let error: Option<String> = row.get(9)?;
    let analysis = match (analyzed, error) {
        (None, _) => None,
        (Some(_), Some(error)) => Some(AnalysisResult::Failed(error)),
        (Some(_), None) => {
            let parameters: Option<String> = row.get(11)?;
            let stack: Option<String> = row.get(19)?;
            Some(AnalysisResult::Analyzed(DumpAnalysis {
                bug_check_code: row.get(10)?,
                parameters: parameters.map_or_else(Vec::new, |text| {
                    text.split(' ').map(str::to_owned).collect()
                }),
                exception_code: row.get(12)?,
                failure_bucket: row.get(13)?,
                module: row.get(14)?,
                image: row.get(15)?,
                image_version: row.get(16)?,
                process: row.get(17)?,
                symbol: row.get(18)?,
                stack: stack
                    .map_or_else(Vec::new, |text| text.lines().map(str::to_owned).collect()),
            }))
        }
    };
    Ok(Some(ArchivedFile {
        id: row.get(0)?,
        kind,
        source: row.get(2)?,
        stored: row.get(3)?,
        size: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
        modified: UtcMicros::from_micros(row.get(5)?),
        hash: row.get(6)?,
        hashed_bytes: row
            .get::<_, Option<i64>>(7)?
            .and_then(|bytes| u64::try_from(bytes).ok()),
        note: row.get(8)?,
        analysis,
    }))
}

/// An archived path's row.
#[derive(Debug)]
struct SourceRow {
    path: String,
    file: i64,
    kind: String,
    modified_us: i64,
}

impl SourceRow {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            path: row.get(0)?,
            file: row.get(1)?,
            kind: row.get(2)?,
            modified_us: row.get(3)?,
        })
    }
}

/// The paths and report folders the stored Windows Error Reporting and `BugCheck` events name,
/// each with the event's row.
#[derive(Debug, Default)]
struct NamedPaths {
    /// Normalized file paths.
    files: Vec<NamedPath>,
    /// Report folder names, in lower case.
    folders: Vec<NamedPath>,
}

/// A path or folder an event names.
#[derive(Debug)]
struct NamedPath {
    path: String,
    event: i64,
}

impl NamedPaths {
    fn load(connection: &Connection) -> rusqlite::Result<Self> {
        let mut statement = connection.prepare(
            "SELECT id, xml FROM events \
             WHERE kind IN ('bug_check', 'bug_check_report', 'kernel_live_dump')",
        )?;
        let mut rows = statement.query([])?;
        let mut named = Self::default();
        while let Some(row) = rows.next()? {
            let event: i64 = row.get(0)?;
            let xml: String = row.get(1)?;
            let Ok(record) = EventRecord::from_xml(&xml, EventMessage::Unavailable(String::new()))
            else {
                continue;
            };
            let attached = record.field("AttachedFiles").unwrap_or("");
            let dump = record.field("param2").unwrap_or("");
            for path in attached.lines().chain([dump]) {
                let path = normalize(path);
                if !path.is_empty() {
                    named.files.push(NamedPath { path, event });
                }
            }
            if let Some(folder) = record
                .field("StorePath")
                .map(normalize)
                .and_then(|store| store.rsplit('\\').next().map(str::to_owned))
                .filter(|folder| !folder.is_empty())
            {
                named.folders.push(NamedPath {
                    path: folder,
                    event,
                });
            }
        }
        Ok(named)
    }
}

/// The incidents the file at the normalized path `source` belongs to, as
/// [`Store::link_archived_files`] decides.
fn incidents_of(
    connection: &Connection,
    named: &NamedPaths,
    source: &str,
    kind: ArchiveKind,
    modified: UtcMicros,
) -> rusqlite::Result<Vec<i64>> {
    let folder = Path::new(source)
        .parent()
        .and_then(Path::file_name)
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let mut events: Vec<i64> = named
        .files
        .iter()
        .filter(|named| named.path == source)
        .chain(named.folders.iter().filter(|named| named.path == folder))
        .map(|named| named.event)
        .collect();
    events.sort_unstable();
    events.dedup();
    let mut incidents = Vec::new();
    let mut statement =
        connection.prepare("SELECT incident_id FROM incident_events WHERE event_id = ?1")?;
    for event in events {
        let found: rusqlite::Result<Vec<i64>> = statement
            .query_map(params![event], |row| row.get(0))
            .and_then(Iterator::collect);
        incidents.extend(found?);
    }
    if incidents.is_empty() && matches!(kind, ArchiveKind::Minidump | ArchiveKind::MemoryDump) {
        use rusqlite::OptionalExtension as _;

        let boot: Option<i64> = connection
            .query_row(
                &format!(
                    "SELECT id FROM incidents WHERE class IN ({BUG_CHECK_CLASSES}) \
                     AND boot_us <= ?1 AND boot_us > ?2 ORDER BY boot_us DESC LIMIT 1"
                ),
                params![modified.micros(), modified.minus(SETTLE).micros()],
                |row| row.get(0),
            )
            .optional()?;
        incidents.extend(boot);
    }
    incidents.sort_unstable();
    incidents.dedup();
    Ok(incidents)
}

/// `path` as the store compares paths: without the `\\?\` prefix, with backslashes, in lower
/// case.
fn normalize(path: &str) -> String {
    let path = path.trim();
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    path.replace('/', "\\").to_lowercase()
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
