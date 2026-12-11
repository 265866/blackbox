use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Row, Transaction, params};

use crate::channel::ChannelId;
use crate::decode::{EventMessage, EventRecord, Fingerprint};
use crate::incidents::boot_evidence::{BootEvidence, RecordingEnd, RecordingStop};
use crate::incidents::boot_verdict::{self, BootVerdict};
use crate::incidents::captured_event::CapturedEvent;
use crate::incidents::event_kind::EventKind;
use crate::incidents::incident::{Incident, IncidentDetail, PendingSamples, SnapshotChanges};
use crate::incidents::incident_class::IncidentClass;
use crate::incidents::span::Span;
use crate::incidents::store_error::StoreError;
use crate::incidents::stored_event::StoredEvent;
use crate::incidents::system_snapshot::{CPU_MICROCODE, CPU_SIGNATURE, SystemSnapshot};
use crate::mono_nanos::MonoNanos;
use crate::ring::{ByteCursor, ByteSink, Catalog};
use crate::sample::{Sample, SampleFrame, SampleReading};
use crate::utc_micros::UtcMicros;

/// How long events, incidents and snapshots are kept: a year, counted from an incident's last
/// event. Copied samples go with their incident.
pub const RETENTION: Duration = Duration::from_hours(365 * 24);

/// How long a failure Windows survived stays open for repeats: an event with the same class
/// and grouping key less than this after the incident's last event counts in it, so a storm of
/// identical events is one incident.
pub const REPEAT_WINDOW: Duration = Duration::from_mins(30);

/// How long after a boot its verdict may still change, as Windows logs `BugCheck` 1001 once it
/// has read the dump, which can be minutes after the boot.
pub const SETTLE: Duration = Duration::from_mins(30);

/// The minutes of samples before an incident that are copied from the ring.
pub const SAMPLE_WINDOW: Duration = Duration::from_mins(5);

/// How far back the ring reaches, about: an incident older than this when it is found gets no
/// copied samples, since the ring has overwritten them.
const RING_REACH: Duration = Duration::from_mins(30);

/// How many of an incident's events `detail` reads; a storm's others are counted.
const DETAIL_EVENTS: i64 = 50;

/// How far from a snapshot's boot time the boot's Kernel-General 12 event may be logged.
const BOOT_MATCH: Duration = Duration::from_mins(5);

/// The schema, one step per version. A database at version N runs the steps after N, in order,
/// in one transaction, and records the version reached in `PRAGMA user_version`.
const MIGRATIONS: [&str; 1] = [SCHEMA_V1];

/// Version 1: the captured events and their bookmarks, the system snapshots, the incidents
/// with their events and copied samples, and the boots already classified.
pub(crate) const SCHEMA_V1: &str = "CREATE TABLE bookmarks (
        channel TEXT PRIMARY KEY,
        xml TEXT NOT NULL
    ) STRICT;
    CREATE TABLE events (
        id INTEGER PRIMARY KEY,
        channel TEXT NOT NULL,
        record_id INTEGER NOT NULL,
        time_us INTEGER NOT NULL,
        provider TEXT NOT NULL,
        event_id INTEGER NOT NULL,
        level INTEGER NOT NULL,
        kind TEXT NOT NULL,
        report_id TEXT,
        summary TEXT NOT NULL,
        search TEXT NOT NULL,
        grouping_key TEXT NOT NULL,
        xml TEXT NOT NULL,
        UNIQUE (channel, record_id, time_us)
    ) STRICT;
    CREATE UNIQUE INDEX events_by_report ON events (report_id) WHERE report_id IS NOT NULL;
    CREATE INDEX events_by_time ON events (time_us);
    CREATE INDEX events_by_kind ON events (kind, time_us);
    CREATE TABLE snapshots (
        id INTEGER PRIMARY KEY,
        taken_us INTEGER NOT NULL,
        boot_us INTEGER
    ) STRICT;
    CREATE TABLE snapshot_items (
        snapshot_id INTEGER NOT NULL REFERENCES snapshots (id) ON DELETE CASCADE,
        key TEXT NOT NULL,
        value TEXT NOT NULL,
        PRIMARY KEY (snapshot_id, key)
    ) STRICT;
    CREATE TABLE incidents (
        id INTEGER PRIMARY KEY,
        class TEXT NOT NULL,
        first_us INTEGER NOT NULL,
        last_us INTEGER NOT NULL,
        count INTEGER NOT NULL,
        summary TEXT NOT NULL,
        search TEXT NOT NULL,
        grouping_key TEXT NOT NULL,
        reasons TEXT NOT NULL,
        origin TEXT UNIQUE,
        boot_us INTEGER,
        gap_us INTEGER,
        snapshot_id INTEGER REFERENCES snapshots (id) ON DELETE SET NULL,
        samples_until_us INTEGER
    ) STRICT;
    CREATE INDEX incidents_by_time ON incidents (first_us);
    CREATE INDEX incidents_by_key ON incidents (class, grouping_key, last_us);
    CREATE TABLE incident_events (
        incident_id INTEGER NOT NULL REFERENCES incidents (id) ON DELETE CASCADE,
        event_id INTEGER NOT NULL REFERENCES events (id) ON DELETE CASCADE,
        PRIMARY KEY (incident_id, event_id)
    ) STRICT;
    CREATE INDEX incident_events_by_event ON incident_events (event_id);
    CREATE TABLE incident_samples (
        incident_id INTEGER PRIMARY KEY REFERENCES incidents (id) ON DELETE CASCADE,
        catalog BLOB,
        frames BLOB NOT NULL
    ) STRICT;
    CREATE TABLE boots (
        boot_us INTEGER PRIMARY KEY,
        class TEXT,
        settled INTEGER NOT NULL
    ) STRICT;";

