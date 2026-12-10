use crate::channel::ChannelId;
use crate::mono_nanos::MonoNanos;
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
