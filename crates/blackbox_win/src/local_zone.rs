use std::fmt::{self, Debug, Formatter};
use std::mem;

use blackbox_core::{TimeZone, UtcMicros, UtcOffset};
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, GetDynamicTimeZoneInformation,
    SystemTimeToFileTime, SystemTimeToTzSpecificLocalTimeEx, TIME_ZONE_ID_INVALID,
};

use crate::wide;

/// Microseconds from 1601-01-01, where `FILETIME` counts from, to 1970-01-01.
const FILETIME_EPOCH_MICROS: i64 = 11_644_473_600_000_000;

/// The 100 ns `FILETIME` ticks in a millisecond. `SYSTEMTIME` keeps whole milliseconds, so the
/// UTC time is cut to one before it is converted, and the local time it comes back as is exact.
const TICKS_PER_MILLI: i64 = 10_000;

/// Windows's time zone, with its daylight saving rules for every year, so each time is shown
/// at the offset it had then rather than the offset of today.
#[derive(Clone, Copy)]
pub struct LocalZone {
    zone: DYNAMIC_TIME_ZONE_INFORMATION,
}

impl Debug for LocalZone {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalZone")
            .field("key", &wide::from_wide(&self.zone.TimeZoneKeyName))
            .finish_non_exhaustive()
    }
}

impl LocalZone {
    /// This machine's time zone, or `None` when Windows can't say.
    #[expect(unsafe_code, reason = "GetDynamicTimeZoneInformation is a Win32 call")]
    #[must_use]
    pub fn current() -> Option<Self> {
        // SAFETY: DYNAMIC_TIME_ZONE_INFORMATION is plain data, for which zero bytes are valid.
        let mut zone: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { mem::zeroed() };
        // SAFETY: `zone` is the structure the call fills.
        let id = unsafe { GetDynamicTimeZoneInformation(&raw mut zone) };
        (id != TIME_ZONE_ID_INVALID).then_some(Self { zone })
    }

    /// The offset from UTC at `at`, or `None` when Windows can't convert it, as before 1601.
    #[expect(unsafe_code, reason = "the time is converted by Win32 calls")]
    fn try_offset_at(&self, at: UtcMicros) -> Option<UtcOffset> {
        let millis = at
            .micros()
            .checked_add(FILETIME_EPOCH_MICROS)?
            .div_euclid(1000);
        let ticks = millis.checked_mul(TICKS_PER_MILLI)?;
        let utc_file = filetime(u64::try_from(ticks).ok()?);
        // SAFETY: SYSTEMTIME is plain data, for which zero bytes are valid.
        let mut utc: SYSTEMTIME = unsafe { mem::zeroed() };
        // SAFETY: Both point at live structures of the right types.
        if unsafe { FileTimeToSystemTime(&raw const utc_file, &raw mut utc) } == 0 {
            return None;
        }
        // SAFETY: As above.
        let mut local: SYSTEMTIME = unsafe { mem::zeroed() };
        // SAFETY: The zone, the UTC time and the output are live structures of the right types.
        if unsafe {
            SystemTimeToTzSpecificLocalTimeEx(&raw const self.zone, &raw const utc, &raw mut local)
        } == 0
        {
            return None;
        }
        let mut local_file = filetime(0);
        // SAFETY: Both point at live structures of the right types.
        if unsafe { SystemTimeToFileTime(&raw const local, &raw mut local_file) } == 0 {
            return None;
        }
        let shift = i128::from(ticks_of(local_file)) - i128::from(ticks_of(utc_file));
        let minutes = i32::try_from(shift / 600_000_000).ok()?;
        Some(UtcOffset::from_minutes(minutes))
    }
}

impl TimeZone for LocalZone {
    fn offset_at(&self, at: UtcMicros) -> UtcOffset {
        self.try_offset_at(at).unwrap_or(UtcOffset::UTC)
    }
}