/// The incident database, `blackbox.db` in the data directory: the events the recorder
/// captured, the incidents it made of them, the system snapshots, and the samples copied from
/// the ring for each incident.
#[derive(Debug)]
pub struct Store {
    connection: Connection,
}

/// What a command does with the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreAccess {
    /// The recorder: creates the database, upgrades its schema and writes it.
    Write,
    /// `incidents` and `show`: reads a database the recorder created, without changing it.
    Read,
}

/// What one boot pass knows besides the store: how the recorder's session before this one
/// ended, when the running Windows session started, and the time now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootPass {
    /// How the recorder's previous session ended, from the ring.
    pub recording: Option<RecordingEnd>,
    /// When the running Windows session started.
    pub current_boot: Option<UtcMicros>,
    /// The time now.
    pub now: UtcMicros,
}

impl Store {
    /// Opens the database at `path` for `access`. A writer creates it if it is missing and
    /// brings its schema up to date; a reader refuses a missing database or an older schema.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` can't open the file or run the schema steps, or the schema
    /// is newer than this build knows.
    pub fn open(path: &Path, access: StoreAccess) -> Result<Self, StoreError> {
        Self::open_with(path, access, &MIGRATIONS)
    }

    /// Opens the database at `path` for `access` with the schema `steps`, so a test can add
    /// a later step.
    pub(crate) fn open_with(
        path: &Path,
        access: StoreAccess,
        steps: &[&str],
    ) -> Result<Self, StoreError> {
        if access == StoreAccess::Read && !path.exists() {
            return Err(StoreError::Missing {
                path: path.display().to_string(),
            });
        }
        let flags = match access {
            StoreAccess::Write => OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
            StoreAccess::Read => OpenFlags::SQLITE_OPEN_READ_ONLY,
        } | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let connection = Connection::open_with_flags(path, flags)
            .map_err(StoreError::sqlite("opening the database"))?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .and_then(|()| connection.pragma_update(None, "foreign_keys", true))
            .map_err(StoreError::sqlite("setting up the connection"))?;
        let mut store = Self { connection };
        store.migrate(access, steps)?;
        Ok(store)
    }

    /// The schema version the database is at.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` can't read it.
    pub fn schema_version(&self) -> Result<i64, StoreError> {
        self.connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(StoreError::sqlite("reading the schema version"))
    }

    fn migrate(&mut self, access: StoreAccess, steps: &[&str]) -> Result<(), StoreError> {
        let found = self.schema_version()?;
        let supported = i64::try_from(steps.len()).unwrap_or(i64::MAX);
        if found > supported {
            return Err(StoreError::NewerSchema { found, supported });
        }
        if found == supported {
            return Ok(());
        }
        if access == StoreAccess::Read {
            return Err(StoreError::OlderSchema { found, supported });
        }
        let action = "upgrading the schema";
        let transaction = self
            .connection
            .transaction()
            .map_err(StoreError::sqlite(action))?;
        for step in steps.iter().skip(usize::try_from(found).unwrap_or(0)) {
            transaction
                .execute_batch(step)
                .map_err(StoreError::sqlite(action))?;
        }
        transaction
            .pragma_update(None, "user_version", supported)
            .and_then(|()| transaction.commit())
            .map_err(StoreError::sqlite(action))
    }

    /// The bookmark saved for `channel`, as `EvtRender` writes one.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn bookmark(&self, channel: &str) -> Result<Option<String>, StoreError> {
        use rusqlite::OptionalExtension as _;

