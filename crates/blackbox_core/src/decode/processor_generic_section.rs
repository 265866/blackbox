use crate::decode::cper_error::CperError;
use crate::decode::cpu_signature::CpuSignature;
use crate::decode::fixed_layout::FixedLayout;

/// The size of the Processor Generic section, UEFI Appendix N.2.4.1.
const SECTION_LEN: usize = 192;

/// The parts of the Processor Generic error section, UEFI Appendix N.2.4.1,
/// `WHEA_PROCESSOR_GENERIC_ERROR_SECTION` in `cper.h`, that decoding needs. Each field is
/// `None` when its validation bit is clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessorGenericSection {
    /// `ProcessorType`: 0 IA32/X64, 1 IA64, 2 ARM.
    pub processor_type: Option<u8>,
    /// `ErrorType`: bit 0 cache, 1 TLB, 2 bus, 3 micro-architectural.
    pub error_type: Option<u8>,
    /// `Operation`: 0 generic, 1 data read, 2 data write, 3 instruction execution.
    pub operation: Option<u8>,
    /// `Level`, the cache or TLB level.
    pub level: Option<u8>,
    /// `CPUVersion`: on x86, the `EAX` of `CPUID` leaf 1.
    pub cpu_version: Option<u64>,
}

impl ProcessorGenericSection {
    /// The section in `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` is shorter than the section's 192 bytes.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let layout = FixedLayout::try_new(bytes, SECTION_LEN, "PROCESSOR_GENERIC_ERROR_SECTION")?;
        let validation_bits = layout.u64(0)?;
        let valid = |bit: u32| validation_bits >> bit & 1 == 1;
        let byte = |bit: u32, offset: usize| -> Result<Option<u8>, CperError> {
            Ok(if valid(bit) {
                Some(layout.u8(offset)?)
            } else {
                None
            })
        };
        Ok(Self {
            processor_type: byte(0, 8)?,
            error_type: byte(2, 10)?,
            operation: byte(3, 11)?,
            level: byte(5, 13)?,
            cpu_version: if valid(6) {
                Some(layout.u64(16)?)
            } else {
                None
            },
        })
    }

    /// The processor's signature, from `CPUVersion` on an IA32/X64 processor.
    #[must_use]
    pub fn cpu_signature(&self) -> Option<CpuSignature> {
        if self.processor_type.is_some_and(|kind| kind != 0) {
            return None;
        }
        let eax = u32::try_from(self.cpu_version? & 0xffff_ffff).ok()?;
        Some(CpuSignature::new(eax))
    }

    /// The error's type, operation and level, each by its name and only when its validation
    /// bit is set, such as `Cache Error`, `Data Read`, `Level 2`.
    #[must_use]
    pub fn error_description(&self) -> Vec<String> {
        [
            self.error_type_name(),
            self.operation_name(),
            self.level.map(|level| format!("Level {level}")),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// `ErrorType` as UEFI Appendix N.2.4.1 names it, with `cper.h`'s `GENPROC_PROCERRTYPE_*`
    /// bits, such as `Micro-Architectural Error`; several bits are joined with `and`. A bit
    /// neither defines leaves the value as a number.
    #[must_use]
    pub fn error_type_name(&self) -> Option<String> {
        let error_type = self.error_type?;
        if error_type & !0x0f != 0 {
            return Some(format!("ErrorType {error_type:#04x}"));
        }
        if error_type == 0 {
            return Some("Unknown Error".to_owned());
        }
        let names = [
            "Cache Error",
            "TLB Error",
            "Bus Error",
            "Micro-Architectural Error",
        ];
        let mut set = Vec::new();
        for (bit, name) in names.into_iter().enumerate() {
            if error_type >> bit & 1 == 1 {
                set.push(name);
            }
        }
        Some(set.join(" and "))
    }

    /// `Operation` as UEFI Appendix N.2.4.1 names it, with `cper.h`'s `GENPROC_PROCERROP_*`
    /// values, such as `Data Read`.
    #[must_use]
    pub fn operation_name(&self) -> Option<String> {
        let name = match self.operation? {
            0 => "Generic Error",
            1 => "Data Read",
            2 => "Data Write",
            3 => "Instruction Execution",
            other => return Some(format!("Operation {other}")),
        };
        Some(name.to_owned())
    }
}
