/// When each source of a lane is due, with a growing delay after failures.
#[derive(Debug)]
pub(crate) struct Schedule {
    entries: Vec<Entry>,
    max_backoff: u64,
}

/// One source's place in the schedule, in lane ticks.
#[derive(Debug)]
struct Entry {
    every: u64,
    next_due: u64,
    failures: u32,
}

/// How a read changed a source's health, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HealthChange {
    /// It was and stays healthy, or stays failed.
    Unchanged,
    /// Its first failure after reading well.
    BecameUnavailable,
    /// Its first good read after failing.
    Recovered,
}

impl Schedule {
    /// A schedule for sources read every `periods[i]` ticks, each due on the first tick. After
    /// `n` failures in a row a source waits `period * 2^n` ticks, but never more than
    /// `max_backoff` ticks or less than its period.
    pub(crate) fn new(periods: &[u64], max_backoff: u64) -> Self {
        let entries: Vec<Entry> = periods
            .iter()
            .map(|&every| Entry {
                every: every.max(1),
                next_due: 0,
                failures: 0,
            })
            .collect();
        Self {
            entries,
            max_backoff,
        }
    }

    /// Whether source `index` is due at `tick`.
    pub(crate) fn is_due(&self, index: usize, tick: u64) -> bool {
        self.entries
            .get(index)
            .is_some_and(|entry| tick >= entry.next_due)
    }

    /// Records a good read of source `index` at `tick`.
    pub(crate) fn succeeded(&mut self, index: usize, tick: u64) -> HealthChange {
        let Some(entry) = self.entries.get_mut(index) else {
            return HealthChange::Unchanged;
        };
        let change = if entry.failures > 0 {
            HealthChange::Recovered
        } else {
            HealthChange::Unchanged
        };
        entry.failures = 0;
        entry.next_due = tick.saturating_add(entry.every);
        change
    }

    /// Records a failed read of source `index` at `tick`.
    pub(crate) fn failed(&mut self, index: usize, tick: u64) -> HealthChange {
        let max_backoff = self.max_backoff;
        let Some(entry) = self.entries.get_mut(index) else {
            return HealthChange::Unchanged;
        };
        entry.failures = entry.failures.saturating_add(1);
        let factor = 1_u64.checked_shl(entry.failures).unwrap_or(u64::MAX);
        let delay = entry
            .every
            .saturating_mul(factor)
            .min(max_backoff)
            .max(entry.every);
        entry.next_due = tick.saturating_add(delay);
        if entry.failures == 1 {
            HealthChange::BecameUnavailable
        } else {
            HealthChange::Unchanged
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HealthChange, Schedule};

    fn due_ticks(schedule: &Schedule, index: usize, ticks: u64) -> Vec<u64> {
        (0..ticks)
            .filter(|&tick| schedule.is_due(index, tick))
            .collect()
    }

    #[test]
    fn every_source_is_due_on_the_first_tick() {
        let schedule = Schedule::new(&[1, 10], 600);
        assert!(schedule.is_due(0, 0), "a fast source");
        assert!(schedule.is_due(1, 0), "a slow source");
    }

    #[test]
    fn a_healthy_source_is_due_once_per_period() {
        let mut schedule = Schedule::new(&[1, 10], 600);
        let mut slow_reads = Vec::new();
        for tick in 0..35 {
            if schedule.is_due(1, tick) {
                slow_reads.push(tick);
                assert_eq!(
                    schedule.succeeded(1, tick),
                    HealthChange::Unchanged,
                    "healthy"
                );
            }
        }
        assert_eq!(slow_reads, [0, 10, 20, 30], "every 10 ticks");
    }

    #[test]
    fn failures_back_off_exponentially_up_to_the_cap() {
        let mut schedule = Schedule::new(&[1], 8);
        assert_eq!(
            schedule.failed(0, 0),
            HealthChange::BecameUnavailable,
            "the first failure is reported"
        );
        assert_eq!(due_ticks(&schedule, 0, 3), [2], "2 ticks after one failure");
        assert_eq!(
            schedule.failed(0, 2),
            HealthChange::Unchanged,
            "reported once"
        );
        assert!(!schedule.is_due(0, 5), "4 ticks after two failures");
        assert!(schedule.is_due(0, 6), "due at 6");
        assert_eq!(schedule.failed(0, 6), HealthChange::Unchanged, "third");
        assert!(schedule.is_due(0, 14), "8 ticks after three failures");
        schedule.failed(0, 14);
        assert!(!schedule.is_due(0, 21), "the cap holds at 8");
        assert!(schedule.is_due(0, 22), "capped at 8 ticks");
    }

    #[test]
    fn a_recovered_source_returns_to_its_period() {
        let mut schedule = Schedule::new(&[5], 600);
        schedule.failed(0, 0);
        assert_eq!(
            schedule.succeeded(0, 10),
            HealthChange::Recovered,
            "recovery"
        );
        assert!(schedule.is_due(0, 15), "back to every 5 ticks");
        assert_eq!(
            schedule.succeeded(0, 15),
            HealthChange::Unchanged,
            "healthy again"
        );
    }

    #[test]
    fn a_huge_failure_count_saturates_at_the_cap() {
        let mut schedule = Schedule::new(&[3], 100);
        for _ in 0..80 {
            schedule.failed(0, 0);
        }
        assert!(schedule.is_due(0, 100), "never past the cap");
    }
}