        self.connection
            .query_row(
                "SELECT xml FROM bookmarks WHERE channel = ?1",
                params![channel],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::sqlite("reading a bookmark"))
    }

    /// Whether an event of the Windows Error Reporting report `report_id` is already stored.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn knows_report(&self, report_id: &str) -> Result<bool, StoreError> {
        self.connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM events WHERE report_id = ?1)",
                params![report_id],
                |row| row.get(0),
            )
            .map_err(StoreError::sqlite("looking up a report"))
    }

    /// Stores `events` from `channel` and its new `bookmark` in one transaction, and returns the
    /// rows of the events that weren't stored before, oldest first. An event already stored,
    /// by its channel, record number and time, or by its report for a Windows Error Reporting
    /// event, is skipped, so reading events again after a crash stores nothing twice.
    ///
    /// Each event's grouping key gets the processor signature and microcode of the snapshot of
    /// the Windows session it happened in, when one was taken.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails; nothing is stored then.
    pub fn insert_events(
        &mut self,
        channel: &str,
        events: &[CapturedEvent],
        bookmark: Option<&str>,
    ) -> Result<Vec<i64>, StoreError> {
        let action = "storing captured events";
        let transaction = self
            .connection
            .transaction()
            .map_err(StoreError::sqlite(action))?;
        let mut inserted = Vec::new();
        for event in events {
            let processor = session_processor(&transaction, event.record.time)
                .map_err(StoreError::sqlite(action))?;
            let fingerprint = event.fingerprint.in_session(
                processor.signature.as_deref(),
                processor.microcode.as_deref(),
            );
            let changed = transaction
                .execute(
                    "INSERT OR IGNORE INTO events (channel, record_id, time_us, provider, \
                     event_id, level, kind, report_id, summary, search, grouping_key, xml) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        channel,
                        i64::try_from(event.record.record_id).unwrap_or(i64::MAX),
                        event.record.time.micros(),
                        event.record.provider,
                        event.record.event_id,
                        event.record.level,
                        event.kind.as_str(),
                        event.report_id,
                        event.summary,
                        fingerprint.search,
                        fingerprint.grouping_key,
                        event.xml,
                    ],
                )
                .map_err(StoreError::sqlite(action))?;
            if changed > 0 {
                inserted.push(transaction.last_insert_rowid());
            }
        }
        if let Some(bookmark) = bookmark {
            transaction
                .execute(
                    "INSERT INTO bookmarks (channel, xml) VALUES (?1, ?2) \
                     ON CONFLICT (channel) DO UPDATE SET xml = excluded.xml",
                    params![channel, bookmark],
                )
                .map_err(StoreError::sqlite(action))?;
        }
        transaction.commit().map_err(StoreError::sqlite(action))?;
        Ok(inserted)
    }

    /// Stores `snapshot` and returns its row.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn insert_snapshot(&mut self, snapshot: &SystemSnapshot) -> Result<i64, StoreError> {
        let action = "storing the system snapshot";
        let transaction = self
            .connection
            .transaction()
            .map_err(StoreError::sqlite(action))?;
        transaction
            .execute(
                "INSERT INTO snapshots (taken_us, boot_us) VALUES (?1, ?2)",
                params![
                    snapshot.taken.micros(),
                    snapshot.boot.map(UtcMicros::micros)
                ],
            )
            .map_err(StoreError::sqlite(action))?;
        let id = transaction.last_insert_rowid();
        for (key, value) in &snapshot.items {
            transaction
                .execute(
                    "INSERT INTO snapshot_items (snapshot_id, key, value) VALUES (?1, ?2, ?3)",
                    params![id, key, value],
                )
                .map_err(StoreError::sqlite(action))?;
        }
        transaction.commit().map_err(StoreError::sqlite(action))?;
        Ok(id)
    }

    /// Makes incidents of the failures Windows survived among the events at rows `ids`, oldest
    /// first: an event joins the open incident of its class and grouping key whose last event
    /// is less than [`REPEAT_WINDOW`] before it, and otherwise starts a new one. Returns the
    /// rows of the incidents started.
    ///
    /// A new incident found within the ring's reach of `now` is marked for its samples to be
    /// copied.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn group_live_events(
        &mut self,
        ids: &[i64],
        now: UtcMicros,
    ) -> Result<Vec<i64>, StoreError> {
        let action = "grouping events into incidents";
        let transaction = self
            .connection
            .transaction()
            .map_err(StoreError::sqlite(action))?;
        let mut started = Vec::new();
        for &id in ids {
            let event = load_event(&transaction, id)?;
            let Some(class) = IncidentClass::of_live_event(event.kind, event.record.level) else {
                continue;
            };
            if let Some(new) =
                group_one(&transaction, &event, class, now).map_err(StoreError::sqlite(action))?
            {
                started.push(new);
            }
        }
        transaction.commit().map_err(StoreError::sqlite(action))?;
        Ok(started)
    }

    /// Classifies every boot not yet settled, by [`BootVerdict::classify`], and keeps one
    /// incident per unexpected end, replaced as late evidence arrives until the boot is
    /// [`SETTLE`] old. When the recorder's previous session stopped without its marker after
    /// the running Windows session started, Windows didn't restart, and that becomes a
    /// [`IncidentClass::RecorderStopped`] incident instead. Returns the rows of the incidents
    /// made or replaced.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails or a stored event doesn't read.
    pub fn classify_boots(&mut self, pass: &BootPass) -> Result<Vec<i64>, StoreError> {
        let action = "classifying boots";
        let transaction = self
            .connection
            .transaction()
            .map_err(StoreError::sqlite(action))?;
        let mut changed = Vec::new();
        let mut recording = pass.recording;
        if let (Some(end), Some(boot)) = (pass.recording, pass.current_boot)
            && end.stop == RecordingStop::Unclean
            && let Some(last) = end.last_sample
            && last >= boot
        {
            recording = None;
            changed.push(
                recorder_stopped(&transaction, last, boot, pass.now)
                    .map_err(StoreError::sqlite(action))?,
            );
        }
        let boots = boot_starts(&transaction).map_err(StoreError::sqlite(action))?;
        for (index, &boot) in boots.iter().enumerate() {
            if is_settled(&transaction, boot).map_err(StoreError::sqlite(action))? {
                continue;
            }
            let previous = index
                .checked_sub(1)
                .and_then(|previous| boots.get(previous))
                .copied()
                .unwrap_or(UtcMicros::from_micros(i64::MIN));
            let next = boots.get(index + 1).copied();
            let head_end = next.map_or(boot.plus(SETTLE), |next| next.min(boot.plus(SETTLE)));
            let before = events_between(&transaction, previous, boot)?;
            let after = events_between(&transaction, boot, head_end)?;
            let ring = recording.filter(|end| {
                end.last_sample
                    .is_some_and(|last| (previous..boot).contains(&last))
            });
            let verdict = BootVerdict::classify(&BootEvidence {
                boot,
                before: &before,
                after: &after,
                recording: ring,
            });
            let settled = next.is_some() || pass.now >= boot.plus(SETTLE);
            if let Some(id) = save_boot(&transaction, boot, verdict.as_ref(), ring, settled)
                .map_err(StoreError::sqlite(action))?
            {
                changed.push(id);
            }
        }
        transaction.commit().map_err(StoreError::sqlite(action))?;
        Ok(changed)
    }

    /// The incidents whose samples are still to be copied from the ring.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn pending_samples(&self) -> Result<Vec<PendingSamples>, StoreError> {
        let action = "listing pending sample copies";
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, samples_until_us FROM incidents WHERE samples_until_us IS NOT NULL \
                 ORDER BY id",
            )
            .map_err(StoreError::sqlite(action))?;
        let pending: Result<Vec<PendingSamples>, rusqlite::Error> = statement
            .query_map([], |row| {
                Ok(PendingSamples {
                    incident: row.get(0)?,
                    until: UtcMicros::from_micros(row.get(1)?),
                })
            })
            .and_then(Iterator::collect);
        pending.map_err(StoreError::sqlite(action))
    }

    /// Stores `frames`, named by `catalog`, as the samples of `incident`, and marks its copy
    /// done.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn attach_samples(
        &mut self,
        incident: i64,
        catalog: Option<&Catalog>,
        frames: &[SampleFrame],
    ) -> Result<(), StoreError> {
        let action = "storing copied samples";
        let transaction = self
            .connection
            .transaction()
            .map_err(StoreError::sqlite(action))?;
        transaction
            .execute(
                "INSERT OR REPLACE INTO incident_samples (incident_id, catalog, frames) \
                 VALUES (?1, ?2, ?3)",
                params![
                    incident,
                    catalog.map(Catalog::encode),
                    encode_frames(frames)
                ],
            )
            .and_then(|_| {
                transaction.execute(
                    "UPDATE incidents SET samples_until_us = NULL WHERE id = ?1",
                    params![incident],
                )
            })
            .map_err(StoreError::sqlite(action))?;
        transaction.commit().map_err(StoreError::sqlite(action))
    }

    /// Deletes what is older than [`RETENTION`] at `now`: incidents whose last event is, with
    /// their samples, then events and snapshots no remaining incident uses, keeping the newest
    /// snapshot. Returns the number of incidents deleted.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails.
    pub fn prune(&mut self, now: UtcMicros) -> Result<usize, StoreError> {
        let action = "deleting old history";
        let cutoff = now.minus(RETENTION).micros();
        let transaction = self
            .connection
            .transaction()
            .map_err(StoreError::sqlite(action))?;
        let incidents = transaction
            .execute("DELETE FROM incidents WHERE last_us < ?1", params![cutoff])
            .map_err(StoreError::sqlite(action))?;
        transaction
            .execute_batch(&format!(
                "DELETE FROM events WHERE time_us < {cutoff} \
                 AND id NOT IN (SELECT event_id FROM incident_events); \
                 DELETE FROM snapshots WHERE taken_us < {cutoff} \
                 AND id NOT IN (SELECT snapshot_id FROM incidents WHERE snapshot_id IS NOT NULL) \
                 AND id <> (SELECT max(id) FROM snapshots); \
                 DELETE FROM boots WHERE boot_us < {cutoff};"
            ))
            .and_then(|()| transaction.commit())
            .map_err(StoreError::sqlite(action))?;
        Ok(incidents)
    }

    /// The incidents that happened at `since` or later, or all of them, oldest first.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails or a stored value doesn't read.
    pub fn incidents(&self, since: Option<UtcMicros>) -> Result<Vec<Incident>, StoreError> {
        let action = "listing incidents";
        let mut statement = self
            .connection
            .prepare(&format!(
                "SELECT {INCIDENT_COLUMNS} FROM incidents WHERE last_us >= ?1 \
                 ORDER BY first_us, id"
            ))
            .map_err(StoreError::sqlite(action))?;
        let rows: Result<Vec<IncidentRow>, rusqlite::Error> = statement
            .query_map(
                params![since.map_or(i64::MIN, UtcMicros::micros)],
                IncidentRow::read,
            )
            .and_then(Iterator::collect);
        rows.map_err(StoreError::sqlite(action))?
            .into_iter()
            .map(IncidentRow::into_incident)
            .collect()
    }

    /// Everything about the incident `id`, or `None` when there is no such incident.
    ///
    /// # Errors
    ///
    /// Returns an error when `SQLite` fails or a stored value doesn't read.
    pub fn detail(&self, id: i64) -> Result<Option<IncidentDetail>, StoreError> {
        use rusqlite::OptionalExtension as _;

        let action = "reading an incident";
        let row = self
            .connection
            .query_row(
                &format!("SELECT {INCIDENT_COLUMNS} FROM incidents WHERE id = ?1"),
                params![id],
                IncidentRow::read,
            )
            .optional()
            .map_err(StoreError::sqlite(action))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let snapshot_id = row.snapshot_id;
        let first = row.first_us;
        let incident = row.into_incident()?;
        let mut statement = self
            .connection
            .prepare(
                "SELECT events.id FROM incident_events JOIN events ON events.id = incident_events.event_id \
                 WHERE incident_id = ?1 ORDER BY events.time_us, events.id LIMIT ?2",
            )
            .map_err(StoreError::sqlite(action))?;
        let ids: Result<Vec<i64>, rusqlite::Error> = statement
            .query_map(params![id, DETAIL_EVENTS], |row| row.get(0))
            .and_then(Iterator::collect);
        let ids = ids.map_err(StoreError::sqlite(action))?;
        let total: i64 = self
            .connection
            .query_row(
                "SELECT count(*) FROM incident_events WHERE incident_id = ?1",
                params![id],
                |row| row.get(0),
            )
            .map_err(StoreError::sqlite(action))?;
        let mut events = Vec::with_capacity(ids.len());
        for event in &ids {
            events.push(load_event(&self.connection, *event)?);
        }
        let snapshot = snapshot_id
            .map(|snapshot| load_snapshot(&self.connection, snapshot))
            .transpose()
            .map_err(StoreError::sqlite(action))?;
        let changes = match &snapshot {
            Some(snapshot) => changes_since_earlier(&self.connection, id, first, snapshot)
                .map_err(StoreError::sqlite(action))?,
            None => None,
        };
        let samples = load_samples(&self.connection, id).map_err(StoreError::sqlite(action))?;
        Ok(Some(IncidentDetail {
            incident,
            more_events: u64::try_from(total - i64::try_from(ids.len()).unwrap_or(0)).unwrap_or(0),
            events,
            snapshot,
            changes,
            catalog: samples.catalog,
            frames: samples.frames,
        }))
    }
}

