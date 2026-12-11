//! Tests of the decoders together: the real WHEA record in `fixtures/`, records built from
//! the CPER layouts, and the events around them.

use crate::decode::cper_error::CperError;
use crate::decode::cper_header::CperSeverity;
use crate::decode::cper_record::{CperRecord, SectionBody};
use crate::decode::cpu_vendor::CpuVendor;
use crate::decode::decode_report::DecodeReport;
use crate::decode::decoded_event::{DecodedEvent, Evidence, WheaRecord};
use crate::decode::event_record::{EventField, EventMessage, EventRecord};
use crate::decode::mca_error_code::McaErrorCode;
use crate::decode::mci_status::McaSeverity;
use crate::decode::smca_ipid::SmcaIpid;
use crate::decode::windows_messages::{NoMessages, WindowsMessages};
use crate::decode::{guid_name, hex_bytes};
use crate::utc_micros::{UtcMicros, UtcOffset};

/// The WHEA-Logger provider.
const WHEA: &str = "Microsoft-Windows-WHEA-Logger";

/// The real record, as `fixtures/whea-19-internal-parity.txt` describes.
fn real_record() -> Vec<u8> {
    let text = include_str!("fixtures/whea-19-internal-parity.txt");
    let mut digits = String::new();
    for line in text.lines() {
        if !line.starts_with('#') {
            digits.push_str(line.trim());
        }
    }
    hex_bytes::from_hex(&digits).expect("the fixture is hexadecimal")
}

/// Windows' message tables as this machine's `ntoskrnl.exe` and `ntdll.dll` give them, for
/// the codes these tests use.
#[derive(Debug)]
struct StandInMessages;

impl WindowsMessages for StandInMessages {
    fn bug_check_name(&self, code: u32) -> Option<String> {
        match code {
            0x1a => Some("MEMORY_MANAGEMENT".to_owned()),
            0x124 => Some("WHEA_UNCORRECTABLE_ERROR".to_owned()),
            0x7e => Some("SYSTEM_THREAD_EXCEPTION_NOT_HANDLED".to_owned()),
            _ => None,
        }
    }

    fn ntstatus_text(&self, status: u32) -> Option<String> {
        (status == 0xc000_001d).then(|| "{EXCEPTION} Illegal Instruction".to_owned())
    }
}

/// An event from `provider` with `event_id` and these named fields.
fn event(provider: &str, event_id: u32, fields: &[[&str; 2]]) -> EventRecord {
    EventRecord {
        provider: provider.to_owned(),
        event_id,
        version: 0,
        level: 3,
        time: UtcMicros::parse_utc("2026-12-08T05:13:35.642778Z").expect("valid"),
        channel: "System".to_owned(),
        record_id: 1,
        fields: fields
            .iter()
            .map(|&[name, value]| EventField {
                name: Some(name.to_owned()),
                value: value.to_owned(),
            })
            .collect(),
        binary: None,
        message: EventMessage::Unavailable("not rendered in tests".to_owned()),
    }
}

/// A WHEA-Logger event with `event_id`, `ErrorSource` and `record` as its `RawData`.
fn whea_event(event_id: u32, error_source: &str, record: &[u8]) -> EventRecord {
    use std::fmt::Write as _;

    let mut raw = String::new();
    for byte in record {
        write!(raw, "{byte:02X}").expect("a String takes any text");
    }
    event(
        WHEA,
        event_id,
        &[["ErrorSource", error_source], ["RawData", &raw]],
    )
}

/// The 16 bytes of the GUID written as `text`, as CPER stores it.
fn guid_bytes(text: &str) -> [u8; 16] {
    let digits: String = text.chars().filter(|&character| character != '-').collect();
    let bytes = hex_bytes::from_hex(&digits).expect("a GUID");
    let mut stored = [0; 16];
    stored[..4].copy_from_slice(&[bytes[3], bytes[2], bytes[1], bytes[0]]);
    stored[4..6].copy_from_slice(&[bytes[5], bytes[4]]);
    stored[6..8].copy_from_slice(&[bytes[7], bytes[6]]);
    stored[8..].copy_from_slice(&bytes[8..]);
    stored
}

/// A section for [`record`]: its type and body.
struct Section {
    guid: &'static str,
    body: Vec<u8>,
}

