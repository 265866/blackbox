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

    /// This time plus `span`, saturating at the latest time.
    #[must_use]
    pub fn plus(self, span: Duration) -> Self {
        let micros = i64::try_from(span.as_micros()).unwrap_or(i64::MAX);
        Self(self.0.saturating_add(micros))
    }

    /// This time minus `span`, saturating at the earliest time.
    #[must_use]
    pub fn minus(self, span: Duration) -> Self {
        let micros = i64::try_from(span.as_micros()).unwrap_or(i64::MAX);
        Self(self.0.saturating_sub(micros))
    }

    /// The UTC time in `text`, written as the event log writes `SystemTime`, such as
    /// `2026-12-08T05:13:35.6427780Z`: a date, `T`, a time with an optional fraction of a second,
    /// and `Z`. Digits of the fraction past the microsecond are dropped.
    ///
    /// Returns `None` for any other form or a field out of range.
    #[must_use]
    pub fn parse_utc(text: &str) -> Option<Self> {
        let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
        let mut date_parts = date.split('-');
        let year: i64 = number(date_parts.next()?, 4)?;
        let month: i64 = number(date_parts.next()?, 2)?;
        let day: i64 = number(date_parts.next()?, 2)?;
        let (clock, fraction) = time.split_once('.').unwrap_or((time, ""));
        let mut clock_parts = clock.split(':');
        let hour: i64 = number(clock_parts.next()?, 2)?;
        let minute: i64 = number(clock_parts.next()?, 2)?;
        let second: i64 = number(clock_parts.next()?, 2)?;
        if date_parts.next().is_some()
            || clock_parts.next().is_some()
            || !(1..=12).contains(&month)
            || !(1..=CivilDate::days_in_month(year, month)).contains(&day)
            || hour > 23
            || minute > 59
            || second > 59
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let mut micros = 0;
        for position in 0..6 {
            let digit = fraction
                .as_bytes()
                .get(position)
                .map_or(0, |byte| byte - b'0');
            micros = micros * 10 + i64::from(digit);
        }
        let days = CivilDate { year, month, day }.to_days();
        let seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
        Some(Self(seconds.checked_mul(1_000_000)?.checked_add(micros)?))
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

    /// The days from 1970-01-01 to this date, by Howard Hinnant's `days_from_civil`.
    fn to_days(&self) -> i64 {
        let year = self.year - i64::from(self.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let month_index = if self.month > 2 {
            self.month - 3
        } else {
            self.month + 9
        };
        let day_of_year = (153 * month_index + 2) / 5 + self.day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }

    /// The number of days in `month` of `year`.
    fn days_in_month(year: i64, month: i64) -> i64 {
        match month {
            2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }
}

/// The number in `text`, which is exactly `width` ASCII digits.
fn number(text: &str, width: usize) -> Option<i64> {
    if text.len() != width || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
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
    fn an_event_log_time_parses_to_the_microsecond() {
        let time = UtcMicros::parse_utc("2026-12-08T05:13:35.6427780Z").expect("valid");
        assert_eq!(
            time.local(UtcOffset::UTC).to_string(),
            "2026-12-08 05:13:35.642 UTC+00:00",
            "the calendar fields"
        );
        assert_eq!(
            time.micros() % 1_000_000,
            642_778,
            "the seventh digit is dropped"
        );
        assert_eq!(
            UtcMicros::parse_utc("1970-01-01T00:00:00Z"),
            Some(UtcMicros::from_micros(0)),
            "no fraction"
        );
        assert_eq!(
            UtcMicros::parse_utc("2024-02-29T12:34:56.789Z"),
            Some(UtcMicros::from_micros(1_709_210_096_789_000)),
            "a leap day"
        );
    }

    #[test]
    fn other_forms_of_time_are_refused() {
        for text in [
            "2026-12-08T05:13:35",
            "2026-12-08 05:13:35Z",
            "2025-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-12-08T24:00:00Z",
            "2026-12-08T05:13:35.6x7Z",
            "26-12-08T05:13:35Z",
            "2026-12-08T05:13:35:01Z",
        ] {
            assert_eq!(UtcMicros::parse_utc(text), None, "{text}");
        }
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
