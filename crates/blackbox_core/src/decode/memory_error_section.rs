use crate::decode::cper_error::CperError;
use crate::decode::fixed_layout::FixedLayout;

/// The bytes through `ErrorType`, which every revision of the section has.
const MINIMUM_LEN: usize = 73;

/// The parts of the Platform Memory error section, UEFI Appendix N.2.5,
/// `WHEA_MEMORY_ERROR_SECTION` in `cper.h`, that decoding needs: where the error is and its
/// type. Each field is `None` when its validation bit is clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryErrorSection {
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
    /// `ErrorType`.
    pub error_type: Option<u8>,
}

impl MemoryErrorSection {
    /// The section in `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` is shorter than 73 bytes.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let layout = FixedLayout::try_new(bytes, MINIMUM_LEN, "MEMORY_ERROR_SECTION")?;
        let validation_bits = layout.u64(0)?;
        let valid = |bit: u32| validation_bits >> bit & 1 == 1;
        let word = |bit: u32, offset: usize| -> Result<Option<u16>, CperError> {
            Ok(if valid(bit) {
                Some(layout.u16(offset)?)
            } else {
                None
            })
        };
        Ok(Self {
            node: word(3, 32)?,
            card: word(4, 34)?,
            module: word(5, 36)?,
            bank: word(6, 38)?,
            device: word(7, 40)?,
            row: word(8, 42)?,
            column: word(9, 44)?,
            error_type: if valid(14) {
                Some(layout.u8(72)?)
            } else {
                None
            },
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
}
