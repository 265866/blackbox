use crate::decode::cpu_signature::CpuSignature;
use crate::decode::cpu_vendor::CpuVendor;
use crate::decode::decoded_event::{
    Evidence, MachineCheck, NamedBugCheck, RestartEvidence, WheaEvidence,
};
use crate::decode::event_record::EventRecord;
use crate::decode::processor_generic_section::ProcessorGenericSection;

/// What identifies a failure: a string to search the web for, and a key to group repeats of
/// the same failure on this machine.
///
/// Both are built only from values that stay the same each time the same failure happens:
/// names, codes, bank numbers and register values. Never an address, a pointer, a time, a
/// record number or anything else that changes from one report to the next, so the same
/// failure always gives the same strings. docs/design.md lists the fields of each.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Fingerprint {
    /// The words people paste into a search, in the order forums write them, such as
    /// `BSOD 0x1A MEMORY_MANAGEMENT 0x9696`.
    pub search: String,
    /// The search's values, plus the processor's signature and microcode revision and where a
    /// memory or PCI Express error is, as `name=value` parts joined by `|`. Two events with the
    /// same key are the same failure on the same processor.
    pub grouping_key: String,
}

/// The microcode revision for the grouping key. No event records the revision that was
/// running when the error happened, and the revision running now may be a later one, so it
/// stays unknown until [`Fingerprint::in_session`] fills it from the system snapshot of the
/// Windows session the event happened in.
const MICROCODE_UNKNOWN: &str = "microcode=unknown";

/// The processor's signature for a grouping key whose evidence doesn't say it.
const CPU_UNKNOWN: &str = "cpu=unknown";

impl Fingerprint {
    /// This fingerprint with the processor signature `cpu` and microcode revision `microcode`
    /// of the Windows session the event happened in filled into the grouping key where it says
    /// `unknown`. A signature the evidence itself gives is kept. The search string is unchanged,
    /// since the microcode isn't what other people's reports of the failure share.
    #[must_use]
    pub fn in_session(&self, cpu: Option<&str>, microcode: Option<&str>) -> Self {
        let parts: Vec<String> = self
            .grouping_key
            .split('|')
            .map(|part| match (part, cpu, microcode) {
                (CPU_UNKNOWN, Some(cpu), _) => format!("cpu={cpu}"),
                (MICROCODE_UNKNOWN, _, Some(microcode)) => format!("microcode={microcode}"),
                _ => part.to_owned(),
            })
            .collect();
        Self {
            search: self.search.clone(),
            grouping_key: parts.join("|"),
        }
    }

    /// The fingerprint of `event`, which says `evidence`.
    pub(crate) fn of(event: &EventRecord, evidence: &Evidence) -> Self {
        let provider = short_provider(&event.provider);
        match evidence {
            Evidence::Whea(whea) => Self::whea(provider, event.event_id, whea),
            Evidence::BugCheck(named) => Self::bug_check(named),
            Evidence::UnexpectedRestart(restart) => Self::restart(provider, restart),
            Evidence::Undecoded(_) => {
                let search = format!("{provider} {}", event.event_id);
                Self {
                    grouping_key: format!("{provider}|{}", event.event_id),
                    search,
                }
            }
        }
    }

    /// A WHEA event: the provider and ID, the error source, then what the record holds.
    fn whea(provider: &str, event_id: u32, whea: &WheaEvidence) -> Self {
        let mut search = vec![provider.to_owned(), event_id.to_string()];
        let mut key = search.clone();
        if let Some(source) = whea.error_source {
            search.push(source.to_string());
            key.push(format!("source={}", source.raw()));
        }
        if let Some(check) = &whea.machine_check {
            Self::machine_check(check, whea.cpu_signature, &mut search, &mut key);
        } else if let Some(record) = whea.record.decoded() {
            if let Some(memory) = record.memory() {
                search.push("Memory".to_owned());
                key.push("memory".to_owned());
                if let Some(name) = memory.error_type_name() {
                    key.push(format!("type={name}"));
                    search.push(name);
                }
                key.push(format!("node={}", optional(memory.node)));
                key.push(format!("card={}", optional(memory.card)));
                key.push(format!("module={}", optional(memory.module)));
            } else if let Some(pcie) = record.pcie() {
                search.push("PCIe".to_owned());
                key.push("pcie".to_owned());
                if let Some(port) = pcie.port_type_name() {
                    key.push(format!("port={port}"));
                    search.push(port);
                }
                if let Some(id) = pcie.device_id {
                    search.push(format!(
                        "VendorID 0x{:04X} DeviceID 0x{:04X}",
                        id.vendor_id, id.device_id
                    ));
                    key.push(format!("device={id}"));
                }
                if let Some(errors) = pcie.advanced_errors {
                    if errors.uncorrectable_error_status != 0 {
                        search.push(format!(
                            "UncorrectableErrorStatus 0x{:08X}",
                            errors.uncorrectable_error_status
                        ));
                    }
                    if errors.correctable_error_status != 0 {
                        search.push(format!(
                            "CorrectableErrorStatus 0x{:08X}",
                            errors.correctable_error_status
                        ));
                    }
                    key.push(format!(
                        "advanced_errors={:08x}/{:08x}",
                        errors.uncorrectable_error_status, errors.correctable_error_status
                    ));
                }
            } else if let Some(primary) = record.primary_section() {
                let kind = primary.descriptor.section_type_text();
                key.push(format!("section={kind}"));
                search.push(kind);
                let parts = record
                    .processor_generic()
                    .map_or_else(Vec::new, ProcessorGenericSection::error_description);
                if !parts.is_empty() {
                    key.push(format!("processor_error={}", parts.join("/")));
                    search.extend(parts);
                }
            }
        }
        if whea.machine_check.is_none() {
            key.push(format!("cpu={}", optional(whea.cpu_signature)));
            key.push(MICROCODE_UNKNOWN.to_owned());
        }
        Self {
            search: search.join(" "),
            grouping_key: key.join("|"),
        }
    }