/// The columns [`IncidentRow::read`] reads, in order.
const INCIDENT_COLUMNS: &str = "id, class, first_us, last_us, count, summary, search, \
     grouping_key, reasons, boot_us, gap_us, snapshot_id";

/// An incident's row as `SQLite` gives it.
#[derive(Debug)]
struct IncidentRow {
    id: i64,
    class: String,
    first_us: i64,
    last_us: i64,
    count: i64,
    summary: String,
    search: String,
    grouping_key: String,
    reasons: String,
    boot_us: Option<i64>,
    gap_us: Option<i64>,
    snapshot_id: Option<i64>,
}

impl IncidentRow {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            class: row.get(1)?,
            first_us: row.get(2)?,
            last_us: row.get(3)?,
            count: row.get(4)?,
            summary: row.get(5)?,
            search: row.get(6)?,
            grouping_key: row.get(7)?,
            reasons: row.get(8)?,
            boot_us: row.get(9)?,
            gap_us: row.get(10)?,
            snapshot_id: row.get(11)?,
        })
    }

    fn into_incident(self) -> Result<Incident, StoreError> {
        let class = IncidentClass::parse(&self.class).ok_or(StoreError::Unreadable {
            what: "an incident class",
            value: self.class.clone(),
        })?;
        Ok(Incident {
            id: self.id,
            class,
            first: UtcMicros::from_micros(self.first_us),
            last: UtcMicros::from_micros(self.last_us),
            count: u64::try_from(self.count).unwrap_or(0),
            summary: self.summary,
            fingerprint: Fingerprint {
                search: self.search,
                grouping_key: self.grouping_key,
            },
            reasons: self.reasons.lines().map(str::to_owned).collect(),
            boot: self.boot_us.map(UtcMicros::from_micros),
            gap: self
                .gap_us
                .and_then(|gap| u64::try_from(gap).ok())
                .map(Duration::from_micros),
        })
    }
}

