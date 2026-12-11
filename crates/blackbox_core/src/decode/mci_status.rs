use std::fmt::{self, Display, Formatter};

use crate::decode::cpu_vendor::CpuVendor;
use crate::decode::mca_error_code::McaErrorCode;

/// A machine check bank's `MCi_STATUS` register, read by its architectural bit fields.
///
/// Bits 63 to 57 and the two error codes mean the same on Intel and AMD. The Intel SDM,
/// Volume 3B, and AMD's APM, Volume 2, each define a few more bits, which the vendor-specific
/// methods read. The field names are the SDM's, and `cper.h`'s `MCI_STATUS_INTEL_BITS` and
/// `MCI_STATUS_AMD_BITS` for the vendor bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MciStatus(u64);

/// A flag bit of `MCi_STATUS` and its mnemonic.
#[derive(Debug, Clone, Copy)]
struct FlagBit {
    bit: u32,
    name: &'static str,
}

const fn flag(bit: u32, name: &'static str) -> FlagBit {
    FlagBit { bit, name }
}

/// The flags both vendors define.
const ARCHITECTURAL_FLAGS: [FlagBit; 7] = [
    flag(63, "VAL"),
    flag(62, "OVER"),
    flag(61, "UC"),
    flag(60, "EN"),
    flag(59, "MISCV"),
    flag(58, "ADDRV"),
    flag(57, "PCC"),
];

/// Intel's: `S` (signaled), `AR` (action required) and the firmware-updated error status.
const INTEL_FLAGS: [FlagBit; 3] = [flag(56, "S"), flag(55, "AR"), flag(37, "FW")];

/// AMD's: `TCC` (task context corrupt), `SYNDV`, `Deferred` and `Poison`.
const AMD_FLAGS: [FlagBit; 4] = [
    flag(55, "TCC"),
    flag(53, "SYNDV"),
    flag(44, "Deferred"),
    flag(43, "Poison"),
];

/// How severe a machine check bank says its error is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McaSeverity {
    /// `VAL` is clear: the bank holds no error.
    NotValid,
    /// `UC` is clear: the hardware corrected the error.
    Corrected,
    /// AMD's `Deferred` is set: an uncorrected error the hardware deferred until the data is
    /// used.
    Deferred,
    /// `UC` is set and `PCC` clear: uncorrected, and the processor's context is intact.
    Uncorrected,
    /// `UC` and `PCC` are set: uncorrected, and the processor's context is corrupt, so the
    /// system can't continue.
    UncorrectedContextCorrupt,
}

impl Display for McaSeverity {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotValid => "not valid",
            Self::Corrected => "corrected",
            Self::Deferred => "deferred",
            Self::Uncorrected => "uncorrected",
            Self::UncorrectedContextCorrupt => "uncorrected, processor context corrupt",
        })
    }
}

impl MciStatus {
    /// The register holding `raw`.
    #[must_use]
    pub fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The register's value.
    #[must_use]
    pub fn raw(self) -> u64 {
        self.0
    }

    fn bit(self, bit: u32) -> bool {
        self.0 >> bit & 1 == 1
    }

    /// `VAL`, bit 63: the bank holds an error.
    #[must_use]
    pub fn valid(self) -> bool {
        self.bit(63)
    }

    /// `UC`, bit 61: the error was not corrected.
    #[must_use]
    pub fn uncorrected(self) -> bool {
        self.bit(61)
    }

    /// `PCC`, bit 57: the processor's context may be corrupt.
    #[must_use]
    pub fn processor_context_corrupt(self) -> bool {
        self.bit(57)
    }

    /// `MCACOD`, bits 15:0, decoded.
    #[must_use]
    pub fn error_code(self) -> McaErrorCode {
        McaErrorCode::decode(u16::try_from(self.0 & 0xffff).unwrap_or(u16::MAX))
    }

    /// `MSCOD`, bits 31:16, the model-specific error code.
    #[must_use]
    pub fn model_specific_error_code(self) -> u16 {
        u16::try_from(self.0 >> 16 & 0xffff).unwrap_or(u16::MAX)
    }

    /// Intel's corrected error count, bits 52:38: how many corrected errors the bank has
    /// counted since its status was last cleared.
    #[must_use]
    pub fn corrected_error_count(self) -> u16 {
        u16::try_from(self.0 >> 38 & 0x7fff).unwrap_or(u16::MAX)
    }

    /// AMD's extended error code (`XEC`), bits 21:16 on Scalable MCA processors.
    #[must_use]
    pub fn extended_error_code(self) -> u8 {
        u8::try_from(self.0 >> 16 & 0x3f).unwrap_or(u8::MAX)
    }

    /// AMD's `Deferred`, bit 44.
    #[must_use]
    pub fn deferred(self) -> bool {
        self.bit(44)
    }

    /// How severe the error is, by `VAL`, `UC`, `PCC` and, on AMD, `Deferred`.
    #[must_use]
    pub fn severity(self, vendor: CpuVendor) -> McaSeverity {
        if !self.valid() {
            McaSeverity::NotValid
        } else if vendor == CpuVendor::Amd && self.deferred() {
            McaSeverity::Deferred
        } else if !self.uncorrected() {
            McaSeverity::Corrected
        } else if self.processor_context_corrupt() {
            McaSeverity::UncorrectedContextCorrupt
        } else {
            McaSeverity::Uncorrected
        }
    }

