use std::time::{Instant, SystemTime};

use crate::mono_nanos::MonoNanos;
use crate::utc_micros::UtcMicros;

/// The two clocks a frame is stamped with.
pub trait Clock {
    /// The monotonic time since the session started.
    fn mono(&self) -> MonoNanos;

    /// The wall-clock time.
    fn utc(&self) -> UtcMicros;
}

/// The real clocks: `Instant` for the monotonic time, `SystemTime` for the wall clock.
#[derive(Debug, Clone, Copy)]
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    /// A clock whose monotonic time starts now.
    #[must_use]
    pub fn start() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn mono(&self) -> MonoNanos {
        let nanos = self.start.elapsed().as_nanos();
        MonoNanos::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    fn utc(&self) -> UtcMicros {
        let micros = match SystemTime::now().duration_since(SystemTime::UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_micros()).unwrap_or(i64::MAX),
            Err(before) => {
                i64::try_from(before.duration().as_micros()).map_or(i64::MIN, |micros| -micros)
            }
        };
        UtcMicros::from_micros(micros)
    }
}