/// A CPER record with `severity` and `sections`, laid out as UEFI Appendix N says, the first
/// section marked primary.
fn record(severity: u32, sections: &[Section]) -> Vec<u8> {
    let count = sections.len();
    let mut offset = 128 + 72 * count;
    let bodies: usize = sections.iter().map(|section| section.body.len()).sum();
    let total = offset + bodies;
    let mut bytes = vec![0; 128];
    bytes[..4].copy_from_slice(b"CPER");
    bytes[4..6].copy_from_slice(&0x0210_u16.to_le_bytes());
    bytes[6..10].copy_from_slice(&u32::MAX.to_le_bytes());
    bytes[10..12].copy_from_slice(&u16::try_from(count).expect("few").to_le_bytes());
    bytes[12..16].copy_from_slice(&severity.to_le_bytes());
    bytes[20..24].copy_from_slice(&u32::try_from(total).expect("small").to_le_bytes());
    bytes[64..80].copy_from_slice(&guid_bytes("cf07c4bd-b789-4e18-b3c4-1f732cb57131"));
    for (index, section) in sections.iter().enumerate() {
        let mut descriptor = vec![0; 72];
        descriptor[..4].copy_from_slice(&u32::try_from(offset).expect("small").to_le_bytes());
        descriptor[4..8].copy_from_slice(
            &u32::try_from(section.body.len())
                .expect("small")
                .to_le_bytes(),
        );
        descriptor[8..10].copy_from_slice(&0x0300_u16.to_le_bytes());
        descriptor[12..16].copy_from_slice(&u32::from(index == 0).to_le_bytes());
        descriptor[16..32].copy_from_slice(&guid_bytes(section.guid));
        descriptor[48..52].copy_from_slice(&severity.to_le_bytes());
        bytes.extend_from_slice(&descriptor);
        offset += section.body.len();
    }
    for section in sections {
        bytes.extend_from_slice(&section.body);
    }
    bytes
}

/// A version 4 `XPF_MCA_SECTION` body.
fn xpf_mca(vendor: u32, bank: u32, status: u64, apic_id: u32, extended: &[u64]) -> Vec<u8> {
    let mut body = vec![0; 1192];
    body[..4].copy_from_slice(&4_u32.to_le_bytes());
    body[4..8].copy_from_slice(&vendor.to_le_bytes());
    body[36..40].copy_from_slice(&bank.to_le_bytes());
    body[40..48].copy_from_slice(&status.to_le_bytes());
    body[64..68].copy_from_slice(&u32::try_from(extended.len()).expect("few").to_le_bytes());
    body[68..72].copy_from_slice(&apic_id.to_le_bytes());
    for (index, register) in extended.iter().enumerate() {
        body[72 + 8 * index..80 + 8 * index].copy_from_slice(&register.to_le_bytes());
    }
    body
}

/// A Processor Generic section body giving `cpu_version` and `processor_id`.
fn processor_generic(cpu_version: u64, processor_id: u64) -> Vec<u8> {
    let mut body = vec![0; 192];
    body[..8].copy_from_slice(&((1_u64 << 6) | (1 << 8)).to_le_bytes());
    body[16..24].copy_from_slice(&cpu_version.to_le_bytes());
    body[152..160].copy_from_slice(&processor_id.to_le_bytes());
    body
}

#[test]
fn the_real_record_decodes_section_by_section() {
    let record = CperRecord::parse(&real_record()).expect("the real record decodes");
    let header = &record.header;
    assert_eq!(header.severity, CperSeverity::Corrected, "severity 2");
    assert_eq!(header.record_length, 1903, "length");
    assert_eq!(header.section_count, 4, "four sections");
    let names: Vec<Option<&str>> = record
        .sections
        .iter()
        .map(|section| section.descriptor.section_type_name())
        .collect();
    assert_eq!(
        names,
        [
            Some("PROCESSOR_GENERIC_ERROR_SECTION"),
            Some("XPF_PROCESSOR_ERROR_SECTION"),
            Some("XPF_MCA_SECTION"),
            Some("RECOVERY_INFO_SECTION"),
        ],
        "four sections"
    );
    assert!(
        record.sections[0].descriptor.is_primary(),
        "generic is primary"
    );

    let generic = record.processor_generic().expect("Processor Generic");
    assert_eq!(
        generic
            .cpu_signature()
            .map(|signature| signature.to_string())
            .as_deref(),
        Some("906ED"),
        "CPUVersion"
    );
    assert_eq!(
        generic.error_type_name().as_deref(),
        Some("Micro-Architectural Error"),
        "ErrorType 8"
    );

    assert_eq!(
        record.sections[1].body,
        SectionBody::Undecoded {
            length: 64,
            error: None
        },
        "the IA32/X64 section keeps its type name and length"
    );

    let mca = record.xpf_mca().expect("XPF_MCA_SECTION");
    assert_eq!(mca.cpu_vendor, CpuVendor::Intel, "Intel");
    assert_eq!(mca.bank_number, 0, "bank 0");
    assert_eq!(mca.status.raw(), 0x9000_0040_0001_0005, "MCi_STATUS");
    assert_eq!(mca.apic_id, 7, "APIC ID 7, as Event Viewer says");
    assert_eq!(mca.smca_ipid(), None, "no IPID on Intel");
    assert_eq!(
        mca.status.error_code(),
        McaErrorCode::InternalParity,
        "MCACOD 5"
    );
    assert_eq!(
        mca.status.severity(mca.cpu_vendor),
        McaSeverity::Corrected,
        "UC clear"
    );

    assert_eq!(
        record.sections[3].body,
        SectionBody::Undecoded {
            length: 0x27,
            error: None
        },
        "the recovery section keeps its length"
    );
}

