use std::time::Duration;

use crate::decode::Fingerprint;
use crate::dumps::ArchivedFile;
use crate::incidents::incident_class::IncidentClass;
use crate::incidents::stored_event::StoredEvent;
use crate::incidents::system_snapshot::{SnapshotChange, SystemSnapshot};
use crate::ring::Catalog;
use crate::sample::SampleFrame;
use crate::utc_micros::UtcMicros;

/// One failure the store recorded: an unexpected end of a Windows session, or a failure Windows
/// survived, with every repeat of it that came close behind counted in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incident {
    /// Its number, which `blackbox show` takes.
    pub id: i64,
    /// How the failure showed itself.
    pub class: IncidentClass,
    /// When it happened: the session's last sign of life for an unexpected end, or the first
    /// event for a failure Windows survived.
    pub first: UtcMicros,
    /// When its last repeat happened, or the boot that followed an unexpected end.
    pub last: UtcMicros,
    /// How many events it counts.
    pub count: u64,
    /// One line about what happened.
    pub summary: String,
    /// What to search for and group repeats by.
    pub fingerprint: Fingerprint,
    /// The evidence that decided its class, one line each.
    pub reasons: Vec<String>,
    /// The boot after the session that ended, for an unexpected end.
    pub boot: Option<UtcMicros>,
    /// From the session's last sign of life to the boot, or to the recorder's restart.
    pub gap: Option<Duration>,
}

/// An incident with everything `blackbox show` prints about it.
#[derive(Debug, Clone, PartialEq)]
pub struct IncidentDetail {
    /// The incident.
    pub incident: Incident,
    /// Its events, oldest first.
    pub events: Vec<StoredEvent>,
    /// The events it counts beyond those in `events`, left out to keep a storm readable.
    pub more_events: u64,
    /// The system snapshot of the Windows session it happened in, if one was taken.
    pub snapshot: Option<SystemSnapshot>,
    /// What changed since the incident before it that has a snapshot.
    pub changes: Option<SnapshotChanges>,
    /// The channels of its copied samples.
    pub catalog: Option<Catalog>,
    /// The samples of the minutes before it, copied from the ring, oldest first.
    pub frames: Vec<SampleFrame>,
    /// Its dumps and error report files in the crash archive, with what the debugger found.
    pub files: Vec<ArchivedFile>,
}

/// What changed in the system snapshot since an earlier incident.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotChanges {
    /// The earlier incident.
    pub since: i64,
    /// What differs, in key order.
    pub changes: Vec<SnapshotChange>,
}

/// An incident whose samples are still to be copied from the ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingSamples {
    /// The incident.
    pub incident: i64,
    /// The end of the window to copy: the minutes up to this time.
    pub until: UtcMicros,
}
