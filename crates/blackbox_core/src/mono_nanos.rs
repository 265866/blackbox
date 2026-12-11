use std::time::Duration;

/// A time on the session's monotonic clock: nanoseconds since the recorder started.
///
/// Unlike [`UtcMicros`](crate::UtcMicros), it never jumps when the wall clock is set, so the
/// gaps between frames are true.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MonoNanos(u64);

impl MonoNanos {
    /// The session's start.
    pub const ZERO: Self = Self(0);

    /// The time `nanos` nanoseconds after the session started.
    #[must_use]
    pub fn from_nanos(nanos: u64) -> Self {
        Self(nanos)
    }

    /// Nanoseconds since the session started.
    #[must_use]
    pub fn nanos(self) -> u64 {
        self.0
    }

    /// How long after `earlier` this is, or zero when it isn't after it.
    #[must_use]
    pub fn since(self, earlier: Self) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }
}
