use std::fmt::Debug;

use crate::utc_micros::{UtcMicros, UtcOffset};

/// A clock times are shown on, whose offset from UTC may change, as local time does across a
/// daylight saving change.
pub trait TimeZone: Debug {
    /// The offset from UTC at `at`.
    fn offset_at(&self, at: UtcMicros) -> UtcOffset;
}

impl TimeZone for UtcOffset {
    fn offset_at(&self, _at: UtcMicros) -> UtcOffset {
        *self
    }
}