/// The `FILETIME` of `ticks` 100 ns intervals since 1601.
fn filetime(ticks: u64) -> FILETIME {
    FILETIME {
        dwLowDateTime: u32::try_from(ticks & 0xffff_ffff).unwrap_or(u32::MAX),
        dwHighDateTime: u32::try_from(ticks >> 32).unwrap_or(u32::MAX),
    }
}

/// The 100 ns intervals since 1601 that `time` holds.
fn ticks_of(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

#[cfg(test)]
mod tests {
    use std::mem;

    use blackbox_core::{TimeZone, UtcMicros, UtcOffset};
    use windows_sys::Win32::System::Time::{
        DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation,
    };

    use super::LocalZone;
    use crate::wide;

    /// The zone Windows names `key`, such as `Pacific Standard Time`.
    #[expect(unsafe_code, reason = "the zones are listed by a Win32 call")]
    fn named(key: &str) -> LocalZone {
        for index in 0.. {
            // SAFETY: DYNAMIC_TIME_ZONE_INFORMATION is plain data, for which zero bytes are
            // valid.
            let mut zone: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { mem::zeroed() };
            // SAFETY: `zone` is the structure the call fills.
            let status = unsafe { EnumDynamicTimeZoneInformation(index, &raw mut zone) };
            assert_eq!(status, 0, "Windows lists {key}");
            if wide::from_wide(&zone.TimeZoneKeyName) == key {
                return LocalZone { zone };
            }
        }
        unreachable!("the loop returns or fails")
    }

    #[test]
    fn each_time_gets_the_offset_of_its_side_of_a_daylight_saving_change() {
        let pacific = named("Pacific Standard Time");
        let before = UtcMicros::from_micros(1_772_963_999_000_000);
        let after = UtcMicros::from_micros(1_772_964_000_000_000);
        assert_eq!(
            pacific.offset_at(before),
            UtcOffset::from_minutes(-480),
            "2026-03-08 09:59:59 UTC is 01:59:59 PST"
        );
        assert_eq!(
            pacific.offset_at(after),
            UtcOffset::from_minutes(-420),
            "2026-03-08 10:00:00 UTC is 03:00:00 PDT"
        );
        assert_eq!(
            after.local_in(&pacific).to_string(),
            "2026-03-08 03:00:00.000 UTC-07:00",
            "the hour from 2 to 3 is skipped"
        );
    }

    #[test]
    fn a_time_with_part_of_a_millisecond_gets_a_whole_minute_offset_ahead_of_utc() {
        let winter = UtcMicros::from_micros(1_768_478_400_000_500);
        let berlin = named("W. Europe Standard Time");
        assert_eq!(
            berlin.offset_at(winter),
            UtcOffset::from_minutes(60),
            "2026-01-15 12:00:00.0005 UTC is 13:00 CET"
        );
        assert_eq!(
            winter.local_in(&berlin).to_string(),
            "2026-01-15 13:00:00.000 UTC+01:00",
            "not a minute early"
        );
        assert_eq!(
            named("Nepal Standard Time").offset_at(winter),
            UtcOffset::from_minutes(345),
            "a zone 45 minutes off the hour"
        );
    }

    #[test]
    fn a_time_with_part_of_a_millisecond_gets_a_whole_minute_offset_behind_utc() {
        let summer = UtcMicros::from_micros(1_784_116_800_999_999);
        assert_eq!(
            named("Pacific Standard Time").offset_at(summer),
            UtcOffset::from_minutes(-420),
            "2026-07-15 12:00:00.999999 UTC is 05:00 PDT"
        );
    }

    #[test]
    fn a_time_before_1601_falls_back_to_utc() {
        let pacific = named("Pacific Standard Time");
        assert_eq!(
            pacific.offset_at(UtcMicros::from_micros(i64::MIN)),
            UtcOffset::UTC,
            "Windows can't convert it"
        );
    }
}
