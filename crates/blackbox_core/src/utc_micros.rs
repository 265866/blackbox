use std::fmt::{self, Display, Formatter};
use std::time::Duration;

use crate::time_zone::TimeZone;

/// A wall-clock time: microseconds since 1970-01-01 00:00:00 UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UtcMicros(i64);

impl UtcMicros {
    /// The time `micros` microseconds after the Unix epoch.
    #[must_use]
    pub fn from_micros(micros: i64) -> Self {
        Self(micros)
    }

    /// Microseconds since the Unix epoch.
    #[must_use]
    pub fn micros(self) -> i64 {
        self.0
    }

    /// How long after `earlier` this is, or zero when it isn't after it.
    #[must_use]
    pub fn since(self, earlier: Self) -> Duration {
        let micros = self.0.saturating_sub(earlier.0);
        Duration::from_micros(u64::try_from(micros).unwrap_or(0))
    }

    /// This time minus `span`, saturating at the earliest time.
    #[must_use]
    pub fn minus(self, span: Duration) -> Self {
        let micros = i64::try_from(span.as_micros()).unwrap_or(i64::MAX);
        Self(self.0.saturating_sub(micros))
    }

    /// This time on the clock of `zone`, at the offset it has at this time.
    #[must_use]
    pub fn local_in(self, zone: &dyn TimeZone) -> LocalTime {
        self.local(zone.offset_at(self))
    }

    /// This time on a clock `offset` from UTC.
    #[must_use]
    pub fn local(self, offset: UtcOffset) -> LocalTime {
        let shifted = self
            .0
            .saturating_add(i64::from(offset.minutes).saturating_mul(60_000_000));
        let days = shifted.div_euclid(86_400_000_000);
        let within_day = shifted.rem_euclid(86_400_000_000);
        let civil = CivilDate::from_days(days);
        let millis = within_day / 1000;
        LocalTime {
            year: civil.year,
            month: civil.month,
            day: civil.day,
            hour: millis / 3_600_000,
            minute: millis / 60_000 % 60,
            second: millis / 1000 % 60,
            millisecond: millis % 1000,
            offset,
        }
    }
}

/// A fixed offset from UTC, such as `UTC-08:00`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcOffset {
    minutes: i32,
}

impl UtcOffset {
    /// UTC itself.
    pub const UTC: Self = Self { minutes: 0 };

    /// The offset `minutes` east of UTC, negative to the west.
    #[must_use]
    pub fn from_minutes(minutes: i32) -> Self {
        Self { minutes }
    }
}

impl Display for UtcOffset {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let sign = if self.minutes < 0 { '-' } else { '+' };
        let minutes = self.minutes.unsigned_abs();
        write!(f, "UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    }
}

/// A wall-clock time broken into its calendar fields, on the clock of its offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    millisecond: i64,
    offset: UtcOffset,
}

impl LocalTime {
    /// The offset from UTC of the clock it is on.
    #[must_use]
    pub fn offset(&self) -> UtcOffset {
        self.offset
    }

    /// The time of day alone, such as `15:02:24.862`.
    #[must_use]
    pub fn time_of_day(&self) -> String {
        format!(
            "{:02}:{:02}:{:02}.{:03}",
            self.hour, self.minute, self.second, self.millisecond
        )
    }
}

impl Display for LocalTime {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {} {}",
            self.year,
            self.month,
            self.day,
            self.time_of_day(),
            self.offset
        )
    }
}

/// A day of the proleptic Gregorian calendar.
struct CivilDate {
    year: i64,
    month: i64,
    day: i64,
}

impl CivilDate {
    /// The date `days` after 1970-01-01, by Howard Hinnant's `civil_from_days`.
    fn from_days(days: i64) -> Self {
        let shifted = days + 719_468;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_index = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_index + 2) / 5 + 1;
        let month = if month_index < 10 {
            month_index + 3
        } else {
            month_index - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        Self { year, month, day }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{UtcMicros, UtcOffset};

    #[test]
    fn the_epoch_is_the_first_of_january_1970() {
        let time = UtcMicros::from_micros(0).local(UtcOffset::UTC);
        assert_eq!(
            time.to_string(),
            "1970-01-01 00:00:00.000 UTC+00:00",
            "epoch"
        );
    }

    #[test]
    fn a_leap_day_and_milliseconds_are_shown() {
        let leap_day = UtcMicros::from_micros(1_709_210_096_789_000);
        assert_eq!(
            leap_day.local(UtcOffset::UTC).to_string(),
            "2024-02-29 12:34:56.789 UTC+00:00",
            "2024-02-29 is a leap day"
        );
    }

    #[test]
    fn an_offset_west_of_utc_moves_to_the_previous_day() {
        let time = UtcMicros::from_micros(1_765_324_800_000_000);
        let pacific = time.local(UtcOffset::from_minutes(-480));
        assert_eq!(
            pacific.to_string(),
            "2025-12-09 16:00:00.000 UTC-08:00",
            "midnight UTC is 4 PM the day before in UTC-8"
        );
        assert_eq!(
            pacific.time_of_day(),
            "16:00:00.000",
            "the time of day alone"
        );
    }

    #[test]
    fn times_before_the_epoch_count_backwards() {
        let time = UtcMicros::from_micros(-1_000);
        assert_eq!(
            time.local(UtcOffset::UTC).to_string(),
            "1969-12-31 23:59:59.999 UTC+00:00",
            "one millisecond before the epoch"
        );
    }

    #[test]
    fn since_and_minus_saturate() {
        let earlier = UtcMicros::from_micros(1_000_000);
        let later = UtcMicros::from_micros(3_500_000);
        assert_eq!(later.since(earlier), Duration::from_millis(2500), "forward");
        assert_eq!(earlier.since(later), Duration::ZERO, "backward is zero");
        assert_eq!(
            later.minus(Duration::from_secs(1)),
            UtcMicros::from_micros(2_500_000),
            "one second earlier"
        );
    }
}
