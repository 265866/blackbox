//! Incidents: the events the recorder captures from the event log, how each Windows session
//! ended, the failures Windows survived, the system snapshot of each session, and the database
//! that keeps them with the samples before each incident.
//!
//! How a session ended is decided by a fixed decision tree over the ways Windows has of
//! ending one ([`BootVerdict::classify`]). Everything inside the events is decoded
//! generically, as [`decode`](crate::decode) does.

mod boot_evidence;
mod boot_verdict;
mod capture_query;
mod captured_event;
mod event_kind;
mod incident;
mod incident_class;
mod incident_report;
mod memory_module;
mod span;
mod store;
mod store_archive;
mod store_error;
mod stored_event;
mod system_snapshot;

#[cfg(test)]
mod tests;

pub use boot_evidence::BootEvidence;
pub use boot_verdict::{BootVerdict, LONGEST_FREEZE, SUDDEN_GAP};
pub use capture_query::CaptureQuery;
pub use captured_event::CapturedEvent;
pub use event_kind::EventKind;
pub use incident::{Incident, IncidentDetail, PendingSamples, SnapshotChanges};
pub use incident_class::IncidentClass;
pub use incident_report::{IncidentList, IncidentReport};
pub use memory_module::MemoryModule;
pub use span::Span;
pub use store::{
    BootPass, REPEAT_WINDOW, RETENTION, RING_REACH, SAMPLE_WINDOW, SCHEMA_VERSION, SETTLE, Store,
    StoreAccess,
};
pub use store_error::StoreError;
pub use stored_event::StoredEvent;
pub use system_snapshot::{CPU_MICROCODE, CPU_SIGNATURE, SnapshotChange, SystemSnapshot};
