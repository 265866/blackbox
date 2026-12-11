use std::fmt::{self, Display, Formatter};
use std::num::NonZeroU32;
use std::time::Duration;

use crate::source::SourceCadence;

/// What one read of a source costs, measured when it opens, which sets how often it is read.
///
/// The fast sources share a budget of well under 1% of a core at 10 reads a second, so a
/// source whose read takes longer than [`ReadCost::FAST_LIMIT`] is read once a second instead,
/// as NVML's fan speed is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReadCost {
    typical: Duration,
}

impl ReadCost {
    /// The longest typical read a source read every 100 ms may take.
    pub const FAST_LIMIT: Duration = Duration::from_millis(1);

    /// The cost of a read timed `reads` times: the median, so one read slowed by a context
    /// switch, or the first read warming a cache, doesn't move the source. `None` with no
    /// reads.
    #[must_use]
    pub fn of_reads(reads: &[Duration]) -> Option<Self> {
        let mut sorted = reads.to_vec();
        sorted.sort_unstable();
        let typical = *sorted.get(sorted.len() / 2)?;
        Some(Self { typical })
    }

    /// Every 100 ms when the read is cheap enough, every second otherwise.
    #[must_use]
    pub fn cadence(self) -> SourceCadence {
        if self.typical <= Self::FAST_LIMIT {
            SourceCadence::Fast
        } else {
            SourceCadence::Slow {
                every: NonZeroU32::MIN,
            }
        }
    }
}

impl Display for ReadCost {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{} us per read", self.typical.as_micros())
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::time::Duration;

    use super::ReadCost;
    use crate::source::SourceCadence;

    fn micros(values: &[u64]) -> Vec<Duration> {
        values
            .iter()
            .map(|&value| Duration::from_micros(value))
            .collect()
    }

    #[test]
    fn the_median_read_is_the_cost() {
        let cost = ReadCost::of_reads(&micros(&[9000, 40, 60])).expect("three reads");
        assert_eq!(
            cost.to_string(),
            "60 us per read",
            "one slow read doesn't count"
        );
        assert_eq!(
            cost.cadence(),
            SourceCadence::Fast,
            "cheap enough for 100 ms"
        );
    }

    #[test]
    fn a_read_over_the_limit_moves_to_once_a_second() {
        let cost = ReadCost::of_reads(&micros(&[1500, 1200, 1300])).expect("three reads");
        assert_eq!(
            cost.cadence(),
            SourceCadence::Slow {
                every: NonZeroU32::MIN
            },
            "1.3 ms is over the limit"
        );
    }

    #[test]
    fn a_read_at_the_limit_stays_fast() {
        let cost = ReadCost::of_reads(&micros(&[1000])).expect("one read");
        assert_eq!(
            cost.cadence(),
            SourceCadence::Fast,
            "the limit itself is allowed"
        );
    }

    #[test]
    fn no_reads_have_no_cost() {
        assert_eq!(ReadCost::of_reads(&[]), None, "nothing timed");
    }
}