/// A Windows session's processor, from its snapshot.
#[derive(Debug, Default)]
struct Processor {
    signature: Option<String>,
    microcode: Option<String>,
}

/// A snapshot's row and the boot it was taken in.
#[derive(Debug, Clone, Copy)]
struct SnapshotRef {
    id: i64,
    time: i64,
}

/// The newest earlier incident with a snapshot, and that snapshot.
#[derive(Debug, Clone, Copy)]
struct EarlierSnapshot {
    incident: i64,
    snapshot: i64,
}

/// The snapshot taken in the Windows session that `at` falls in: the newest one whose boot is
/// before `at`, unless a later boot came between.
fn session_snapshot(connection: &Connection, at: UtcMicros) -> rusqlite::Result<Option<i64>> {
    use rusqlite::OptionalExtension as _;

    let slack = i64::try_from(BOOT_MATCH.as_micros()).unwrap_or(i64::MAX);
    let Some(found) = connection
        .query_row(
            "SELECT id, boot_us FROM snapshots WHERE boot_us IS NOT NULL AND boot_us <= ?1 \
             ORDER BY boot_us DESC, id DESC LIMIT 1",
            params![at.micros().saturating_add(slack)],
            |row| {
                Ok(SnapshotRef {
                    id: row.get(0)?,
                    time: row.get(1)?,
                })
            },
        )
        .optional()?
    else {
        return Ok(None);
    };
    let later_boot: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM events WHERE kind = 'kernel_started' \
         AND time_us > ?1 AND time_us <= ?2)",
        params![found.time.saturating_add(slack), at.micros()],
        |row| row.get(0),
    )?;
    Ok((!later_boot).then_some(found.id))
}

