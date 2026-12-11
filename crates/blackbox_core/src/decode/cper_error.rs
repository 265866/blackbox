/// Why a byte string isn't a whole UEFI Common Platform Error Record.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CperError {
    /// A part of the record is shorter than its layout.
    #[error("the CPER {part} needs {needed} bytes but has {len}")]
    Truncated {
        /// The part, such as `header` or `XPF_MCA_SECTION`.
        part: &'static str,
        /// The bytes its layout needs.
        needed: usize,
        /// The bytes it has.
        len: usize,
    },
    /// The first four bytes aren't `CPER`.
    #[error("the record starts with {found:02x?} rather than the CPER signature")]
    Signature {
        /// The bytes found.
        found: [u8; 4],
    },
    /// `SignatureEnd` isn't `0xffffffff`.
    #[error("the CPER SignatureEnd is {found:#x} rather than 0xffffffff")]
    SignatureEnd {
        /// The value found.
        found: u32,
    },
    /// `RecordLength` is past the end of the data, or too short for the section descriptors.
    #[error(
        "the CPER RecordLength is {declared} but the data holds {len} bytes and the header \
         and section descriptors need {minimum}"
    )]
    RecordLength {
        /// The length the header declares.
        declared: u32,
        /// The bytes given.
        len: usize,
        /// The bytes the header and its section descriptors take.
        minimum: usize,
    },
    /// A section descriptor points outside the record.
    #[error(
        "CPER section {index} at offset {offset} with length {length} runs past the record's \
         {record_length} bytes"
    )]
    SectionOutOfBounds {
        /// The section's index.
        index: u16,
        /// Its `SectionOffset`.
        offset: u32,
        /// Its `SectionLength`.
        length: u32,
        /// The record's `RecordLength`.
        record_length: u32,
    },
    /// A count in a section is larger than the layout allows.
    #[error("the CPER {part} {field} is {count}, more than the {max} its layout holds")]
    Count {
        /// The section, such as `XPF_MCA_SECTION`.
        part: &'static str,
        /// The count's field, such as `ExBankCount`.
        field: &'static str,
        /// The count found.
        count: u64,
        /// The largest count the layout holds.
        max: u64,
    },
}