#[test]
fn the_real_event_gives_the_documented_fingerprint() {
    let decoded = DecodedEvent::decode(whea_event(19, "1", &real_record()), &NoMessages);
    assert_eq!(
        decoded.fingerprint.search,
        "WHEA-Logger 19 Corrected Machine Check Internal parity error bank 0 MCi_STATUS \
         0x9000000000010005 GenuineIntel 906ED",
        "search string"
    );
    assert_eq!(
        decoded.fingerprint.grouping_key,
        "WHEA-Logger|19|source=1|bank=0|status=0x9000000000010005|vendor=GenuineIntel|\
         cpu=906ED|microcode=unknown",
        "grouping key"
    );
    assert_eq!(
        decoded.summary(),
        "Corrected Machine Check: Internal parity error, bank 0, APIC ID 7, corrected, \
         MCi_STATUS 0x9000004000010005 [VAL EN], corrected count 1, GenuineIntel 906ED",
        "summary"
    );
    let json = decoded.to_json().to_string();
    for part in [
        "\"error_code\": \"Internal parity error\"",
        "\"sections\": [\n          \"PROCESSOR_GENERIC_ERROR_SECTION\"",
    ] {
        assert!(json.contains(part), "{part} in {json}");
    }
    assert!(
        !json.contains("43504552"),
        "the record's raw bytes, which can identify the machine, stay out: {json}"
    );
}

#[test]
fn the_same_error_on_another_core_or_with_a_higher_count_groups_together() {
    let mut other_core = real_record();
    other_core[0x2a0 + 68] = 13;
    other_core[0x2a0 + 46] |= 0x02;
    let first = DecodedEvent::decode(whea_event(19, "1", &real_record()), &NoMessages);
    let second = DecodedEvent::decode(whea_event(19, "1", &other_core), &NoMessages);
    assert_eq!(
        first.fingerprint.grouping_key, second.fingerprint.grouping_key,
        "APIC ID and corrected count are left out of the key"
    );
    assert_eq!(
        first.fingerprint.search, second.fingerprint.search,
        "the search holds MCi_STATUS without the count, so repeats search the same"
    );
    assert_ne!(
        first.summary(),
        second.summary(),
        "the summary keeps MCi_STATUS as Event Viewer shows it"
    );
}

#[test]
fn an_event_without_a_record_falls_back_to_its_fields() {
    let decoded = DecodedEvent::decode(
        event(
            WHEA,
            19,
            &[
                ["ErrorSource", "1"],
                ["ApicId", "3"],
                ["MCABank", "0"],
                ["MciStat", "0x9000004000010005"],
            ],
        ),
        &NoMessages,
    );
    let Evidence::Whea(whea) = &decoded.evidence else {
        panic!("a WHEA event");
    };
    assert_eq!(whea.record, WheaRecord::Absent, "no RawData");
    assert_eq!(
        decoded.fingerprint.search,
        "WHEA-Logger 19 Corrected Machine Check Internal parity error bank 0 MCi_STATUS \
         0x9000004000010005",
        "no vendor without the record, so the count bits can't be told apart"
    );
}

#[test]
fn an_amd_smca_record_names_its_unit_type_and_xec() {
    let ipid = 0x0002_00b0_0010_0f00;
    let synd = 0x5a5a_0000;
    let status = 0x9c20_4000_0004_0135;
    let bytes = record(
        2,
        &[
            Section {
                guid: guid_name::PROCESSOR_GENERIC,
                body: processor_generic(0x00a2_0f10, 9),
            },
            Section {
                guid: guid_name::XPF_MCA,
                body: xpf_mca(2, 18, status, 9, &[ipid, synd]),
            },
        ],
    );
    let decoded = DecodedEvent::decode(whea_event(19, "1", &bytes), &NoMessages);
    let Evidence::Whea(whea) = &decoded.evidence else {
        panic!("a WHEA event");
    };
    let check = whea.machine_check.expect("a machine check");
    assert_eq!(check.vendor, Some(CpuVendor::Amd), "AMD");
    assert_eq!(check.ipid.map(SmcaIpid::hardware_id), Some(0xb0), "HWID");
    assert_eq!(check.ipid.map(SmcaIpid::mca_type), Some(2), "McaType");
    assert_eq!(check.synd, Some(synd), "SYND");
    assert_eq!(
        decoded.fingerprint.search,
        "WHEA-Logger 19 Corrected Machine Check Cache hierarchy error bank 18 MCi_STATUS \
         0x9C20400000040135 SMCA HWID 0xB0 McaType 0x2 XEC 0x4 AuthenticAMD A20F10",
        "search string"
    );
    assert_eq!(
        decoded.fingerprint.grouping_key,
        "WHEA-Logger|19|source=1|bank=18|status=0x9c20400000040135|smca=b0/2|\
         vendor=AuthenticAMD|cpu=A20F10|microcode=unknown",
        "AMD keeps bits 52:38, which aren't a count there"
    );
    assert!(
        decoded
            .summary()
            .contains("IPID 0x200b000100f00 (HWID 0xB0 McaType 0x2"),
        "{}",
        decoded.summary()
    );
}

