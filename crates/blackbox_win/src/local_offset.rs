use std::mem;

use blackbox_core::UtcOffset;
use windows_sys::Win32::System::Time::{
    GetTimeZoneInformation, TIME_ZONE_ID_INVALID, TIME_ZONE_INFORMATION,
};

/// `TIME_ZONE_ID_DAYLIGHT` from `winnt.h`: the zone observes daylight saving time now.
const TIME_ZONE_ID_DAYLIGHT: u32 = 2;

/// The offset of local time from UTC now, daylight saving included, or UTC when Windows can't
/// say.
#[expect(unsafe_code, reason = "GetTimeZoneInformation is a Win32 call")]
#[must_use]
pub fn local_offset() -> UtcOffset {
    // SAFETY: TIME_ZONE_INFORMATION is plain data, for which zero bytes are a valid value.
    let mut zone: TIME_ZONE_INFORMATION = unsafe { mem::zeroed() };
    // SAFETY: `zone` is a TIME_ZONE_INFORMATION the call fills in.
    let id = unsafe { GetTimeZoneInformation(&raw mut zone) };
    if id == TIME_ZONE_ID_INVALID {
        return UtcOffset::UTC;
    }
    let extra = if id == TIME_ZONE_ID_DAYLIGHT {
        zone.DaylightBias
    } else {
        zone.StandardBias
    };
    UtcOffset::from_minutes(-(zone.Bias + extra))
}