fn session_processor(connection: &Connection, at: UtcMicros) -> rusqlite::Result<Processor> {
    let Some(snapshot) = session_snapshot(connection, at)? else {
        return Ok(Processor::default());
    };
    let value = |key: &str| -> rusqlite::Result<Option<String>> {
        use rusqlite::OptionalExtension as _;

        connection
            .query_row(
                "SELECT value FROM snapshot_items WHERE snapshot_id = ?1 AND key = ?2",
                params![snapshot, key],
                |row| row.get(0),
            )
            .optional()
    };
    Ok(Processor {
        signature: value(CPU_SIGNATURE)?,
        microcode: value(CPU_MICROCODE)?,
    })
}

/// The stored event at row `id`, read again from its XML.
fn load_event(connection: &Connection, id: i64) -> Result<StoredEvent, StoreError> {
    let action = "reading an event";
    let row = connection
        .query_row(
            "SELECT kind, summary, search, grouping_key, xml, id FROM events WHERE id = ?1",
            params![id],
            EventRow::read,
        )
        .map_err(StoreError::sqlite(action))?;
    row.into_event()
}

/// The stored events logged from `from` up to `to`, oldest first.
fn events_between(
    connection: &Connection,
    from: UtcMicros,
    to: UtcMicros,
) -> Result<Vec<StoredEvent>, StoreError> {
    let action = "reading events";
    let mut statement = connection
        .prepare(
            "SELECT kind, summary, search, grouping_key, xml, id FROM events \
             WHERE time_us >= ?1 AND time_us < ?2 ORDER BY time_us, id",
        )
        .map_err(StoreError::sqlite(action))?;
    let rows: Result<Vec<EventRow>, rusqlite::Error> = statement
        .query_map(params![from.micros(), to.micros()], EventRow::read)
        .and_then(Iterator::collect);
    rows.map_err(StoreError::sqlite(action))?
        .into_iter()
        .map(EventRow::into_event)
        .collect()
}

/// An event's row as `SQLite` gives it.
#[derive(Debug)]
struct EventRow {
    kind: String,
    summary: String,
    search: String,
    grouping_key: String,
    xml: String,
    id: i64,
}

impl EventRow {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            kind: row.get(0)?,
            summary: row.get(1)?,
            search: row.get(2)?,
            grouping_key: row.get(3)?,
            xml: row.get(4)?,
            id: row.get(5)?,
        })
    }

    fn into_event(self) -> Result<StoredEvent, StoreError> {
        let kind = EventKind::parse(&self.kind).ok_or(StoreError::Unreadable {
            what: "an event kind",
            value: self.kind.clone(),
        })?;
        let record = EventRecord::from_xml(&self.xml, EventMessage::Unavailable(String::new()))
            .map_err(|error| StoreError::Unreadable {
                what: "an event's XML",
                value: error.to_string(),
            })?;
        Ok(StoredEvent {
            id: self.id,
            kind,
            record,
            summary: self.summary,
            fingerprint: Fingerprint {
                search: self.search,
                grouping_key: self.grouping_key,
            },
        })
    }
}

/// Counts `event` into the open incident of its class and grouping key, or starts one, and
/// returns the row of an incident it started.
fn group_one(
    transaction: &Transaction<'_>,
    event: &StoredEvent,
    class: IncidentClass,
    now: UtcMicros,
) -> rusqlite::Result<Option<i64>> {
    use rusqlite::OptionalExtension as _;

    let time = event.record.time;
    let open: Option<i64> = transaction
        .query_row(
            "SELECT id FROM incidents WHERE origin IS NULL AND class = ?1 AND grouping_key = ?2 \
             AND last_us >= ?3 AND first_us <= ?4 ORDER BY last_us DESC LIMIT 1",
            params![
                class.as_str(),
                event.fingerprint.grouping_key,
                time.minus(REPEAT_WINDOW).micros(),
                time.micros()
            ],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(incident) = open {
        transaction.execute(
            "UPDATE incidents SET count = count + 1, last_us = max(last_us, ?2) WHERE id = ?1",
            params![incident, time.micros()],
        )?;
        link(transaction, incident, event.id)?;
        return Ok(None);
    }
    let snapshot = session_snapshot(transaction, time)?;
    let samples_until = (time >= now.minus(RING_REACH)).then_some(time.micros());
    let reason = format!(
        "{} {} at {}: {}",
        event.record.provider,
        event.record.event_id,
        boot_verdict::utc_text(time),
        event.summary
    );
    transaction.execute(
        "INSERT INTO incidents (class, first_us, last_us, count, summary, search, grouping_key, \
         reasons, snapshot_id, samples_until_us) VALUES (?1, ?2, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            class.as_str(),
            time.micros(),
            event.summary,
            event.fingerprint.search,
            event.fingerprint.grouping_key,
            reason,
            snapshot,
            samples_until
        ],
    )?;
    let incident = transaction.last_insert_rowid();
    link(transaction, incident, event.id)?;
    Ok(Some(incident))
}

fn link(transaction: &Transaction<'_>, incident: i64, event: i64) -> rusqlite::Result<()> {
    transaction.execute(
        "INSERT OR IGNORE INTO incident_events (incident_id, event_id) VALUES (?1, ?2)",
        params![incident, event],
    )?;
    Ok(())
}