#[test]
fn an_amd_smca_error_reported_by_another_core_groups_and_searches_the_same() {
    let ipid = 0x0007_00b0_0000_0000;
    let core_id_valid = 1 << 56;
    let decode_with_core = |core: u64| {
        let status = 0x9c20_4000_0004_0135 | core_id_valid | core << 32;
        let bytes = record(
            2,
            &[Section {
                guid: guid_name::XPF_MCA,
                body: xpf_mca(2, 6, status, 9, &[ipid, 0]),
            }],
        );
        DecodedEvent::decode(whea_event(19, "1", &bytes), &NoMessages)
    };
    let core_3 = decode_with_core(3);
    let core_5 = decode_with_core(5);
    assert_eq!(
        core_3.fingerprint, core_5.fingerprint,
        "ErrCoreId says which core reported, not what failed"
    );
    assert!(
        core_3
            .fingerprint
            .search
            .contains("MCi_STATUS 0x9C20400000040135"),
        "ErrCoreIdVal and ErrCoreId cleared: {}",
        core_3.fingerprint.search
    );
    assert_ne!(
        core_3.summary(),
        core_5.summary(),
        "the summary keeps the register as it was"
    );
}

#[test]
fn an_uncorrected_status_with_pcc_reads_as_fatal() {
    let bytes = record(
        1,
        &[Section {
            guid: guid_name::XPF_MCA,
            body: xpf_mca(1, 4, 0xbe00_0000_0080_0400, 2, &[]),
        }],
    );
    let decoded = DecodedEvent::decode(whea_event(18, "0", &bytes), &NoMessages);
    let Evidence::Whea(whea) = &decoded.evidence else {
        panic!("a WHEA event");
    };
    let record = whea.record.decoded().expect("decodes");
    assert_eq!(record.header.severity, CperSeverity::Fatal, "fatal record");
    let check = whea.machine_check.expect("a machine check");
    assert_eq!(
        check.status.severity(CpuVendor::Intel),
        McaSeverity::UncorrectedContextCorrupt,
        "UC and PCC"
    );
    assert_eq!(
        decoded.fingerprint.search,
        "WHEA-Logger 18 Machine Check Exception Internal timer error bank 4 MCi_STATUS \
         0xBE00000000800400 GenuineIntel",
        "search"
    );
    assert!(
        decoded.summary().contains(
            "uncorrected, processor context corrupt, MCi_STATUS 0xBE00000000800400 \
                       [VAL UC EN MISCV ADDRV PCC]"
        ),
        "{}",
        decoded.summary()
    );
}

/// A Processor Generic section body giving `ErrorType`, `Operation` and `Level`.
fn processor_generic_error(error_type: u8, operation: u8, level: u8) -> Vec<u8> {
    let mut body = vec![0; 192];
    body[..8].copy_from_slice(&((1_u64 << 2) | (1 << 3) | (1 << 5)).to_le_bytes());
    body[10] = error_type;
    body[11] = operation;
    body[13] = level;
    body
}

