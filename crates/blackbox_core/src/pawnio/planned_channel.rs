use crate::channel::{Channel, Prominence};
use crate::pawnio::lane::Lane;
use crate::unit::Unit;

/// A channel the worker found it can read, and the lane that reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedChannel {
    /// The lane that reads it.
    pub lane: Lane,
    /// What its values measure.
    pub unit: Unit,
    /// Whether `blackbox tail` shows it by default.
    pub prominence: Prominence,
    /// Its dotted name, such as `cpu.package.temperature`.
    pub key: String,
}

impl PlannedChannel {
    /// The recorder's channel for it, read by the source named `source`.
    #[must_use]
    pub fn channel(&self, source: &str) -> Channel {
        Channel::new(&self.key, self.unit, source, self.prominence)
    }
}
