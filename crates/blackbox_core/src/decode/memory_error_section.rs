use crate::decode::cper_error::CperError;
use crate::decode::fixed_layout::FixedLayout;
use crate::decode::json::{Json, JsonObject};

/// The bytes through `ErrorType`, which every revision of the section has.
const MINIMUM_LEN: usize = 73;

/// The bytes through `ModuleHandle`, which UEFI 2.3 and later add.
const HANDLES_LEN: usize = 80;

/// The Platform Memory error section, UEFI Appendix N.2.5, `WHEA_MEMORY_ERROR_SECTION` in
/// `cper.h`. Each field is `None` when its validation bit is clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryErrorSection {
    /// `ValidationBits`.
    pub validation_bits: u64,
    /// `ErrorStatus`, the UEFI generic error status.
    pub error_status: Option<u64>,
    /// `PhysicalAddress`.
    pub physical_address: Option<u64>,
    /// `PhysicalAddressMask`.
    pub physical_address_mask: Option<u64>,
    /// `Node`.
    pub node: Option<u16>,
    /// `Card`.
    pub card: Option<u16>,
    /// `Module`.
    pub module: Option<u16>,
    /// `Bank`.
    pub bank: Option<u16>,
    /// `Device`.
    pub device: Option<u16>,
    /// `Row`.
    pub row: Option<u16>,
    /// `Column`.
    pub column: Option<u16>,
    /// `BitPosition`.
    pub bit_position: Option<u16>,
    /// `RequesterId`.
    pub requester_id: Option<u64>,
    /// `ResponderId`.
    pub responder_id: Option<u64>,
    /// `TargetId`.
    pub target_id: Option<u64>,
    /// `ErrorType`.
    pub error_type: Option<u8>,
    /// `RankNumber`.
    pub rank_number: Option<u16>,
    /// `CardHandle`, the SMBIOS handle of the memory device's card.
    pub card_handle: Option<u16>,
    /// `ModuleHandle`, the SMBIOS handle of the memory module.
    pub module_handle: Option<u16>,
}

impl MemoryErrorSection {
    /// The section in `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` is shorter than 73 bytes, or shorter than 80 while a
    /// field past 73 is marked valid.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let part = "MEMORY_ERROR_SECTION";
        let base = FixedLayout::try_new(bytes, MINIMUM_LEN, part)?;
        let validation_bits = base.u64(0)?;
        let valid = |bit: u32| validation_bits >> bit & 1 == 1;
        let layout = if valid(15) || valid(16) || valid(17) {
            FixedLayout::try_new(bytes, HANDLES_LEN, part)?
        } else {
            base
        };
        let word = |bit: u32, offset: usize| -> Result<Option<u16>, CperError> {
            Ok(if valid(bit) {
                Some(layout.u16(offset)?)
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
            error_status: quad(0, 8)?,
            physical_address: quad(1, 16)?,
            physical_address_mask: quad(2, 24)?,
            node: word(3, 32)?,
            card: word(4, 34)?,
            module: word(5, 36)?,
            bank: word(6, 38)?,
            device: word(7, 40)?,
            row: word(8, 42)?,
            column: word(9, 44)?,
            bit_position: word(10, 46)?,
            requester_id: quad(11, 48)?,
            responder_id: quad(12, 56)?,
            target_id: quad(13, 64)?,
            error_type: if valid(14) {
                Some(layout.u8(72)?)
            } else {
                None
            },
            rank_number: word(15, 74)?,
            card_handle: word(16, 76)?,
            module_handle: word(17, 78)?,
        })
    }

    /// The name UEFI Appendix N.2.5 gives `ErrorType`, such as `Single-bit ECC`.
    #[must_use]
    pub fn error_type_name(&self) -> Option<String> {
        let name = match self.error_type? {
            0 => "Unknown",
            1 => "No error",
            2 => "Single-bit ECC",
            3 => "Multi-bit ECC",
            4 => "Single-symbol ChipKill ECC",
            5 => "Multi-symbol ChipKill ECC",
            6 => "Master abort",
            7 => "Target abort",
            8 => "Parity Error",
            9 => "Watchdog timeout",
            10 => "Invalid address",
            11 => "Mirror Broken",
            12 => "Memory Sparing",
            13 => "Scrub corrected error",
            14 => "Scrub uncorrected error",
            15 => "Physical Memory Map-out event",
            other => return Some(format!("memory error type {other}")),
        };
        Some(name.to_owned())
    }

    /// The section as JSON.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let word =
            |value: Option<u16>| Json::optional(value, |value| Json::number(u64::from(value)));
        let hex = |value: Option<u64>| Json::optional(value, Json::hex);
        JsonObject::new()
            .with("ValidationBits", Json::hex(self.validation_bits))
            .with("ErrorStatus", hex(self.error_status))
            .with("PhysicalAddress", hex(self.physical_address))
            .with("PhysicalAddressMask", hex(self.physical_address_mask))
            .with("Node", word(self.node))
            .with("Card", word(self.card))
            .with("Module", word(self.module))
            .with("Bank", word(self.bank))
            .with("Device", word(self.device))
            .with("Row", word(self.row))
            .with("Column", word(self.column))
            .with("BitPosition", word(self.bit_position))
            .with("RequesterId", hex(self.requester_id))
            .with("ResponderId", hex(self.responder_id))
            .with("TargetId", hex(self.target_id))
            .with(
                "ErrorType",
                Json::optional(self.error_type, |value| Json::number(u64::from(value))),
            )
            .with(
                "ErrorTypeName",
                Json::optional(self.error_type_name().as_deref(), Json::text),
            )
            .with("RankNumber", word(self.rank_number))
            .with("CardHandle", word(self.card_handle))
            .with("ModuleHandle", word(self.module_handle))
            .build()
    }
}
