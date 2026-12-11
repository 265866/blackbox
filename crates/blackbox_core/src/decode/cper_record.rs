use crate::decode::cper_error::CperError;
use crate::decode::cper_header::{CperHeader, HEADER_LEN};
use crate::decode::guid_name;
use crate::decode::json::{Json, JsonObject};
use crate::decode::memory_error_section::MemoryErrorSection;
use crate::decode::pcie_error_section::PcieErrorSection;
use crate::decode::processor_generic_section::ProcessorGenericSection;
use crate::decode::section_descriptor::{DESCRIPTOR_LEN, SectionDescriptor};
use crate::decode::xpf_mca_section::XpfMcaSection;
use crate::decode::xpf_processor_section::XpfProcessorSection;

/// A UEFI Common Platform Error Record, UEFI Appendix N: the `RawData` of every WHEA-Logger
/// event, and what `!errrec` prints in the debugger.
///
/// Sections whose type this decodes get their fields; any other section, of a type
/// `cperguid.h` names or not, keeps its type and length, so a new kind of record still
/// decodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CperRecord {
    /// The record header.
    pub header: CperHeader,
    /// The sections, in the order of their descriptors.
    pub sections: Vec<CperSection>,
}

/// One section: its descriptor and what its body holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CperSection {
    /// The section descriptor.
    pub descriptor: SectionDescriptor,
    /// The section body.
    pub body: SectionBody,
}

/// A section's body, decoded by its section type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionBody {
    /// `PROCESSOR_GENERIC_ERROR_SECTION`.
    ProcessorGeneric(ProcessorGenericSection),
    /// `XPF_PROCESSOR_ERROR_SECTION`, the UEFI IA32/X64 processor-specific section.
    XpfProcessor(XpfProcessorSection),
    /// `XPF_MCA_SECTION`, Microsoft's machine check section.
    XpfMca(Box<XpfMcaSection>),
    /// `MEMORY_ERROR_SECTION`.
    Memory(MemoryErrorSection),
    /// `PCIEXPRESS_ERROR_SECTION`.
    Pcie(PcieErrorSection),
    /// A section this doesn't decode, kept as its length; its type is in its descriptor.
    Undecoded {
        /// `SectionLength`.
        length: u32,
    },
}

impl CperRecord {
    /// The record in `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when the header's signatures are wrong, `RecordLength` is past the end
    /// of `bytes` or too short for the descriptors, a section lies outside the record, or a
    /// section of a type this decodes is shorter than its layout.
    pub fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let header = CperHeader::parse(bytes)?;
        let minimum = HEADER_LEN + usize::from(header.section_count) * DESCRIPTOR_LEN;
        let declared = usize::try_from(header.record_length).unwrap_or(usize::MAX);
        let record = bytes
            .get(..declared)
            .filter(|_| declared >= minimum)
            .ok_or(CperError::RecordLength {
                declared: header.record_length,
                len: bytes.len(),
                minimum,
            })?;
        let mut sections = Vec::with_capacity(usize::from(header.section_count));
        for index in 0..header.section_count {
            let at = HEADER_LEN + usize::from(index) * DESCRIPTOR_LEN;
            let descriptor = SectionDescriptor::parse(&record[at..])?;
            let out_of_bounds = CperError::SectionOutOfBounds {
                index,
                offset: descriptor.section_offset,
                length: descriptor.section_length,
                record_length: header.record_length,
            };
            let start = usize::try_from(descriptor.section_offset).map_err(|_| out_of_bounds)?;
            let len = usize::try_from(descriptor.section_length).map_err(|_| out_of_bounds)?;
            let body_bytes = start
                .checked_add(len)
                .and_then(|end| record.get(start..end))
                .ok_or(out_of_bounds)?;
            let body = SectionBody::parse(&descriptor, body_bytes)?;
            sections.push(CperSection { descriptor, body });
        }
        Ok(Self { header, sections })
    }

    /// The first section of each kind, when the record has one.
    #[must_use]
    pub fn processor_generic(&self) -> Option<&ProcessorGenericSection> {
        self.sections
            .iter()
            .find_map(|section| match &section.body {
                SectionBody::ProcessorGeneric(body) => Some(body),
                _ => None,
            })
    }

    /// The first `XPF_MCA_SECTION`, when the record has one.
    #[must_use]
    pub fn xpf_mca(&self) -> Option<&XpfMcaSection> {
        self.sections
            .iter()
            .find_map(|section| match &section.body {
                SectionBody::XpfMca(body) => Some(body.as_ref()),
                _ => None,
            })
    }

    /// The first `MEMORY_ERROR_SECTION`, when the record has one.
    #[must_use]
    pub fn memory(&self) -> Option<&MemoryErrorSection> {
        self.sections
            .iter()
            .find_map(|section| match &section.body {
                SectionBody::Memory(body) => Some(body),
                _ => None,
            })
    }

    /// The first `PCIEXPRESS_ERROR_SECTION`, when the record has one.
    #[must_use]
    pub fn pcie(&self) -> Option<&PcieErrorSection> {
        self.sections
            .iter()
            .find_map(|section| match &section.body {
                SectionBody::Pcie(body) => Some(body),
                _ => None,
            })
    }

    /// The section the record marks primary, or else its first.
    #[must_use]
    pub fn primary_section(&self) -> Option<&CperSection> {
        self.sections
            .iter()
            .find(|section| section.descriptor.is_primary())
            .or_else(|| self.sections.first())
    }

    /// The record as JSON.
    #[must_use]
    pub fn to_json(&self) -> Json {
        JsonObject::new()
            .with("header", self.header.to_json())
            .with(
                "sections",
                Json::array(&self.sections, |section| {
                    JsonObject::new()
                        .with("descriptor", section.descriptor.to_json())
                        .with("body", section.body.to_json())
                        .build()
                }),
            )
            .build()
    }
}

impl SectionBody {
    /// The body of the section `descriptor` describes, in `bytes`.
    fn parse(descriptor: &SectionDescriptor, bytes: &[u8]) -> Result<Self, CperError> {
        let kind = &descriptor.section_type;
        Ok(if guid_name::is(kind, guid_name::PROCESSOR_GENERIC) {
            Self::ProcessorGeneric(ProcessorGenericSection::parse(bytes)?)
        } else if guid_name::is(kind, guid_name::XPF_PROCESSOR) {
            Self::XpfProcessor(XpfProcessorSection::parse(bytes)?)
        } else if guid_name::is(kind, guid_name::XPF_MCA) {
            Self::XpfMca(Box::new(XpfMcaSection::parse(bytes)?))
        } else if guid_name::is(kind, guid_name::MEMORY) {
            Self::Memory(MemoryErrorSection::parse(bytes)?)
        } else if guid_name::is(kind, guid_name::PCIE) {
            Self::Pcie(PcieErrorSection::parse(bytes)?)
        } else {
            Self::Undecoded {
                length: descriptor.section_length,
            }
        })
    }

    /// The body as JSON.
    #[must_use]
    pub fn to_json(&self) -> Json {
        match self {
            Self::ProcessorGeneric(body) => body.to_json(),
            Self::XpfProcessor(body) => body.to_json(),
            Self::XpfMca(body) => body.to_json(),
            Self::Memory(body) => body.to_json(),
            Self::Pcie(body) => body.to_json(),
            Self::Undecoded { length } => JsonObject::new()
                .with("undecoded", Json::Bool(true))
                .with("length", Json::number(u64::from(*length)))
                .build(),
        }
    }
}
