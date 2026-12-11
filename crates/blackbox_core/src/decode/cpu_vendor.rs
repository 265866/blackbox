use std::fmt::{self, Display, Formatter};

/// The processor vendor, as `WHEA_CPU_VENDOR` in `cper.h` records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuVendor {
    /// `WheaCpuVendorIntel`.
    Intel,
    /// `WheaCpuVendorAmd`.
    Amd,
    /// `WheaCpuVendorOther`, or a value `cper.h` doesn't define.
    Other(u32),
}

impl CpuVendor {
    /// The vendor `WHEA_CPU_VENDOR` value `value` stands for.
    #[must_use]
    pub fn from_whea(value: u32) -> Self {
        match value {
            1 => Self::Intel,
            2 => Self::Amd,
            other => Self::Other(other),
        }
    }
}

impl Display for CpuVendor {
    /// The vendor's CPUID vendor string, such as `GenuineIntel`, which forum posts and the
    /// debugger's `CPU_VENDOR` line use.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Intel => f.write_str("GenuineIntel"),
            Self::Amd => f.write_str("AuthenticAMD"),
            Self::Other(value) => write!(f, "CPU vendor {value}"),
        }
    }
}
