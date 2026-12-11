use crate::decode::cper_error::CperError;
use crate::decode::cper_header::{self, CperSeverity};
use crate::decode::fixed_layout::FixedLayout;
use crate::decode::guid::Guid;
use crate::decode::guid_name;
use crate::decode::json::{Json, JsonObject};

/// The size of a section descriptor, UEFI Appendix N.2.2.
pub(crate) const DESCRIPTOR_LEN: usize = 72;

/// A CPER section descriptor, UEFI Appendix N.2.2, `WHEA_ERROR_RECORD_SECTION_DESCRIPTOR` in
/// `cper.h`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionDescriptor {
    /// `SectionOffset`, from the start of the record.
    pub section_offset: u32,
    /// `SectionLength`.
    pub section_length: u32,
    /// `Revision`.
    pub revision: u16,
    /// `ValidationBits`: whether `FRUId` and `FRUText` hold values.
    pub validation_bits: u8,
    /// `Flags`: primary, containment warning, reset, threshold exceeded and others.
    pub flags: u32,
    /// `SectionType`, which says how the section is laid out.
    pub section_type: Guid,
    /// `FRUId`, when its validation bit is set.
    pub fru_id: Option<Guid>,
    /// `SectionSeverity`.
    pub section_severity: CperSeverity,
    /// `FRUText`, when its validation bit is set.
    pub fru_text: Option<String>,
}

impl SectionDescriptor {
    /// The descriptor at the start of `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` holds fewer than 72 bytes.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let layout = FixedLayout::try_new(bytes, DESCRIPTOR_LEN, "section descriptor")?;
        let validation_bits = layout.u8(10)?;
        Ok(Self {
            section_offset: layout.u32(0)?,
            section_length: layout.u32(4)?,
            revision: layout.u16(8)?,
            validation_bits,
            flags: layout.u32(12)?,
            section_type: layout.guid(16)?,
            fru_id: if validation_bits & 1 == 1 {
                Some(layout.guid(32)?)
            } else {
                None
            },
            section_severity: CperSeverity::from_raw(layout.u32(48)?),
            fru_text: if validation_bits & 2 == 2 {
                Some(layout.ascii(52, 20)?)
            } else {
                None
            },
        })
    }

    /// Whether the `Primary` flag is set: this section describes the error itself.
    #[must_use]
    pub fn is_primary(&self) -> bool {
        self.flags & 1 == 1
    }

    /// The name `cperguid.h` gives the section type, such as `XPF_MCA_SECTION`.
    #[must_use]
    pub fn section_type_name(&self) -> Option<&'static str> {
        guid_name::section_type(&self.section_type)
    }

    /// The descriptor as JSON.
    #[must_use]
    pub fn to_json(&self) -> Json {
        JsonObject::new()
            .with(
                "SectionOffset",
                Json::number(u64::from(self.section_offset)),
            )
            .with(
                "SectionLength",
                Json::number(u64::from(self.section_length)),
            )
            .with("Revision", Json::hex(u64::from(self.revision)))
            .with("ValidationBits", Json::hex(u64::from(self.validation_bits)))
            .with("Flags", Json::hex(u64::from(self.flags)))
            .with(
                "SectionType",
                cper_header::guid_json(&self.section_type, guid_name::section_type),
            )
            .with(
                "FRUId",
                Json::optional(self.fru_id, |guid| Json::text(&guid.to_string())),
            )
            .with(
                "SectionSeverity",
                Json::text(&self.section_severity.to_string()),
            )
            .with(
                "FRUText",
                Json::optional(self.fru_text.as_deref(), Json::text),
            )
            .build()
    }
}
