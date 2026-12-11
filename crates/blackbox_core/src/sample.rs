use crate::channel::ChannelId;
use crate::mono_nanos::MonoNanos;
use crate::unit::Unit;
use crate::utc_micros::UtcMicros;

/// Every channel's value at one tick of the fast lane.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    /// When it was taken on the session's monotonic clock.
    pub mono: MonoNanos,
    /// When it was taken on the wall clock.
    pub utc: UtcMicros,
    /// One reading per channel that had a value. A channel without one is left out.
    pub readings: Vec<SampleReading>,
}

/// One channel's value in a [`Sample`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleReading {
    /// The channel.
    pub channel: ChannelId,
    /// The value, in the channel's unit.
    pub value: f32,
    /// Milliseconds since the value last changed, saturating. A sensor that updates slower than
    /// it is read, such as NVML power every 250 ms, repeats its value with a growing age rather
    /// than looking fresh.
    pub age_ms: u32,
}

impl SampleReading {
    /// The reading at the precision of its channel, without the unit or age.
    #[must_use]
    pub fn value_text(self, unit: Unit) -> String {
        let value = f64::from(self.value);
        match unit {
            Unit::Flags => format!("0x{:x}", flags(value)),
            Unit::Megahertz | Unit::Rpm => format!("{value:.0}"),
            Unit::Gibibytes | Unit::Milliseconds => format!("{value:.2}"),
            Unit::Volts => format!("{value:.3}"),
            Unit::Count if value.fract() == 0.0 => format!("{value:.0}"),
            Unit::Watts | Unit::Percent | Unit::Celsius | Unit::Count => format!("{value:.1}"),
        }
    }
}

/// A flags value as the bits it holds.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "flag values are stored as whole non-negative floats, so the integer is exact"
)]
fn flags(value: f64) -> u64 {
    value.max(0.0) as u64
}

/// A [`Sample`] as the ring holds it, numbered.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleFrame {
    /// The frame's sequence number, one more than the frame before it, across sessions.
    pub seq: u64,
    /// The recorder session that wrote it, one more than the session before it.
    pub session: u32,
    /// The values.
    pub sample: Sample,
}