    /// A machine check: the error code's class, the bank, `MCi_STATUS` without the bits that
    /// differ between reports of one error ([`MachineCheck::count_free_status`]), then for AMD
    /// Scalable MCA the bank's unit type and `XEC`, then the vendor and signature. The APIC ID
    /// is left out of both, since it says which core reported, and the same failure on another
    /// core is still the same failure.
    fn machine_check(
        check: &MachineCheck,
        cpu: Option<CpuSignature>,
        search: &mut Vec<String>,
        key: &mut Vec<String>,
    ) {
        search.push(check.status.error_code().class());
        search.push(format!("bank {}", check.bank));
        let status = check.count_free_status();
        search.push(format!("MCi_STATUS {status}"));
        key.push(format!("bank={}", check.bank));
        key.push(format!("status=0x{:016x}", status.raw()));
        if let Some(ipid) = check.ipid {
            search.push(format!(
                "SMCA {ipid} XEC {:#X}",
                check.status.extended_error_code()
            ));
            key.push(format!(
                "smca={:x}/{:x}",
                ipid.hardware_id(),
                ipid.mca_type()
            ));
        }
        if let Some(vendor) = check.vendor {
            search.push(vendor.to_string());
        }
        if let Some(cpu) = cpu {
            search.push(cpu.to_string());
        }
        key.push(format!(
            "vendor={}",
            check.vendor.map_or_else(
                || "unknown".to_owned(),
                |vendor: CpuVendor| vendor.to_string()
            )
        ));
        key.push(format!("cpu={}", optional(cpu)));
        key.push(MICROCODE_UNKNOWN.to_owned());
    }

    /// A bug check: `BSOD`, the code, its name and parameter 1 when it isn't an address.
    /// `BugCheck` 1001 and Kernel-Power 41 for the same crash give the same fingerprint.
    fn bug_check(named: &NamedBugCheck) -> Self {
        let bug_check = &named.bug_check;
        let mut search = format!("BSOD 0x{:X}", bug_check.code);
        if let Some(name) = &named.name {
            search.push(' ');
            search.push_str(name);
        }
        let parameter = bug_check.search_parameter();
        if let Some(first) = parameter {
            search = format!("{search} 0x{first:X}");
        }
        Self {
            search,
            grouping_key: format!(
                "BSOD|code=0x{:x}|p1={}|{CPU_UNKNOWN}|{MICROCODE_UNKNOWN}",
                bug_check.code,
                parameter.map_or_else(|| "address".to_owned(), |first| format!("0x{first:x}"))
            ),
        }
    }

    /// A Kernel-Power 41: the bug check's fingerprint when there was one, or else
    /// `BugcheckCode 0` and which of the power button and sleep fields were set.
    fn restart(provider: &str, restart: &RestartEvidence) -> Self {
        if let Some(named) = &restart.bug_check {
            return Self::bug_check(named);
        }
        let mut search = format!("{provider} 41 BugcheckCode 0");
        if restart.long_power_button_press {
            search.push_str(" LongPowerButtonPressDetected");
        } else if restart.power_button_pressed {
            search.push_str(" PowerButtonTimestamp");
        }
        if restart.sleep_in_progress {
            search.push_str(" SleepInProgress");
        }
        Self {
            search,
            grouping_key: format!(
                "{provider}|41|bugcheck=0|button={}|long_press={}|sleep={}",
                restart.power_button_pressed,
                restart.long_power_button_press,
                restart.sleep_in_progress
            ),
        }
    }
}

/// The provider's name without the `Microsoft-Windows-` that every Windows provider has,
/// such as `WHEA-Logger`, as Event Viewer's Source column and forum posts write it.
pub(crate) fn short_provider(provider: &str) -> &str {
    provider
        .strip_prefix("Microsoft-Windows-")
        .unwrap_or(provider)
}

/// `value`, or `unknown`.
fn optional(value: Option<impl ToString>) -> String {
    value.map_or_else(|| "unknown".to_owned(), |value| value.to_string())
}
