use crate::decode::cper_error::CperError;
use crate::decode::cpu_signature::CpuSignature;
use crate::decode::fixed_layout::FixedLayout;
use crate::decode::json::{Json, JsonObject};

/// The size of the Processor Generic section, UEFI Appendix N.2.4.1.
const SECTION_LEN: usize = 192;

/// The Processor Generic error section, UEFI Appendix N.2.4.1,
/// `WHEA_PROCESSOR_GENERIC_ERROR_SECTION` in `cper.h`. Each field is `None` when its
/// validation bit is clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessorGenericSection {
    /// `ValidationBits`.
    pub validation_bits: u64,
    /// `ProcessorType`: 0 IA32/X64, 1 IA64, 2 ARM.
    pub processor_type: Option<u8>,
    /// `InstructionSet`.
    pub instruction_set: Option<u8>,
    /// `ErrorType`: bit 0 cache, 1 TLB, 2 bus, 3 micro-architectural.
    pub error_type: Option<u8>,
    /// `Operation`: 0 generic, 1 data read, 2 data write, 3 instruction execution.
    pub operation: Option<u8>,
    /// `Flags`: bit 0 restartable, 1 precise IP, 2 overflow, 3 corrected.
    pub flags: Option<u8>,
    /// `Level`, the cache or TLB level.
    pub level: Option<u8>,
    /// `CPUVersion`: on x86, the `EAX` of `CPUID` leaf 1.
    pub cpu_version: Option<u64>,
    /// `CPUBrandString`.
    pub cpu_brand_string: Option<String>,
    /// `ProcessorId`: on x86, the local APIC ID.
    pub processor_id: Option<u64>,
    /// `TargetAddress`.
    pub target_address: Option<u64>,
    /// `RequesterId`.
    pub requester_id: Option<u64>,
    /// `ResponderId`.
    pub responder_id: Option<u64>,
    /// `InstructionPointer`.
    pub instruction_pointer: Option<u64>,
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
        let quad = |bit: u32, offset: usize| -> Result<Option<u64>, CperError> {
            Ok(if valid(bit) {
                Some(layout.u64(offset)?)
            } else {
                None
            })
        };
        Ok(Self {
            validation_bits,
            processor_type: byte(0, 8)?,
            instruction_set: byte(1, 9)?,
            error_type: byte(2, 10)?,
            operation: byte(3, 11)?,
            flags: byte(4, 12)?,
            level: byte(5, 13)?,
            cpu_version: quad(6, 16)?,
            cpu_brand_string: if valid(7) {
                Some(layout.ascii(24, 128)?)
            } else {
                None
            },
            processor_id: quad(8, 152)?,
            target_address: quad(9, 160)?,
            requester_id: quad(10, 168)?,
            responder_id: quad(11, 176)?,
            instruction_pointer: quad(12, 184)?,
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

    /// The names of the bits set in `ErrorType`, by `GENPROC_PROCERRTYPE_*` in `cper.h`.
    #[must_use]
    pub fn error_type_names(&self) -> Vec<&'static str> {
        let Some(error_type) = self.error_type else {
            return Vec::new();
        };
        let names = ["cache", "TLB", "bus", "micro-architectural"];
        let mut set = Vec::new();
        for (bit, name) in names.into_iter().enumerate() {
            if error_type >> bit & 1 == 1 {
                set.push(name);
            }
        }
        set
    }

    /// The section as JSON. The instruction pointer and addresses are kept, since they are
    /// on the user's own screen; nothing here identifies the machine.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let byte =
            |value: Option<u8>| Json::optional(value, |value| Json::number(u64::from(value)));
        let hex = |value: Option<u64>| Json::optional(value, Json::hex);
        JsonObject::new()
            .with("ValidationBits", Json::hex(self.validation_bits))
            .with("ProcessorType", byte(self.processor_type))
            .with("InstructionSet", byte(self.instruction_set))
            .with("ErrorType", byte(self.error_type))
            .with(
                "ErrorTypeNames",
                Json::array(self.error_type_names(), Json::text),
            )
            .with("Operation", byte(self.operation))
            .with("Flags", byte(self.flags))
            .with("Level", byte(self.level))
            .with("CPUVersion", hex(self.cpu_version))
            .with(
                "CpuSignature",
                Json::optional(self.cpu_signature(), |signature| {
                    Json::text(&signature.to_string())
                }),
            )
            .with(
                "CPUBrandString",
                Json::optional(self.cpu_brand_string.as_deref(), Json::text),
            )
            .with(
                "ProcessorId",
                Json::optional(self.processor_id, Json::number),
            )
            .with("TargetAddress", hex(self.target_address))
            .with("RequesterId", hex(self.requester_id))
            .with("ResponderId", hex(self.responder_id))
            .with("InstructionPointer", hex(self.instruction_pointer))
            .build()
    }
}
