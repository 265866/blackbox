use crate::decode::{CpuSignature, CpuVendor};
use crate::pawnio::logical_cpu::LogicalCpu;

/// What the worker knows about the processor before it reads a register: who made it, which
/// model it is, and its cores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuFacts {
    /// The vendor, from `CPUID` leaf 0.
    pub vendor: CpuVendor,
    /// The family, model and stepping, from `CPUID` leaf 1.
    pub signature: CpuSignature,
    /// The brand string, from `CPUID` leaves 0x80000002 to 0x80000004, such as
    /// `Intel(R) Core(TM) i9-9900K CPU @ 3.60GHz`.
    pub brand: String,
    /// The first logical processor of each core, where a per-core register is read.
    pub cores: Vec<LogicalCpu>,
}

impl CpuFacts {
    /// The vendor named by the 12-character `CPUID` vendor string in `vendor`.
    #[must_use]
    pub fn vendor_of(vendor: &[u8; 12]) -> CpuVendor {
        match vendor {
            b"GenuineIntel" => CpuVendor::Intel,
            b"AuthenticAMD" => CpuVendor::Amd,
            _ => CpuVendor::Other(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CpuFacts;
    use crate::decode::CpuVendor;

    #[test]
    fn the_vendor_string_names_the_vendor() {
        assert_eq!(
            CpuFacts::vendor_of(b"GenuineIntel"),
            CpuVendor::Intel,
            "Intel"
        );
        assert_eq!(CpuFacts::vendor_of(b"AuthenticAMD"), CpuVendor::Amd, "AMD");
        assert_eq!(
            CpuFacts::vendor_of(b"HygonGenuine"),
            CpuVendor::Other(0),
            "Hygon isn't read"
        );
    }
}
