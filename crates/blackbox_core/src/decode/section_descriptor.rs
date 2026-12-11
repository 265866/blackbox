use crate::decode::cper_error::CperError;
use crate::decode::fixed_layout::FixedLayout;
use crate::decode::guid::Guid;
use crate::decode::guid_name;

/// The size of a section descriptor, UEFI Appendix N.2.2.
pub(crate) const DESCRIPTOR_LEN: usize = 72;

/// The parts of a CPER section descriptor, UEFI Appendix N.2.2,
/// `WHEA_ERROR_RECORD_SECTION_DESCRIPTOR` in `cper.h`, that decoding needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionDescriptor {
    /// `SectionOffset`, from the start of the record.
    pub section_offset: u32,
    /// `SectionLength`.
    pub section_length: u32,
    /// `Flags`: primary, containment warning, reset, threshold exceeded and others.
    pub flags: u32,
    /// `SectionType`, which says how the section is laid out.
    pub section_type: Guid,
}

impl SectionDescriptor {
    /// The descriptor at the start of `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` holds fewer than 72 bytes.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let layout = FixedLayout::try_new(bytes, DESCRIPTOR_LEN, "section descriptor")?;
        Ok(Self {
            section_offset: layout.u32(0)?,
            section_length: layout.u32(4)?,
            flags: layout.u32(12)?,
            section_type: layout.guid(16)?,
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

    /// The section type's name, or its GUID when `cperguid.h` doesn't name it.
    #[must_use]
    pub fn section_type_text(&self) -> String {
        self.section_type_name()
            .map_or_else(|| self.section_type.to_string(), str::to_owned)
    }
}
