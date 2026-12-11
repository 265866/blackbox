use crate::decode::guid::Guid;

/// A GUID that the Windows SDK's `cperguid.h` names, with its macro name minus `_GUID`.
///
/// These name the CPER namespaces, section types, notification types, record creators and
/// check types, as `cperguid.h` defines them; they say what a part of the record is, never what
/// caused an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GuidName {
    /// The GUID as the comment above its `DEFINE_GUID` writes it.
    text: &'static str,
    /// The macro's name minus `_GUID`.
    name: &'static str,
}

/// `PROCESSOR_GENERIC_ERROR_SECTION_GUID`.
pub(crate) const PROCESSOR_GENERIC: &str = "9876ccad-47b4-4bdb-b65e-16f193c4f3db";
/// `XPF_PROCESSOR_ERROR_SECTION_GUID`, the UEFI IA32/X64 processor-specific section.
pub(crate) const XPF_PROCESSOR: &str = "dc3ea0b0-a144-4797-b95b-53fa242b6e1d";
/// `XPF_MCA_SECTION_GUID`, Microsoft's machine check section.
pub(crate) const XPF_MCA: &str = "8a1e1d01-42f9-4557-9c33-565e5cc3f7e8";
/// `MEMORY_ERROR_SECTION_GUID`, the UEFI platform memory section.
pub(crate) const MEMORY: &str = "a5bc1114-6f64-4ede-b863-3e83ed7c83b1";
/// `PCIEXPRESS_ERROR_SECTION_GUID`.
pub(crate) const PCIE: &str = "d995e954-bbc1-430f-ad91-b44dcb3c6f35";

/// The section types in `cperguid.h`.
const SECTION_TYPES: &[GuidName] = &[
    named(PROCESSOR_GENERIC, "PROCESSOR_GENERIC_ERROR_SECTION"),
    named(XPF_PROCESSOR, "XPF_PROCESSOR_ERROR_SECTION"),
    named(
        "e429faf1-3cb7-11d4-bca7-0080c73c8881",
        "IPF_PROCESSOR_ERROR_SECTION",
    ),
    named(
        "e19e3d16-bc11-11e4-9caa-c2051d5d46b0",
        "ARM_PROCESSOR_ERROR_SECTION",
    ),
    named(MEMORY, "MEMORY_ERROR_SECTION"),
    named(PCIE, "PCIEXPRESS_ERROR_SECTION"),
    named(
        "c5753963-3b84-4095-bf78-eddad3f9c9dd",
        "PCIXBUS_ERROR_SECTION",
    ),
    named(
        "eb5e4685-ca66-4769-b6a2-26068b001326",
        "PCIXDEVICE_ERROR_SECTION",
    ),
    named(
        "81212a96-09ed-4996-9471-8d729c8e69ed",
        "FIRMWARE_ERROR_RECORD_REFERENCE",
    ),
    named("81687003-dbfd-4728-9ffd-f0904f97597d", "PMEM_ERROR_SECTION"),
    named(
        "85183a8b-9c41-429c-939c-5c3c087ca280",
        "MU_TELEMETRY_SECTION",
    ),
    named(
        "c34832a1-02c3-4c52-a9f1-9f1d5d7723fc",
        "RECOVERY_INFO_SECTION",
    ),
    named(
        "990b31e9-541a-4db0-a42f-837d344f6923",
        "WHEA_DEVICE_ERROR_SUMMARY",
    ),
    named(
        "6f3380d1-6eb0-497f-a578-4d4c65a71617",
        "IPF_SAL_RECORD_SECTION",
    ),
    named(XPF_MCA, "XPF_MCA_SECTION"),
    named("e71254e7-c1b9-4940-ab76-909703a4320f", "NMI_SECTION"),
    named("e71254e8-c1b9-4940-ab76-909703a4320f", "GENERIC_SECTION"),
    named(
        "1c15b445-9b06-4667-ac25-33c056b88803",
        "IPMI_MSR_DUMP_SECTION",
    ),
    named(
        "e71254e9-c1b9-4940-ab76-909703a4320f",
        "WHEA_ERROR_PACKET_SECTION",
    ),
    named(
        "ec49534b-30e7-4358-972f-eca6958fae3b",
        "WHEA_DPC_CAPABILITY_SECTION",
    ),
    named(
        "e96eca99-53e2-4f52-9be7-d2dbe9508ed0",
        "PCIE_CORRECTABLE_ERROR_SUMMARY_SECTION",
    ),
    named(
        "0e36c93e-ca15-4a83-ba8a-cbe80f7f0017",
        "MEMORY_CORRECTABLE_ERROR_SUMMARY_SECTION",
    ),
    named("f5fe48a6-84ce-4c1e-aa64-20c9a53099f1", "SEA_SECTION"),
    named("f2a4a152-9c6d-4020-aecf-7695b389251b", "SEI_SECTION"),
    named(
        "dd060800-f6e1-4204-ac27-c4bca9568402",
        "PCI_RECOVERY_SECTION",
    ),
    named(
        "e3ebf4a2-df50-4708-b2d7-0b29ec2f7aa9",
        "ARM_RAS_NODE_SECTION",
    ),
    named(
        "e16edb28-6113-4263-a41d-e53f8de78751",
        "MEMORY_ERROR_EXT_SECTION_INTEL",
    ),
];

