use std::fmt::{self, Display, Formatter};

use crate::decode::cper_error::CperError;
use crate::decode::fixed_layout::FixedLayout;

/// The size of a CPER record header, UEFI Appendix N.2.1.
pub(crate) const HEADER_LEN: usize = 128;

/// The parts of a CPER record's header, UEFI Appendix N.2.1, `WHEA_ERROR_RECORD_HEADER` in
/// `cper.h`, that decoding needs. The rest stays in the record's raw bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CperHeader {
    /// `SectionCount`.
    pub section_count: u16,
    /// `ErrorSeverity`.
    pub severity: CperSeverity,
    /// `RecordLength`, the header, the descriptors and the sections together.
    pub record_length: u32,
}

/// A CPER `ErrorSeverity` or `SectionSeverity`, `WHEA_ERROR_SEVERITY` in `cper.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CperSeverity {
    /// 0, `WheaErrSevRecoverable`.
    Recoverable,
    /// 1, `WheaErrSevFatal`.
    Fatal,
    /// 2, `WheaErrSevCorrected`.
    Corrected,
    /// 3, `WheaErrSevInformational`.
    Informational,
    /// A value the specification doesn't define, kept as it is.
    Other(u32),
}

impl CperHeader {
    /// The header at the start of `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` holds fewer than 128 bytes or the signatures are wrong.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let layout = FixedLayout::try_new(bytes, HEADER_LEN, "header")?;
        let signature: [u8; 4] = layout.array(0)?;
        if &signature != b"CPER" {
            return Err(CperError::Signature { found: signature });
        }
        let signature_end = layout.u32(6)?;
        if signature_end != 0xffff_ffff {
            return Err(CperError::SignatureEnd {
                found: signature_end,
            });
        }
        Ok(Self {
            section_count: layout.u16(10)?,
            severity: CperSeverity::from_raw(layout.u32(12)?),
            record_length: layout.u32(20)?,
        })
    }
}

impl CperSeverity {
    /// The severity `value` stands for.
    #[must_use]
    pub fn from_raw(value: u32) -> Self {
        match value {
            0 => Self::Recoverable,
            1 => Self::Fatal,
            2 => Self::Corrected,
            3 => Self::Informational,
            other => Self::Other(other),
        }
    }
}

impl Display for CperSeverity {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recoverable => f.write_str("Recoverable"),
            Self::Fatal => f.write_str("Fatal"),
            Self::Corrected => f.write_str("Corrected"),
            Self::Informational => f.write_str("Informational"),
            Self::Other(value) => write!(f, "severity {value}"),
        }
    }
}
