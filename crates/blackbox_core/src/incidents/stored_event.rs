use crate::decode::{EventRecord, Fingerprint};
use crate::incidents::event_kind::EventKind;

/// A captured event as the store gives it back: its row, its kind, what it means and its
/// fingerprint, and the event read again from its XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEvent {
    /// Its row in the store.
    pub id: i64,
    /// The Windows mechanism it comes from.
    pub kind: EventKind,
    /// The event, read from its XML.
    pub record: EventRecord,
    /// One line saying what it means.
    pub summary: String,
    /// What to search for and group repeats by, with the session's processor filled in.
    pub fingerprint: Fingerprint,
}