/// The notification types in `cperguid.h`: how the error reached the operating system.
const NOTIFY_TYPES: &[GuidName] = &[
    named("2dce8bb1-bdd7-450e-b9ad-9cf4ebd4f890", "CMC_NOTIFY_TYPE"),
    named("4e292f96-d843-4a55-a8c2-d481f27ebeee", "CPE_NOTIFY_TYPE"),
    named("e8f56ffe-919c-4cc5-ba88-65abe14913bb", "MCE_NOTIFY_TYPE"),
    named("cf93c01f-1a16-4dfc-b8bc-9c4daf67c104", "PCIe_NOTIFY_TYPE"),
    named("cc5263e8-9308-454a-89d0-340bd39bc98e", "INIT_NOTIFY_TYPE"),
    named("5bad89ff-b7e6-42c9-814a-cf2485d6e98a", "NMI_NOTIFY_TYPE"),
    named("3d61a466-ab40-409a-a698-f362d464b38f", "BOOT_NOTIFY_TYPE"),
    named("9a78788a-bbe8-11e4-809e-67611e5d46b0", "SEA_NOTIFY_TYPE"),
    named("5c284c81-b0ae-4e87-a322-b04c85624323", "SEI_NOTIFY_TYPE"),
    named("09a9d5ac-5204-4214-96e5-94992e752bcd", "PEI_NOTIFY_TYPE"),
    named("487565ba-6494-4367-95ca-4eff893522f6", "BMC_NOTIFY_TYPE"),
    named("e9d59197-94ee-4a4f-8ad8-9b7d8bd93d2e", "SCI_NOTIFY_TYPE"),
    named(
        "0033f803-2e70-4e88-992c-6f26daf3db7a",
        "DEVICE_DRIVER_NOTIFY_TYPE",
    ),
    named("919448b2-3739-4b7f-a8f1-e0062805c2a3", "CMCI_NOTIFY_TYPE"),
    named(
        "3e62a467-ab40-409a-a698-f362d464b38f",
        "GENERIC_NOTIFY_TYPE",
    ),
];

/// The record creators in `cperguid.h`.
const CREATORS: &[GuidName] = &[
    named(
        "cf07c4bd-b789-4e18-b3c4-1f732cb57131",
        "WHEA_RECORD_CREATOR",
    ),
    named(
        "57217c8d-5e66-44fb-8033-9b74cacedf5b",
        "DEFAULT_DEVICE_DRIVER_CREATOR",
    ),
];

/// The processor check information types in `cperguid.h`.
const CHECK_TYPES: &[GuidName] = &[
    named("a55701f5-e3ef-43de-ac72-249b573fad2c", "WHEA_CACHECHECK"),
    named("fc06b535-5e1f-4562-9f25-0a3b9adb63c3", "WHEA_TLBCHECK"),
    named("1cf3f8b3-c5b1-49a2-aa59-5eef92ffa63c", "WHEA_BUSCHECK"),
    named("48ab7f57-dc34-4f6c-a7d3-b0b5b0a74314", "WHEA_MSCHECK"),
];

const fn named(text: &'static str, name: &'static str) -> GuidName {
    GuidName { text, name }
}

/// The name `cperguid.h` gives section type `guid`.
pub(crate) fn section_type(guid: &Guid) -> Option<&'static str> {
    find(SECTION_TYPES, guid)
}

/// The name `cperguid.h` gives notification type `guid`.
pub(crate) fn notify_type(guid: &Guid) -> Option<&'static str> {
    find(NOTIFY_TYPES, guid)
}

/// The name `cperguid.h` gives record creator `guid`.
pub(crate) fn creator(guid: &Guid) -> Option<&'static str> {
    find(CREATORS, guid)
}

/// The name `cperguid.h` gives processor check type `guid`.
pub(crate) fn check_type(guid: &Guid) -> Option<&'static str> {
    find(CHECK_TYPES, guid)
}

/// Whether `guid` is the GUID written as `text`.
pub(crate) fn is(guid: &Guid, text: &str) -> bool {
    guid.to_string() == text
}

fn find(names: &[GuidName], guid: &Guid) -> Option<&'static str> {
    let text = guid.to_string();
    names
        .iter()
        .find(|named| named.text == text)
        .map(|named| named.name)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{CHECK_TYPES, CREATORS, NOTIFY_TYPES, SECTION_TYPES};
    use crate::decode::guid::Guid;

    #[test]
    fn every_guid_is_lowercase_canonical_text_and_listed_once() {
        let mut seen = HashSet::new();
        for list in [SECTION_TYPES, NOTIFY_TYPES, CREATORS, CHECK_TYPES] {
            for named in list {
                let parts: Vec<usize> = named.text.split('-').map(str::len).collect();
                assert_eq!(parts, [8, 4, 4, 4, 12], "{} is a GUID", named.text);
                assert!(
                    named.text.bytes().all(|byte| byte == b'-'
                        || byte.is_ascii_digit()
                        || (b'a'..=b'f').contains(&byte)),
                    "{} is lowercase hex, as Guid prints it",
                    named.text
                );
                assert!(seen.insert(named.text), "{} listed twice", named.text);
            }
        }
    }

    #[test]
    fn a_guid_finds_its_name() {
        let cmci = Guid::from_fields(
            0x9194_48b2,
            0x3739,
            0x4b7f,
            [0xa8, 0xf1, 0xe0, 0x06, 0x28, 0x05, 0xc2, 0xa3],
        );
        assert_eq!(super::notify_type(&cmci), Some("CMCI_NOTIFY_TYPE"), "CMCI");
        assert_eq!(super::section_type(&cmci), None, "not a section type");
    }
}