    /// The names of the flag bits that are set, architectural ones first, then the vendor's.
    #[must_use]
    pub fn flags(self, vendor: CpuVendor) -> Vec<&'static str> {
        let vendor_bits: &[FlagBit] = match vendor {
            CpuVendor::Intel => &INTEL_FLAGS,
            CpuVendor::Amd => &AMD_FLAGS,
            CpuVendor::Other(_) => &[],
        };
        ARCHITECTURAL_FLAGS
            .iter()
            .chain(vendor_bits)
            .filter(|flag| self.bit(flag.bit))
            .map(|flag| flag.name)
            .collect()
    }

    /// The register without the bits that count or accumulate rather than describe the
    /// error: Intel's corrected error count (52:38) and threshold status (54:53), and `OVER`.
    #[must_use]
    pub fn without_counts(self, vendor: CpuVendor) -> Self {
        let over = 1 << 62;
        Self(match vendor {
            CpuVendor::Intel => self.0 & !(over | 0x7f_ffc0_0000_0000),
            CpuVendor::Amd | CpuVendor::Other(_) => self.0 & !over,
        })
    }

    /// The register without AMD Scalable MCA's `ErrCoreIdVal` (bit 56) and `ErrCoreId`
    /// (37:32), which say which core reported an error in a bank several cores share, such as
    /// the L3 cache's. AMD's PPR 55898, Linux's `MCA_REG__STATUS__ERRCOREID` and rasdaemon's
    /// `mce-amd-smca.c` place them there.
    #[must_use]
    pub fn without_smca_core_id(self) -> Self {
        Self(self.0 & !(1 << 56 | 0x3f << 32))
    }
}

impl Display for MciStatus {
    /// The register in 16 uppercase hexadecimal digits after `0x`, as Event Viewer shows
    /// `MciStat`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:016X}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::{McaSeverity, MciStatus};
    use crate::decode::cpu_vendor::CpuVendor;
    use crate::decode::mca_error_code::McaErrorCode;

    #[test]
    fn this_machines_corrected_internal_parity_error() {
        let status = MciStatus::new(0x9000_0040_0001_0005);
        assert_eq!(
            status.to_string(),
            "0x9000004000010005",
            "as Event Viewer shows it"
        );
        assert!(status.valid(), "VAL");
        assert!(!status.uncorrected(), "UC");
        assert!(!status.processor_context_corrupt(), "PCC");
        assert_eq!(status.corrected_error_count(), 1, "bit 38");
        assert_eq!(status.model_specific_error_code(), 1, "MSCOD");
        assert_eq!(
            status.error_code(),
            McaErrorCode::InternalParity,
            "MCACOD 5"
        );
        assert_eq!(
            status.severity(CpuVendor::Intel),
            McaSeverity::Corrected,
            "UC clear"
        );
        assert_eq!(status.flags(CpuVendor::Intel), ["VAL", "EN"], "flags");
        assert_eq!(
            status.without_counts(CpuVendor::Intel).raw(),
            0x9000_0000_0001_0005,
            "the count dropped"
        );
    }

    #[test]
    fn an_uncorrected_status_with_corrupt_context_is_fatal() {
        let status = MciStatus::new(0xb200_0000_0000_0135);
        assert!(status.uncorrected(), "UC");
        assert!(status.processor_context_corrupt(), "PCC");
        assert_eq!(
            status.severity(CpuVendor::Intel),
            McaSeverity::UncorrectedContextCorrupt,
            "UC and PCC"
        );
        assert_eq!(
            status.flags(CpuVendor::Intel),
            ["VAL", "UC", "EN", "PCC"],
            "flags"
        );
        let recoverable = MciStatus::new(0xb000_0000_0000_0135);
        assert_eq!(
            recoverable.severity(CpuVendor::Intel),
            McaSeverity::Uncorrected,
            "UC without PCC"
        );
        assert_eq!(
            MciStatus::new(0x1000_0000_0000_0005).severity(CpuVendor::Intel),
            McaSeverity::NotValid,
            "VAL clear"
        );
    }

    #[test]
    fn amd_bits_are_read_only_for_amd() {
        let deferred = MciStatus::new(0x9420_1000_0004_0135);
        assert_eq!(
            deferred.severity(CpuVendor::Amd),
            McaSeverity::Deferred,
            "AMD"
        );
        assert_eq!(
            deferred.severity(CpuVendor::Intel),
            McaSeverity::Corrected,
            "bit 44 is a count bit on Intel"
        );
        assert_eq!(deferred.extended_error_code(), 4, "XEC");
        assert_eq!(
            deferred.flags(CpuVendor::Amd),
            ["VAL", "EN", "ADDRV", "SYNDV", "Deferred"],
            "AMD flags"
        );
        assert_eq!(
            deferred.without_counts(CpuVendor::Amd),
            deferred,
            "AMD keeps every bit but OVER"
        );
        assert_eq!(
            MciStatus::new(0xdd00_002f_0004_0135).without_smca_core_id(),
            MciStatus::new(0xdc00_0000_0004_0135),
            "ErrCoreIdVal and ErrCoreId cleared, OVER and the rest kept"
        );
    }
}