/// The start of every boot the store holds a Kernel-General 12 event for, oldest first: its
/// `StartTime`, or the event's time when that doesn't read.
fn boot_starts(connection: &Connection) -> rusqlite::Result<Vec<UtcMicros>> {
    let mut statement = connection.prepare(
        "SELECT time_us, xml FROM events WHERE kind = 'kernel_started' ORDER BY time_us",
    )?;
    let rows: Result<Vec<UtcMicros>, rusqlite::Error> = statement
        .query_map([], |row| {
            let logged = UtcMicros::from_micros(row.get(0)?);
            let xml: String = row.get(1)?;
            let started = EventRecord::from_xml(&xml, EventMessage::Unavailable(String::new()))
                .ok()
                .and_then(|record| record.field("StartTime").and_then(UtcMicros::parse_utc))
                .filter(|&started| started <= logged);
            Ok(started.unwrap_or(logged))
        })
        .and_then(Iterator::collect);
    let mut boots = rows?;
    boots.sort_unstable();
    boots.dedup();
    Ok(boots)
}

fn is_settled(connection: &Connection, boot: UtcMicros) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM boots WHERE boot_us = ?1 AND settled = 1)",
        params![boot.micros()],
        |row| row.get(0),
    )
}

/// Records `boot`'s verdict and keeps its incident to match: made or replaced for an unexpected
/// end, deleted when late evidence shows a clean one. Returns the row of the incident made or
/// replaced.
fn save_boot(
    transaction: &Transaction<'_>,
    boot: UtcMicros,
    verdict: Option<&BootVerdict>,
    ring: Option<RecordingEnd>,
    settled: bool,
) -> rusqlite::Result<Option<i64>> {
    transaction.execute(
        "INSERT INTO boots (boot_us, class, settled) VALUES (?1, ?2, ?3) \
         ON CONFLICT (boot_us) DO UPDATE SET class = excluded.class, settled = excluded.settled",
        params![
            boot.micros(),
            verdict.map(|verdict| verdict.class.as_str()),
            settled
        ],
    )?;
    let origin = format!("boot:{}", boot.micros());
    let Some(verdict) = verdict.filter(|verdict| verdict.class != IncidentClass::CleanShutdown)
    else {
        transaction.execute("DELETE FROM incidents WHERE origin = ?1", params![origin])?;
        return Ok(None);
    };
    let ended = verdict.last_alive.unwrap_or(boot);
    let session_end = ended.minus(Duration::from_micros(1));
    let snapshot = session_snapshot(transaction, session_end)?;
    let samples_until = ring
        .filter(|end| end.stop == RecordingStop::Unclean)
        .and(verdict.last_alive)
        .map(UtcMicros::micros);
    let count = i64::try_from(verdict.related.len())
        .unwrap_or(i64::MAX)
        .max(1);
    let gap = verdict
        .gap
        .map(|gap| i64::try_from(gap.as_micros()).unwrap_or(i64::MAX));
    transaction.execute(
        "INSERT INTO incidents (class, first_us, last_us, count, summary, search, grouping_key, \
         reasons, origin, boot_us, gap_us, snapshot_id, samples_until_us) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
         ON CONFLICT (origin) DO UPDATE SET class = excluded.class, first_us = excluded.first_us, \
         last_us = excluded.last_us, count = excluded.count, summary = excluded.summary, \
         search = excluded.search, grouping_key = excluded.grouping_key, \
         reasons = excluded.reasons, gap_us = excluded.gap_us, \
         snapshot_id = excluded.snapshot_id, \
         samples_until_us = CASE WHEN incidents.id IN (SELECT incident_id FROM incident_samples) \
         THEN NULL ELSE excluded.samples_until_us END",
        params![
            verdict.class.as_str(),
            ended.micros(),
            boot.micros(),
            count,
            verdict.summary,
            verdict.fingerprint.search,
            verdict.fingerprint.grouping_key,
            verdict.reasons.join("\n"),
            origin,
            boot.micros(),
            gap,
            snapshot,
            samples_until
        ],
    )?;
    let incident: i64 = transaction.query_row(
        "SELECT id FROM incidents WHERE origin = ?1",
        params![origin],
        |row| row.get(0),
    )?;
    transaction.execute(
        "DELETE FROM incident_events WHERE incident_id = ?1",
        params![incident],
    )?;
    for &event in &verdict.related {
        link(transaction, incident, event)?;
    }
    Ok(Some(incident))
}

/// The incident for a recorder session that stopped without its marker at `last` while the
/// Windows session that started at `boot` kept running, found when the recorder started again
/// at `now`.
fn recorder_stopped(
    transaction: &Transaction<'_>,
    last: UtcMicros,
    boot: UtcMicros,
    now: UtcMicros,
) -> rusqlite::Result<i64> {
    let gap = now.since(last);
    let reasons = [
        format!(
            "the recorder's newest durable sample is from {}, with no clean-shutdown marker",
            boot_verdict::utc_text(last)
        ),
        format!(
            "the running Windows session started at {}, before that sample, so Windows didn't \
             restart: the recorder's process was killed or crashed",
            boot_verdict::utc_text(boot)
        ),
        format!("the recorder started again {} later", Span(gap)),
    ];
    let snapshot = session_snapshot(transaction, last)?;
    transaction.execute(
        "INSERT INTO incidents (class, first_us, last_us, count, summary, search, grouping_key, \
         reasons, origin, gap_us, snapshot_id, samples_until_us) \
         VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?2) ON CONFLICT (origin) DO NOTHING",
        params![
            IncidentClass::RecorderStopped.as_str(),
            last.micros(),
            now.micros(),
            "The recorder stopped without its clean-shutdown marker while Windows kept running",
            IncidentClass::RecorderStopped.to_string(),
            IncidentClass::RecorderStopped.as_str(),
            reasons.join("\n"),
            format!("recorder:{}", last.micros()),
            i64::try_from(gap.as_micros()).unwrap_or(i64::MAX),
            snapshot
        ],
    )?;
    transaction.query_row(
        "SELECT id FROM incidents WHERE origin = ?1",
        params![format!("recorder:{}", last.micros())],
        |row| row.get(0),
    )
}

