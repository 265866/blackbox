use crate::decode::cper_error::CperError;
use crate::decode::fixed_layout::FixedLayout;
use crate::decode::guid::Guid;
use crate::decode::json::{Json, JsonObject};
use crate::decode::{cper_header, guid_name, hex_bytes};

/// The fixed part of the IA32/X64 processor error section, before its variable arrays.
const FIXED_LEN: usize = 64;

/// The size of one processor error information structure.
const PROC_INFO_LEN: usize = 64;

/// The IA32/X64 processor error section, UEFI Appendix N.2.4.2,
/// `WHEA_XPF_PROCESSOR_ERROR_SECTION` in `cper.h`. The processor context structures that may
/// follow the error information are counted, not decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XpfProcessorSection {
    /// `ValidationBits`, with the two array counts in bits 2 to 13.
    pub validation_bits: u64,
    /// `LocalAPICId`, when its validation bit is set.
    pub local_apic_id: Option<u64>,
    /// `CpuId`, the raw `CPUID` information, when its validation bit is set.
    pub cpu_id: Option<[u8; 48]>,
    /// The processor error information structures.
    pub proc_info: Vec<XpfProcInfo>,
    /// The number of processor context information structures.
    pub context_info_count: u8,
}

/// One processor error information structure, `WHEA_XPF_PROCINFO` in `cper.h`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XpfProcInfo {
    /// `CheckInfoId`: a cache, TLB, bus or micro-architecture check.
    pub check_info_id: Guid,
    /// `ValidBits`.
    pub validation_bits: u64,
    /// `CheckInfo`, laid out by `CheckInfoId`.
    pub check_info: Option<u64>,
    /// `TargetId`.
    pub target_id: Option<u64>,
    /// `RequesterId`.
    pub requester_id: Option<u64>,
    /// `ResponderId`.
    pub responder_id: Option<u64>,
    /// `InstructionPointer`.
    pub instruction_pointer: Option<u64>,
}

impl XpfProcessorSection {
    /// The section in `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` is shorter than the fixed part and the error information
    /// structures its validation bits count.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let part = "XPF_PROCESSOR_ERROR_SECTION";
        let fixed = FixedLayout::try_new(bytes, FIXED_LEN, part)?;
        let validation_bits = fixed.u64(0)?;
        let proc_info_count = usize::try_from(validation_bits >> 2 & 0x3f).unwrap_or(0);
        let context_info_count = u8::try_from(validation_bits >> 8 & 0x3f).unwrap_or(0);
        let layout =
            FixedLayout::try_new(bytes, FIXED_LEN + proc_info_count * PROC_INFO_LEN, part)?;
        let mut proc_info = Vec::with_capacity(proc_info_count);
        for index in 0..proc_info_count {
            let at = FIXED_LEN + index * PROC_INFO_LEN;
            let info_bits = layout.u64(at + 16)?;
            let quad = |bit: u32, offset: usize| -> Result<Option<u64>, CperError> {
                Ok(if info_bits >> bit & 1 == 1 {
                    Some(layout.u64(at + offset)?)
                } else {
                    None
                })
            };
            proc_info.push(XpfProcInfo {
                check_info_id: layout.guid(at)?,
                validation_bits: info_bits,
                check_info: quad(0, 24)?,
                target_id: quad(1, 32)?,
                requester_id: quad(2, 40)?,
                responder_id: quad(3, 48)?,
                instruction_pointer: quad(4, 56)?,
            });
        }
        Ok(Self {
            validation_bits,
            local_apic_id: if validation_bits & 1 == 1 {
                Some(layout.u64(8)?)
            } else {
                None
            },
            cpu_id: if validation_bits & 2 == 2 {
                Some(layout.array(16)?)
            } else {
                None
            },
            proc_info,
            context_info_count,
        })
    }

    /// The section as JSON.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let hex = |value: Option<u64>| Json::optional(value, Json::hex);
        JsonObject::new()
            .with("ValidationBits", Json::hex(self.validation_bits))
            .with(
                "LocalAPICId",
                Json::optional(self.local_apic_id, Json::number),
            )
            .with(
                "CpuId",
                Json::optional(self.cpu_id, |bytes| {
                    Json::text(&hex_bytes::hex_bytes(&bytes))
                }),
            )
            .with(
                "ProcInfo",
                Json::array(&self.proc_info, |info| {
                    JsonObject::new()
                        .with(
                            "CheckInfoId",
                            cper_header::guid_json(&info.check_info_id, guid_name::check_type),
                        )
                        .with("ValidBits", Json::hex(info.validation_bits))
                        .with("CheckInfo", hex(info.check_info))
                        .with("TargetId", hex(info.target_id))
                        .with("RequesterId", hex(info.requester_id))
                        .with("ResponderId", hex(info.responder_id))
                        .with("InstructionPointer", hex(info.instruction_pointer))
                        .build()
                }),
            )
            .with(
                "ContextInfoCount",
                Json::number(u64::from(self.context_info_count)),
            )
            .build()
    }
}
