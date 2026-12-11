//! Generic decoding of what Windows records about a failure: WHEA hardware errors as UEFI
//! CPER records and machine check registers, bug checks, and unexpected restarts, each turned
//! into a fingerprint to search for and to group repeats by.
//!
//! Nothing here maps an error code to a cause. Codes are named by the specification or header
//! that defines them (UEFI Appendix N, the Intel SDM's MCA error codes, the Windows SDK's
//! `cper.h`, `cperguid.h` and `wheadef.h`) or, for bug checks and NTSTATUS codes, by Windows'
//! own message tables through [`WindowsMessages`].

mod bug_check;
mod cper_error;
mod cper_header;
mod cper_record;
mod cpu_signature;
mod cpu_vendor;
mod crash_query;
mod decode_report;
mod decoded_event;
mod event_record;
mod fingerprint;
mod fixed_layout;
mod guid;
mod guid_name;
mod hex_bytes;
mod json;
mod mca_error_code;
mod mci_status;
mod memory_error_section;
mod pcie_error_section;
mod processor_generic_section;
mod section_descriptor;
mod smca_ipid;
mod whea_error_source;
mod windows_messages;
mod xml_element;
mod xpf_mca_section;
mod xpf_processor_section;

#[cfg(test)]
mod tests;

pub use bug_check::{BugCheck, StatusParameter};
pub use cper_error::CperError;
pub use cper_header::{CperHeader, CperSeverity, CperTimestamp};
pub use cper_record::{CperRecord, CperSection, SectionBody};
pub use cpu_signature::CpuSignature;
pub use cpu_vendor::CpuVendor;
pub use crash_query::CrashQuery;
pub use decode_report::DecodeReport;
pub use decoded_event::{
    DecodedEvent, Evidence, MachineCheck, NamedBugCheck, NamedStatus, RestartEvidence,
    WheaEvidence, WheaRecord,
};
pub use event_record::{EventField, EventMessage, EventRecord, EventXmlError};
pub use fingerprint::Fingerprint;
pub use guid::Guid;
pub use json::{Json, JsonMember, JsonObject};
pub use mca_error_code::McaErrorCode;
pub use mci_status::{McaSeverity, MciStatus};
pub use memory_error_section::MemoryErrorSection;
pub use pcie_error_section::{PcieAdvancedErrors, PcieDeviceId, PcieErrorSection};
pub use processor_generic_section::ProcessorGenericSection;
pub use section_descriptor::SectionDescriptor;
pub use smca_ipid::SmcaIpid;
pub use whea_error_source::WheaErrorSource;
pub use windows_messages::{NoMessages, WindowsMessages};
pub use xml_element::XmlError;
pub use xpf_mca_section::{McaBank, XpfMcaSection, XpfRecoveryInfo};
pub use xpf_processor_section::{XpfProcInfo, XpfProcessorSection};