#[test]
fn firmware_first_processor_errors_of_different_types_stay_apart() {
    let decode = |error_type: u8| {
        let bytes = record(
            1,
            &[Section {
                guid: guid_name::PROCESSOR_GENERIC,
                body: processor_generic_error(error_type, 1, 2),
            }],
        );
        DecodedEvent::decode(whea_event(18, "8", &bytes), &NoMessages)
    };
    let cache = decode(0x01);
    let bus = decode(0x04);
    assert_eq!(
        cache.fingerprint.search,
        "WHEA-Logger 18 SCI-based generic error source PROCESSOR_GENERIC_ERROR_SECTION Cache \
         Error Data Read Level 2",
        "the type, operation and level by their UEFI names"
    );
    assert_eq!(
        cache.fingerprint.grouping_key,
        "WHEA-Logger|18|source=8|section=PROCESSOR_GENERIC_ERROR_SECTION|\
         processor_error=Cache Error/Data Read/Level 2|cpu=unknown|microcode=unknown",
        "grouping key"
    );
    assert_ne!(
        cache.fingerprint.grouping_key, bus.fingerprint.grouping_key,
        "a cache error and a bus error are different failures"
    );
    assert!(
        bus.fingerprint.search.contains("Bus Error"),
        "{}",
        bus.fingerprint.search
    );
    assert!(
        bus.summary().ends_with(": Bus Error, Data Read, Level 2"),
        "{}",
        bus.summary()
    );
    let unset = record(
        1,
        &[Section {
            guid: guid_name::PROCESSOR_GENERIC,
            body: vec![0; 192],
        }],
    );
    let unset = DecodedEvent::decode(whea_event(18, "8", &unset), &NoMessages);
    assert!(
        unset
            .fingerprint
            .search
            .ends_with("PROCESSOR_GENERIC_ERROR_SECTION"),
        "fields whose validation bits are clear stay out: {}",
        unset.fingerprint.search
    );
}

#[test]
fn a_pcie_section_decodes_its_device_and_error_status() {
    let mut body = vec![0; 208];
    let valid: u64 = 1 | (1 << 3) | (1 << 4) | (1 << 7);
    body[..8].copy_from_slice(&valid.to_le_bytes());
    body[8..12].copy_from_slice(&4_u32.to_le_bytes());
    body[24..26].copy_from_slice(&0x8086_u16.to_le_bytes());
    body[26..28].copy_from_slice(&0x1901_u16.to_le_bytes());
    body[28..31].copy_from_slice(&[0x00, 0x04, 0x06]);
    body[31] = 0;
    body[32] = 1;
    body[35] = 0;
    body[36] = 1;
    body[40..48].copy_from_slice(&0x0123_4567_89ab_cdef_u64.to_le_bytes());
    body[112 + 0x10..112 + 0x14].copy_from_slice(&0x0000_0001_u32.to_le_bytes());
    let bytes = record(
        2,
        &[Section {
            guid: guid_name::PCIE,
            body,
        }],
    );
    let parsed = CperRecord::parse(&bytes).expect("decodes");
    let pcie = parsed.pcie().expect("PCIe section");
    assert_eq!(pcie.port_type_name().as_deref(), Some("RootPort"), "port 4");
    let id = pcie.device_id.expect("device id");
    assert_eq!(id.vendor_id, 0x8086, "vendor");
    assert_eq!(id.device_id, 0x1901, "device");
    assert_eq!(id.device_number, 1, "device 1");
    assert_eq!(
        id.to_string(),
        "8086:1901 at 0000:00:01.0",
        "IDs and location"
    );
    let decoded = DecodedEvent::decode(whea_event(17, "4", &bytes), &NoMessages);
    assert_eq!(
        decoded.fingerprint.search,
        "WHEA-Logger 17 PCI Express Error PCIe RootPort VendorID 0x8086 DeviceID 0x1901 \
         CorrectableErrorStatus 0x00000001",
        "search"
    );
    assert!(
        !decoded
            .summary()
            .to_lowercase()
            .contains("0123456789abcdef"),
        "the serial number stays out of the summary"
    );
    let json = decoded.to_json().to_string().to_lowercase();
    assert!(
        !json.contains("efcdab8967452301") && !json.contains("0123456789abcdef"),
        "the serial number stays out of the JSON, as docs/usage.md says: {json}"
    );
}

#[test]
fn a_memory_section_names_its_error_type() {
    let mut body = vec![0; 80];
    let valid: u64 = (1 << 3) | (1 << 4) | (1 << 5) | (1 << 14);
    body[..8].copy_from_slice(&valid.to_le_bytes());
    body[34..36].copy_from_slice(&1_u16.to_le_bytes());
    body[36..38].copy_from_slice(&2_u16.to_le_bytes());
    body[72] = 2;
    let bytes = record(
        2,
        &[Section {
            guid: guid_name::MEMORY,
            body,
        }],
    );
    let decoded = DecodedEvent::decode(whea_event(47, "2", &bytes), &NoMessages);
    assert_eq!(
        decoded.fingerprint.search, "WHEA-Logger 47 Corrected Platform Error Memory Single-bit ECC",
        "search"
    );
    assert_eq!(
        decoded.summary(),
        "Corrected Platform Error: Memory error Single-bit ECC, Node 0, Card 1, Module 2",
        "summary"
    );
}

