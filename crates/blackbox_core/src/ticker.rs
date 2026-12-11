use std::time::Duration;

use crate::recorder::{COMMIT_PERIOD, FAST_PERIOD};

/// A periodic wake-up that can be told to stop, such as a Windows waitable timer paired with a
/// stop event.
pub trait Ticker {
    /// Blocks until the next tick is due or the recorder is told to stop.
    fn wait(&mut self) -> Tick;
}

/// What [`Ticker::wait`] woke up for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    /// The next period started.
    Due,
    /// The recorder is stopping.
    Stop,
}

/// What a ticker the recorder asks for drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickerFor<'name> {
    /// The worker thread that reads the source `name` every `period`.
    Source {
        /// The source's name, such as `pdh`.
        name: &'name str,
        /// The time between its reads.
        period: Duration,
    },
    /// The fast lane, which takes a sample of every channel every [`FAST_PERIOD`].
    Sampler,
    /// The writer, which commits the samples to the ring every [`COMMIT_PERIOD`].
    Writer,
}

impl TickerFor<'_> {
    /// The time between the ticker's ticks.
    #[must_use]
    pub fn period(self) -> Duration {
        match self {
            Self::Source { period, .. } => period,
            Self::Sampler => FAST_PERIOD,
            Self::Writer => COMMIT_PERIOD,
        }
    }
}
