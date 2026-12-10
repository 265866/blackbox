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