#[test]
fn an_unknown_section_type_is_kept_as_guid_and_length() {
    let unknown = "01234567-89ab-cdef-0123-456789abcdef";
    let bytes = record(
        3,
        &[Section {
            guid: unknown,
            body: vec![0xaa; 40],
        }],
    );
    let parsed = CperRecord::parse(&bytes).expect("an unknown section is no error");
    assert_eq!(
        parsed.sections[0].body,
        SectionBody::Undecoded {
            length: 40,
            error: None
        },
        "length kept"
    );
    assert_eq!(
        parsed.sections[0].descriptor.section_type.to_string(),
        unknown,
        "GUID kept"
    );
    let decoded = DecodedEvent::decode(whea_event(3, "5", &bytes), &NoMessages);
    assert_eq!(
        decoded.fingerprint.search,
        format!("WHEA-Logger 3 Other types of error sources {unknown}"),
        "the GUID is the searchable part"
    );
}

#[test]
fn every_truncation_of_the_real_record_is_an_error() {
    let bytes = real_record();
    for len in 0..bytes.len() {
        assert!(
            CperRecord::parse(&bytes[..len]).is_err(),
            "{len} of {} bytes",
            bytes.len()
        );
    }
}

#[test]
fn damaged_records_are_errors_not_panics() {
    let good = real_record();
    let mut signature = good.clone();
    signature[0] = b'X';
    assert!(
        matches!(
            CperRecord::parse(&signature),
            Err(CperError::Signature { .. })
        ),
        "signature"
    );
    let mut signature_end = good.clone();
    signature_end[6] = 0;
    assert!(
        matches!(
            CperRecord::parse(&signature_end),
            Err(CperError::SignatureEnd { .. })
        ),
        "SignatureEnd"
    );
    let mut many_sections = good.clone();
    many_sections[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(
        matches!(
            CperRecord::parse(&many_sections),
            Err(CperError::RecordLength { .. })
        ),
        "65535 descriptors don't fit"
    );
    let mut far_section = good.clone();
    far_section[128..132].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(
        matches!(
            CperRecord::parse(&far_section),
            Err(CperError::SectionOutOfBounds { index: 0, .. })
        ),
        "a section past the end"
    );
    for index in 0..good.len() {
        for value in [0x00, 0xff, 0x80] {
            let mut damaged = good.clone();
            damaged[index] = value;
            let decoded = DecodedEvent::decode(whea_event(19, "1", &damaged), &NoMessages);
            assert!(!decoded.to_json().to_string().is_empty(), "byte {index}");
        }
    }
}

#[test]
fn a_whea_event_with_bad_raw_data_says_so() {
    let not_hex = DecodedEvent::decode(event(WHEA, 19, &[["RawData", "not hex"]]), &NoMessages);
    assert_eq!(
        not_hex.summary(),
        "WHEA error: RawData is not hexadecimal",
        "not hex"
    );
    let short = DecodedEvent::decode(whea_event(19, "1", b"CPER"), &NoMessages);
    assert_eq!(
        short.summary(),
        "Corrected Machine Check: RawData is not a CPER record (the CPER header needs 128 \
         bytes but has 4)",
        "too short"
    );
    assert_eq!(
        short.fingerprint.search, "WHEA-Logger 19 Corrected Machine Check",
        "what is known"
    );
}

/// `BugCheck` event 1001 as this machine logged it on 2026-10-29, with the pointer in
/// parameter 2 and the report ID replaced by made-up values.
fn wer_bug_check() -> EventRecord {
    event(
        "Microsoft-Windows-WER-SystemErrorReporting",
        1001,
        &[
            [
                "param1",
                "0x0000001a (0x0000000000009696, 0xffffa50012345670, 0x0000000000000000, \
                 0x0000000000000000)",
            ],
            ["param2", r"C:\Windows\MEMORY.DMP"],
            ["param3", "00000000-1111-2222-3333-444444444444"],
        ],
    )
}

/// Kernel-Power event 41 after the same bug check, with parameter 2 replaced the same way.
fn kernel_power_after_bug_check() -> EventRecord {
    event(
        "Microsoft-Windows-Kernel-Power",
        41,
        &[
            ["BugcheckCode", "26"],
            ["BugcheckParameter1", "0x9696"],
            ["BugcheckParameter2", "0xffffa50012345670"],
            ["BugcheckParameter3", "0x0"],
            ["BugcheckParameter4", "0x0"],
            ["SleepInProgress", "0"],
            ["PowerButtonTimestamp", "0"],
            ["LongPowerButtonPressDetected", "false"],
        ],
    )
}

#[test]
fn a_bug_check_and_its_restart_share_a_fingerprint() {
    let wer = DecodedEvent::decode(wer_bug_check(), &StandInMessages);
    let restart = DecodedEvent::decode(kernel_power_after_bug_check(), &StandInMessages);
    assert_eq!(
        wer.fingerprint.search, "BSOD 0x1A MEMORY_MANAGEMENT 0x9696",
        "the brief's example"
    );
    assert_eq!(
        wer.fingerprint, restart.fingerprint,
        "1001 and 41 describe the same crash"
    );
    assert_eq!(
        wer.fingerprint.grouping_key, "BSOD|code=0x1a|p1=0x9696|cpu=unknown|microcode=unknown",
        "grouping key"
    );
    assert_eq!(
        wer.summary(),
        "Bug check 0x1A (0x9696, 0xffffa50012345670, 0x0, 0x0) MEMORY_MANAGEMENT",
        "summary"
    );
    assert_eq!(
        restart.summary(),
        "Windows restarted without shutting down cleanly, after bug check 0x1A (0x9696, \
         0xffffa50012345670, 0x0, 0x0) MEMORY_MANAGEMENT",
        "restart summary"
    );
    let unnamed = DecodedEvent::decode(wer_bug_check(), &NoMessages);
    assert_eq!(
        unnamed.fingerprint.search, "BSOD 0x1A 0x9696",
        "without a message table the code stays a number"
    );
}

#[test]
fn ntstatus_parameters_get_windows_text() {
    let decoded = DecodedEvent::decode(
        event(
            "Microsoft-Windows-WER-SystemErrorReporting",
            1001,
            &[[
                "param1",
                "0x0000007e (0xffffffffc000001d, 0xfffff80000000000, 0x0, 0x0)",
            ]],
        ),
        &StandInMessages,
    );
    assert_eq!(
        decoded.fingerprint.search, "BSOD 0x7E SYSTEM_THREAD_EXCEPTION_NOT_HANDLED",
        "a sign-extended status is 64 bits, so it stays out"
    );
    let decoded = DecodedEvent::decode(
        event(
            "Microsoft-Windows-WER-SystemErrorReporting",
            1001,
            &[[
                "param1",
                "0x0000007e (0x00000000c000001d, 0xfffff80000000000, 0x0, 0x0)",
            ]],
        ),
        &StandInMessages,
    );
    assert_eq!(
        decoded.fingerprint.search, "BSOD 0x7E SYSTEM_THREAD_EXCEPTION_NOT_HANDLED 0xC000001D",
        "the exception code"
    );
    assert!(
        decoded
            .summary()
            .ends_with("; parameter 1 is NTSTATUS 0xC000001D: {EXCEPTION} Illegal Instruction"),
        "{}",
        decoded.summary()
    );
}

#[test]
fn a_restart_without_a_bug_check_says_which_button_fields_were_set() {
    let decoded = DecodedEvent::decode(
        event(
            "Microsoft-Windows-Kernel-Power",
            41,
            &[
                ["BugcheckCode", "0"],
                ["BugcheckParameter1", "0x0"],
                ["BugcheckParameter2", "0x0"],
                ["BugcheckParameter3", "0x0"],
                ["BugcheckParameter4", "0x0"],
                ["SleepInProgress", "0"],
                ["PowerButtonTimestamp", "134079336000000000"],
                ["LongPowerButtonPressDetected", "false"],
            ],
        ),
        &StandInMessages,
    );
    assert_eq!(
        decoded.fingerprint.search, "Kernel-Power 41 BugcheckCode 0 PowerButtonTimestamp",
        "the timestamp's value is left out"
    );
    assert_eq!(
        decoded.summary(),
        "Windows restarted without shutting down cleanly, and recorded no bug check; the \
         power button was pressed",
        "summary"
    );
    let malformed = DecodedEvent::decode(
        event(
            "Microsoft-Windows-WER-SystemErrorReporting",
            1001,
            &[["param1", "garbage"]],
        ),
        &StandInMessages,
    );
    assert!(
        matches!(malformed.evidence, Evidence::Undecoded(_)),
        "unrecognized param1"
    );
    let unreadable = DecodedEvent::decode(
        event(
            "Microsoft-Windows-Kernel-Power",
            41,
            &[["BugcheckCode", "26"], ["BugcheckParameter1", "not hex"]],
        ),
        &StandInMessages,
    );
    assert_eq!(
        unreadable.summary(),
        "Not decoded: its BugcheckCode is 26 but its BugcheckParameter fields don't read",
        "a bug check never passes for a restart without one"
    );
    let no_code = DecodedEvent::decode(
        event("Microsoft-Windows-Kernel-Power", 41, &[]),
        &StandInMessages,
    );
    assert_eq!(
        no_code.summary(),
        "Not decoded: it has no BugcheckCode field",
        "no code"
    );
    assert_eq!(
        malformed.fingerprint.search, "WER-SystemErrorReporting 1001",
        "provider and ID"
    );
}

#[test]
fn the_report_lists_events_then_groups() {
    let mut later = whea_event(19, "1", &real_record());
    later.time = UtcMicros::parse_utc("2026-12-09T00:00:00Z").expect("valid");
    let events = [
        DecodedEvent::decode(whea_event(19, "1", &real_record()), &NoMessages),
        DecodedEvent::decode(later, &NoMessages),
        DecodedEvent::decode(wer_bug_check(), &StandInMessages),
    ];
    let report = DecodeReport {
        events: &events,
        zone: &UtcOffset::UTC,
    }
    .to_string();
    assert!(
        report.starts_with(
            "2026-12-08 05:13:35.642 UTC+00:00  Microsoft-Windows-WHEA-Logger 19\n  \
             Corrected Machine Check: Internal parity error, bank 0"
        ),
        "{report}"
    );
    assert!(
        report.contains(
            "3 events, 2 distinct fingerprints:\n    2 x  2026-12-08 05:13:35.642 UTC+00:00 to \
             2026-12-09 00:00:00.000 UTC+00:00  WHEA-Logger 19 Corrected Machine Check"
        ),
        "{report}"
    );
    assert!(
        report.ends_with("BSOD 0x1A MEMORY_MANAGEMENT 0x9696\n"),
        "{report}"
    );
}

/// The real record with one more section, `body` of type `guid`, after its own four.
fn real_record_with_extra_section(guid: &str, body: &[u8]) -> Vec<u8> {
    let real = real_record();
    let old_count = usize::from(u16::from_le_bytes([real[10], real[11]]));
    let descriptors_end = 128 + 72 * old_count;
    let shift = u32::try_from(72 + body.len()).expect("small");
    let mut bytes = real[..descriptors_end].to_vec();
    bytes[10..12].copy_from_slice(&u16::try_from(old_count + 1).expect("few").to_le_bytes());
    let length = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]) + shift;
    bytes[20..24].copy_from_slice(&length.to_le_bytes());
    for index in 0..old_count {
        let at = 128 + 72 * index;
        let offset = u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        bytes[at..at + 4].copy_from_slice(&(offset + 72).to_le_bytes());
    }
    let mut descriptor = vec![0; 72];
    let extra_offset = u32::try_from(real.len() + 72).expect("small");
    descriptor[..4].copy_from_slice(&extra_offset.to_le_bytes());
    descriptor[4..8].copy_from_slice(&u32::try_from(body.len()).expect("small").to_le_bytes());
    descriptor[16..32].copy_from_slice(&guid_bytes(guid));
    bytes.extend_from_slice(&descriptor);
    bytes.extend_from_slice(&real[descriptors_end..]);
    bytes.extend_from_slice(body);
    bytes
}

