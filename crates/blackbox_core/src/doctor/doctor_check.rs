use std::fmt::{self, Display, Formatter};

use crate::doctor::registry_change::RegistryChange;

/// One thing `doctor` checks, and what it found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorCheck {
    /// What is checked, such as `Crash dump type`.
    pub name: &'static str,
    /// Whether it is fine.
    pub verdict: Verdict,
    /// What was found, with the value it was found from.
    pub found: String,
    /// What it means for the evidence a crash leaves.
    pub meaning: String,
    /// The exact change that fixes it, when it isn't fine.
    pub fix: Option<String>,
    /// The `CrashControl` value `doctor --fix` sets for it, when it sets one.
    pub change: Option<RegistryChange>,
}

/// How a check came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Fine.
    Ok,
    /// Works, but a crash may leave less evidence than it could.
    Warn,
    /// A crash leaves no evidence of this kind.
    Fail,
}

impl Display for Verdict {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Ok => "OK",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        })
    }
}

impl Display for DoctorCheck {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        writeln!(f, "{:<5} {}: {}", self.verdict, self.name, self.found)?;
        writeln!(f, "      {}", self.meaning)?;
        if let Some(fix) = &self.fix {
            writeln!(f, "      Fix: {fix}")?;
        }
        Ok(())
    }
}