fn load_snapshot(connection: &Connection, id: i64) -> rusqlite::Result<SystemSnapshot> {
    let mut snapshot = connection.query_row(
        "SELECT taken_us, boot_us FROM snapshots WHERE id = ?1",
        params![id],
        |row| {
            let boot: Option<i64> = row.get(1)?;
            Ok(SystemSnapshot::new(
                UtcMicros::from_micros(row.get(0)?),
                boot.map(UtcMicros::from_micros),
            ))
        },
    )?;
    let mut statement =
        connection.prepare("SELECT key, value FROM snapshot_items WHERE snapshot_id = ?1")?;
    let mut rows = statement.query(params![id])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let value: String = row.get(1)?;
        snapshot.items.insert(key, value);
    }
    Ok(snapshot)
}

/// What changed in the snapshot since the newest earlier incident that has a snapshot.
fn changes_since_earlier(
    connection: &Connection,
    id: i64,
    first: i64,
    snapshot: &SystemSnapshot,
) -> rusqlite::Result<Option<SnapshotChanges>> {
    use rusqlite::OptionalExtension as _;

    let earlier = connection
        .query_row(
            "SELECT id, snapshot_id FROM incidents WHERE snapshot_id IS NOT NULL AND id <> ?1 \
             AND (first_us < ?2 OR (first_us = ?2 AND id < ?1)) \
             ORDER BY first_us DESC, id DESC LIMIT 1",
            params![id, first],
            |row| {
                Ok(EarlierSnapshot {
                    incident: row.get(0)?,
                    snapshot: row.get(1)?,
                })
            },
        )
        .optional()?;
    let Some(earlier) = earlier else {
        return Ok(None);
    };
    let changes = snapshot.changes_since(&load_snapshot(connection, earlier.snapshot)?);
    Ok(Some(SnapshotChanges {
        since: earlier.incident,
        changes,
    }))
}

/// An incident's copied samples.
#[derive(Debug, Default)]
struct Samples {
    catalog: Option<Catalog>,
    frames: Vec<SampleFrame>,
}

fn load_samples(connection: &Connection, incident: i64) -> rusqlite::Result<Samples> {
    use rusqlite::OptionalExtension as _;

    let row = connection
        .query_row(
            "SELECT catalog, frames FROM incident_samples WHERE incident_id = ?1",
            params![incident],
            |row| {
                let catalog: Option<Vec<u8>> = row.get(0)?;
                let frames: Vec<u8> = row.get(1)?;
                Ok(Samples {
                    catalog: catalog.as_deref().and_then(Catalog::decode),
                    frames: decode_frames(&frames),
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or_default())
}

/// `frames` as the store keeps them: per frame its sequence number, session, monotonic and
/// wall-clock time and reading count, then each reading's channel, value and age.
fn encode_frames(frames: &[SampleFrame]) -> Vec<u8> {
    let mut sink = ByteSink::default();
    for frame in frames {
        sink.u64(frame.seq);
        sink.u32(frame.session);
        sink.u64(frame.sample.mono.nanos());
        sink.i64(frame.sample.utc.micros());
        sink.u16(u16::try_from(frame.sample.readings.len()).unwrap_or(u16::MAX));
        for reading in frame.sample.readings.iter().take(usize::from(u16::MAX)) {
            sink.u32(reading.channel.raw());
            sink.u32(reading.value.to_bits());
            sink.u32(reading.age_ms);
        }
    }
    sink.into_bytes()
}

/// The frames in `bytes`, up to the first one cut short.
fn decode_frames(bytes: &[u8]) -> Vec<SampleFrame> {
    let mut cursor = ByteCursor::new(bytes);
    let mut frames = Vec::new();
    while cursor.position() < bytes.len() {
        let Some(frame) = decode_frame(&mut cursor) else {
            break;
        };
        frames.push(frame);
    }
    frames
}

fn decode_frame(cursor: &mut ByteCursor<'_>) -> Option<SampleFrame> {
    let seq = cursor.u64()?;
    let session = cursor.u32()?;
    let mono = MonoNanos::from_nanos(cursor.u64()?);
    let utc = UtcMicros::from_micros(cursor.i64()?);
    let count = cursor.u16()?;
    let mut readings = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        readings.push(SampleReading {
            channel: ChannelId::from_raw(cursor.u32()?),
            value: cursor.f32()?,
            age_ms: cursor.u32()?,
        });
    }
    Some(SampleFrame {
        seq,
        session,
        sample: Sample {
            mono,
            utc,
            readings,
        },
    })
}