#[test]
fn a_short_section_is_left_undecoded_and_the_others_still_decode() {
    let bytes = real_record_with_extra_section(guid_name::MEMORY, &[0; 20]);
    let record = CperRecord::parse(&bytes).expect("one short section doesn't reject the record");
    assert_eq!(
        record.sections.len(),
        5,
        "the four real sections and the short one"
    );
    assert_eq!(
        record.sections[4].body,
        SectionBody::Undecoded {
            length: 20,
            error: Some(CperError::Truncated {
                part: "MEMORY_ERROR_SECTION",
                needed: 73,
                len: 20
            })
        },
        "the short section keeps its error"
    );
    assert_eq!(
        record.xpf_mca().map(|mca| mca.status.raw()),
        Some(0x9000_0040_0001_0005),
        "the machine check still decodes"
    );
    let decoded = DecodedEvent::decode(whea_event(19, "1", &bytes), &NoMessages);
    let real = DecodedEvent::decode(whea_event(19, "1", &real_record()), &NoMessages);
    assert_eq!(
        decoded.fingerprint, real.fingerprint,
        "the fingerprint comes from the sections that decoded"
    );
    assert!(
        decoded.summary().ends_with(
            "; not decoded: MEMORY_ERROR_SECTION: the CPER MEMORY_ERROR_SECTION needs 73 bytes \
             but has 20"
        ),
        "{}",
        decoded.summary()
    );
    assert!(
        decoded
            .to_json()
            .to_string()
            .contains("\"section_errors\": [\n          \"MEMORY_ERROR_SECTION: the CPER"),
        "{}",
        decoded.to_json()
    );

    let mut short_mca = real_record();
    short_mca[128 + 2 * 72 + 4..128 + 2 * 72 + 8].copy_from_slice(&100_u32.to_le_bytes());
    let record = CperRecord::parse(&short_mca).expect("an MCA section cut to 100 bytes");
    assert!(
        matches!(
            record.sections[2].body,
            SectionBody::Undecoded {
                error: Some(CperError::Truncated {
                    part: "XPF_MCA_SECTION",
                    ..
                }),
                ..
            }
        ),
        "the MCA section is undecoded"
    );
    assert!(
        record.processor_generic().is_some(),
        "Processor Generic still decodes"
    );
}
