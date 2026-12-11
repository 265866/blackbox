use std::fmt::{self, Display, Formatter};

/// Which of the worker's two read groups a channel belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    /// Package-wide registers, read without moving to another processor: the package and CCD
    /// temperatures and the limit reasons. Read every 100 ms when a read is cheap.
    Fast,
    /// Per-core registers, each read on its own core, which wakes a core that sleeps: the core
    /// temperatures and voltages. Read once a second.
    Slow,
}

impl Lane {
    /// The lane `word` names on the wire, `fast` or `slow`.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "fast" => Some(Self::Fast),
            "slow" => Some(Self::Slow),
            _ => None,
        }
    }
}

impl Display for Lane {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Fast => "fast",
            Self::Slow => "slow",
        })
    }
}
