use crate::incidents::stored_event::StoredEvent;
use crate::ring::SessionEnd;
use crate::utc_micros::UtcMicros;

/// What is known about one boot of Windows and the session that ended before it.
#[derive(Debug, Clone, Copy)]
pub struct BootEvidence<'events> {
    /// When the boot's kernel started: Kernel-General 12's `StartTime`.
    pub boot: UtcMicros,
    /// The captured events of the session before the boot, oldest first.
    pub before: &'events [StoredEvent],
    /// The captured events of the boot's first minutes, where Windows says how the session
    /// before it ended, oldest first.
    pub after: &'events [StoredEvent],
    /// How the recorder's session in the Windows session before the boot ended, when the
    /// recorder ran then.
    pub recording: Option<SessionEnd>,
}
