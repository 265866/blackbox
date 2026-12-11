use crate::utc_micros::UtcMicros;

/// A recorder session as the ring's header records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionInfo {
    /// The session's number, one more than the session before it.
    pub session: u32,
    /// When it started.
    pub started: UtcMicros,
    /// When it stopped cleanly, or `None` while it runs or after it stopped without the
    /// clean-shutdown marker, as when the process was killed or the machine lost power.
    pub clean_stop: Option<UtcMicros>,
    /// How the session before it ended, found when this one started.
    pub previous: Option<PreviousSession>,
}

/// How an earlier session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviousSession {
    /// Its number.
    pub session: u32,
    /// How it ended.
    pub end: SessionEnd,
}

/// How a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEnd {
    /// It wrote the clean-shutdown marker.
    Clean {
        /// When it stopped.
        at: UtcMicros,
    },
    /// It stopped without the marker: a crash, a kill, a freeze or a power loss.
    Unclean {
        /// The wall-clock time of its newest sample, or `None` if it wrote none.
        last_alive: Option<UtcMicros>,
    },
}
