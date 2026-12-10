use crate::channel::Channel;
use crate::mono_nanos::MonoNanos;
use crate::sample::SampleReading;

/// The latest value of every channel and when it last changed, which the lanes update and the
/// fast lane copies into each sample.
#[derive(Debug)]
pub(crate) struct Board {
    slots: Vec<Slot>,
}

/// One channel's latest value.
#[derive(Debug, Clone, Copy)]
struct Slot {
    value: Option<f32>,
    changed: MonoNanos,
}

impl Board {
    /// A board for `len` channels, none with a value yet.
    pub(crate) fn new(len: usize) -> Self {
        let empty = Slot {
            value: None,
            changed: MonoNanos::ZERO,
        };
        Self {
            slots: vec![empty; len],
        }
    }

    /// Stores channel `index`'s value read at `now`. Its change time moves only when the value
    /// differs from the last one, bit for bit, or appears or disappears.
    pub(crate) fn set(&mut self, index: usize, value: Option<f64>, now: MonoNanos) {
        let Some(slot) = self.slots.get_mut(index) else {
            return;
        };
        let value = value.map(stored_value);
        let same = match (slot.value, value) {
            (Some(old), Some(new)) => old.to_bits() == new.to_bits(),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        };
        if !same {
            slot.value = value;
            slot.changed = now;
        }
    }

    /// The readings of every channel that has a value, at `now`. `channels` holds the channel
    /// of each slot, in order.
    pub(crate) fn readings(&self, channels: &[Channel], now: MonoNanos) -> Vec<SampleReading> {
        let mut readings = Vec::with_capacity(self.slots.len());
        for (slot, channel) in self.slots.iter().zip(channels) {
            if let Some(value) = slot.value {
                let age = now.since(slot.changed).as_millis();
                readings.push(SampleReading {
                    channel: channel.id,
                    value,
                    age_ms: u32::try_from(age).unwrap_or(u32::MAX),
                });
            }
        }
        readings
    }
}

/// `value` as the ring stores it, in four bytes.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the ring stores four-byte floats, and no sensor here has more than seven significant digits"
)]
fn stored_value(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    use super::Board;
    use crate::channel::{Channel, Prominence};
    use crate::mono_nanos::MonoNanos;
    use crate::unit::Unit;

    fn channels() -> Vec<Channel> {
        vec![
            Channel::new("test.fast", Unit::Watts, "test", Prominence::Summary),
            Channel::new("test.slow", Unit::Celsius, "test", Prominence::Detail),
        ]
    }

    fn at_millis(millis: u64) -> MonoNanos {
        MonoNanos::from_nanos(millis * 1_000_000)
    }

    #[test]
    fn a_repeated_value_keeps_its_change_time_and_ages() {
        let channels = channels();
        let mut board = Board::new(channels.len());
        board.set(1, Some(41.0), at_millis(100));
        board.set(1, Some(41.0), at_millis(600));
        let readings = board.readings(&channels, at_millis(1100));
        assert_eq!(readings.len(), 1, "only the slow channel has a value");
        assert_eq!(readings[0].channel, channels[1].id, "the slow channel");
        assert_eq!(readings[0].age_ms, 1000, "unchanged since 100 ms");
    }

    #[test]
    fn a_new_value_resets_the_age() {
        let channels = channels();
        let mut board = Board::new(channels.len());
        board.set(0, Some(10.0), at_millis(0));
        board.set(0, Some(12.5), at_millis(300));
        let readings = board.readings(&channels, at_millis(350));
        assert_eq!(readings[0].value, 12.5, "the newest value");
        assert_eq!(readings[0].age_ms, 50, "changed at 300 ms");
    }

    #[test]
    fn a_value_that_disappears_is_left_out() {
        let channels = channels();
        let mut board = Board::new(channels.len());
        board.set(0, Some(10.0), at_millis(0));
        board.set(0, None, at_millis(100));
        assert!(
            board.readings(&channels, at_millis(200)).is_empty(),
            "an unavailable channel has no reading"
        );
    }

    #[test]
    fn an_index_past_the_end_changes_nothing() {
        let channels = channels();
        let mut board = Board::new(channels.len());
        board.set(7, Some(1.0), at_millis(0));
        assert!(
            board.readings(&channels, at_millis(0)).is_empty(),
            "no slot 7"
        );
    }
}
