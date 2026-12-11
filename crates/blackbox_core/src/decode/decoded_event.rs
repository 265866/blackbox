use std::fmt::Arguments;

use crate::decode::bug_check::{BugCheck, StatusParameter};
use crate::decode::cper_error::CperError;
use crate::decode::cper_record::CperRecord;
use crate::decode::cpu_signature::CpuSignature;
use crate::decode::cpu_vendor::CpuVendor;
use crate::decode::event_record::EventRecord;
use crate::decode::fingerprint::Fingerprint;
use crate::decode::hex_bytes;
use crate::decode::json::{Json, JsonObject};
use crate::decode::mci_status::MciStatus;
use crate::decode::processor_generic_section::ProcessorGenericSection;
use crate::decode::smca_ipid::SmcaIpid;
use crate::decode::whea_error_source::WheaErrorSource;
use crate::decode::windows_messages::WindowsMessages;
use crate::utc_micros::UtcOffset;

/// The WHEA-Logger provider.
pub(crate) const WHEA_PROVIDER: &str = "Microsoft-Windows-WHEA-Logger";

/// The provider of `BugCheck` event 1001.
pub(crate) const WER_PROVIDER: &str = "Microsoft-Windows-WER-SystemErrorReporting";

/// The provider of event 41, the unexpected restart.
pub(crate) const KERNEL_POWER_PROVIDER: &str = "Microsoft-Windows-Kernel-Power";

/// An event with what it says decoded and its fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedEvent {
    /// The event as the log holds it.
    pub event: EventRecord,
    /// What the event says, decoded.
    pub evidence: Evidence,
    /// The values to search for and to group repeats by.
    pub fingerprint: Fingerprint,
}

/// What an event says, by the kind of event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evidence {
    /// A WHEA-Logger event: a hardware error.
    Whea(Box<WheaEvidence>),
    /// A `BugCheck` event 1001: Windows restarted after a bug check and wrote a dump.
    BugCheck(NamedBugCheck),
    /// A Kernel-Power event 41: Windows started again without having shut down cleanly.
    UnexpectedRestart(RestartEvidence),
    /// An event this doesn't decode, or one whose fields it doesn't recognize, and why.
    Undecoded(String),
}

/// A WHEA-Logger event, decoded from its `ErrorSource` and its `RawData` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WheaEvidence {
    /// `ErrorSource`.
    pub error_source: Option<WheaErrorSource>,
    /// The CPER record in `RawData`.
    pub record: WheaRecord,
    /// The machine check, from the record's `XPF_MCA_SECTION`, or from the event's `MCABank`,
    /// `MciStat` and `ApicId` fields when the record has none.
    pub machine_check: Option<MachineCheck>,
    /// The processor's signature, from the record's Processor Generic section.
    pub cpu_signature: Option<CpuSignature>,
}

/// The CPER record of a WHEA event, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WheaRecord {
    /// The record, decoded.
    Decoded(Box<CperRecord>),
    /// The event has no `RawData` field.
    Absent,
    /// `RawData` isn't hexadecimal.
    NotHex,
    /// `RawData` isn't a whole CPER record.
    Malformed(CperError),
}

/// A machine check: one bank's registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineCheck {
    /// The vendor, when the record says.
    pub vendor: Option<CpuVendor>,
    /// The bank number.
    pub bank: u32,
    /// The bank's `MCi_STATUS`.
    pub status: MciStatus,
    /// The APIC ID of the logical processor that reported it.
    pub apic_id: Option<u32>,
    /// AMD's `MCA_IPID`, on a Scalable MCA processor.
    pub ipid: Option<SmcaIpid>,
    /// AMD's `MCA_SYND`, on a Scalable MCA processor.
    pub synd: Option<u64>,
}

/// A bug check with its name from Windows' message table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedBugCheck {
    /// The code and parameters.
    pub bug_check: BugCheck,
    /// The symbolic name, such as `MEMORY_MANAGEMENT`, when Windows has one.
    pub name: Option<String>,
    /// The parameters that look like NTSTATUS codes, with Windows' text for each.
    pub statuses: Vec<NamedStatus>,
}

/// A bug check parameter that looks like an NTSTATUS code, with its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedStatus {
    /// The parameter.
    pub parameter: StatusParameter,
    /// Windows' text for the code, when it has one.
    pub text: Option<String>,
}

/// A Kernel-Power event 41.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartEvidence {
    /// The bug check before the restart, when there was one.
    pub bug_check: Option<NamedBugCheck>,
    /// `PowerButtonTimestamp` is set: the power button was pressed.
    pub power_button_pressed: bool,
    /// `LongPowerButtonPressDetected` is true: the power button was held.
    pub long_power_button_press: bool,
    /// `SleepInProgress` is set: the machine was going to sleep or waking.
    pub sleep_in_progress: bool,
}

impl DecodedEvent {
    /// `event` decoded, naming codes through `messages`.
    #[must_use]
    pub fn decode(event: EventRecord, messages: &impl WindowsMessages) -> Self {
        let evidence = match (event.provider.as_str(), event.event_id) {
            (WHEA_PROVIDER, _) => Evidence::Whea(Box::new(WheaEvidence::from_event(&event))),
            (WER_PROVIDER, 1001) => match event.field("param1").and_then(BugCheck::from_wer_text) {
                Some(bug_check) => Evidence::BugCheck(NamedBugCheck::new(bug_check, messages)),
                None => Evidence::Undecoded(
                    "its param1 is not a bug check code and four parameters".to_owned(),
                ),
            },
            (KERNEL_POWER_PROVIDER, 41) => match RestartEvidence::from_event(&event, messages) {
                Ok(restart) => Evidence::UnexpectedRestart(restart),
                Err(reason) => Evidence::Undecoded(reason),
            },
            _ => Evidence::Undecoded(
                "blackbox decodes WHEA-Logger, BugCheck 1001 and Kernel-Power 41 events".to_owned(),
            ),
        };
        let fingerprint = Fingerprint::of(&event, &evidence);
        Self {
            event,
            evidence,
            fingerprint,
        }
    }

    /// One line saying what the event means.
    #[must_use]
    pub fn summary(&self) -> String {
        match &self.evidence {
            Evidence::Whea(whea) => whea.summary(),
            Evidence::BugCheck(named) => format!("Bug check {}", named.describe()),
            Evidence::UnexpectedRestart(restart) => restart.summary(),
            Evidence::Undecoded(reason) => format!("Not decoded: {reason}"),
        }
    }

    /// The event as JSON: its summary, its fingerprint, which event it is, and what it says.
    /// The raw record stays out, because it holds values that can identify the machine.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let evidence = match &self.evidence {
            Evidence::Whea(whea) => JsonObject::new().with("whea", whea.to_json()),
            Evidence::BugCheck(named) => JsonObject::new().with("bug_check", named.to_json()),
            Evidence::UnexpectedRestart(restart) => {
                JsonObject::new().with("unexpected_restart", restart.to_json())
            }
            Evidence::Undecoded(reason) => JsonObject::new().with("undecoded", Json::text(reason)),
        };
        JsonObject::new()
            .with("summary", Json::text(&self.summary()))
            .with(
                "fingerprint",
                JsonObject::new()
                    .with("search", Json::text(&self.fingerprint.search))
                    .with("grouping_key", Json::text(&self.fingerprint.grouping_key))
                    .build(),
            )
            .with(
                "event",
                JsonObject::new()
                    .with("provider", Json::text(&self.event.provider))
                    .with("event_id", Json::number(u64::from(self.event.event_id)))
                    .with(
                        "time_utc",
                        Json::text(&self.event.time.local(UtcOffset::UTC).to_string()),
                    )
                    .build(),
            )
            .with("evidence", evidence.build())
            .build()
    }
}

impl WheaRecord {
    /// The record, when it decoded.
    #[must_use]
    pub fn decoded(&self) -> Option<&CperRecord> {
        match self {
            Self::Decoded(record) => Some(record),
            Self::Absent | Self::NotHex | Self::Malformed(_) => None,
        }
    }
}

impl WheaEvidence {
    /// The evidence in a WHEA-Logger event.
    fn from_event(event: &EventRecord) -> Self {
        let error_source = event
            .field("ErrorSource")
            .and_then(|value| value.trim().parse().ok())
            .map(WheaErrorSource::new);
        let record = match event.field("RawData") {
            None => WheaRecord::Absent,
            Some(text) => match hex_bytes::from_hex(text.trim()) {
                None => WheaRecord::NotHex,
                Some(bytes) => match CperRecord::parse(&bytes) {
                    Ok(record) => WheaRecord::Decoded(Box::new(record)),
                    Err(error) => WheaRecord::Malformed(error),
                },
            },
        };
        let machine_check = record
            .decoded()
            .and_then(CperRecord::xpf_mca)
            .map(|mca| MachineCheck {
                vendor: Some(mca.cpu_vendor),
                bank: mca.bank_number,
                status: mca.status,
                apic_id: Some(mca.apic_id),
                ipid: mca.smca_ipid(),
                synd: mca.smca_synd(),
            })
            .or_else(|| MachineCheck::from_fields(event));
        let cpu_signature = record
            .decoded()
            .and_then(CperRecord::processor_generic)
            .and_then(ProcessorGenericSection::cpu_signature);
        Self {
            error_source,
            record,
            machine_check,
            cpu_signature,
        }
    }

    fn source_text(&self) -> String {
        self.error_source
            .map_or_else(|| "WHEA error".to_owned(), |source| source.to_string())
    }

    fn summary(&self) -> String {
        let mut text = self.source_text();
        text.push_str(": ");
        if let Some(check) = &self.machine_check {
            text.push_str(&check.describe(self.cpu_signature));
        } else if let Some(record) = self.record.decoded() {
            if let Some(memory) = record.memory() {
                text.push_str("Memory error");
                if let Some(name) = memory.error_type_name() {
                    write_or_skip(&mut text, format_args!(" {name}"));
                }
                push_location(&mut text, "Node", memory.node);
                push_location(&mut text, "Card", memory.card);
                push_location(&mut text, "Module", memory.module);
                push_location(&mut text, "Bank", memory.bank);
                push_location(&mut text, "Device", memory.device);
                push_location(&mut text, "Row", memory.row);
                push_location(&mut text, "Column", memory.column);
            } else if let Some(pcie) = record.pcie() {
                text.push_str("PCI Express error");
                if let Some(port) = pcie.port_type_name() {
                    write_or_skip(&mut text, format_args!(" at a {port}"));
                }
                if let Some(id) = pcie.device_id {
                    write_or_skip(&mut text, format_args!(", device {id}"));
                }
                if let Some(errors) = pcie.advanced_errors {
                    write_or_skip(
                        &mut text,
                        format_args!(
                            ", Uncorrectable Error Status {:#010x}, Correctable Error Status {:#010x}",
                            errors.uncorrectable_error_status, errors.correctable_error_status
                        ),
                    );
                }
            } else {
                let names: Vec<String> = record
                    .sections
                    .iter()
                    .map(|section| section.descriptor.section_type_text())
                    .collect();
                write_or_skip(
                    &mut text,
                    format_args!(
                        "{} record with sections {}",
                        record.header.severity,
                        names.join(", ")
                    ),
                );
                if let Some(generic) = record.processor_generic() {
                    let parts = generic.error_description();
                    if !parts.is_empty() {
                        write_or_skip(&mut text, format_args!(": {}", parts.join(", ")));
                    }
                }
            }
        } else {
            match &self.record {
                WheaRecord::Absent => text.push_str("no RawData record"),
                WheaRecord::NotHex => text.push_str("RawData is not hexadecimal"),
                WheaRecord::Malformed(error) => {
                    write_or_skip(
                        &mut text,
                        format_args!("RawData is not a CPER record ({error})"),
                    );
                }
                WheaRecord::Decoded(_) => {}
            }
        }
        if let Some(record) = self.record.decoded() {
            for problem in record.section_errors() {
                write_or_skip(&mut text, format_args!("; not decoded: {problem}"));
            }
        }
        text
    }

    /// The evidence as JSON.
    fn to_json(&self) -> Json {
        let record = match &self.record {
            WheaRecord::Decoded(record) => JsonObject::new()
                .with("severity", Json::text(&record.header.severity.to_string()))
                .with(
                    "sections",
                    Json::array(&record.sections, |section| {
                        Json::text(&section.descriptor.section_type_text())
                    }),
                )
                .with(
                    "section_errors",
                    Json::array(record.section_errors(), |problem| Json::text(&problem)),
                )
                .build(),
            WheaRecord::Absent => Json::Null,
            WheaRecord::NotHex => JsonObject::new()
                .with("error", Json::text("RawData is not hexadecimal"))
                .build(),
            WheaRecord::Malformed(error) => JsonObject::new()
                .with("error", Json::text(&error.to_string()))
                .build(),
        };
        JsonObject::new()
            .with(
                "error_source",
                Json::optional(self.error_source, |source| {
                    JsonObject::new()
                        .with("value", Json::number(u64::from(source.raw())))
                        .with("name", Json::optional(source.name(), Json::text))
                        .build()
                }),
            )
            .with(
                "machine_check",
                Json::optional(self.machine_check, MachineCheck::to_json),
            )
            .with(
                "cpu_signature",
                Json::optional(self.cpu_signature, |signature| {
                    Json::text(&signature.to_string())
                }),
            )
            .with("record", record)
            .build()
    }
}

impl MachineCheck {
    /// The machine check in an event's own `MCABank`, `MciStat` and `ApicId` fields, which
    /// WHEA-Logger events 18 and 19 carry beside the record.
    fn from_fields(event: &EventRecord) -> Option<Self> {
        let status = event.field("MciStat")?.trim();
        let status = u64::from_str_radix(status.strip_prefix("0x").unwrap_or(status), 16).ok()?;
        Some(Self {
            vendor: None,
            bank: event.field("MCABank")?.trim().parse().ok()?,
            status: MciStatus::new(status),
            apic_id: event
                .field("ApicId")
                .and_then(|value| value.trim().parse().ok()),
            ipid: None,
            synd: None,
        })
    }

    /// The vendor the bits are read for: the record's, or neither vendor's extra bits.
    #[must_use]
    pub fn bit_vendor(&self) -> CpuVendor {
        self.vendor.unwrap_or(CpuVendor::Other(0))
    }

    /// `MCi_STATUS` without the bits that differ between reports of one error, which the
    /// search string and grouping key hold: [`MciStatus::without_counts`], and on AMD Scalable
    /// MCA [`MciStatus::without_smca_core_id`], since the same failure in a shared bank
    /// reported by another core is still the same failure.
    #[must_use]
    pub fn count_free_status(&self) -> MciStatus {
        let status = self.status.without_counts(self.bit_vendor());
        if self.ipid.is_some() {
            status.without_smca_core_id()
        } else {
            status
        }
    }

    fn describe(&self, cpu: Option<CpuSignature>) -> String {
        let vendor = self.bit_vendor();
        let mut text = format!("{}, bank {}", self.status.error_code(), self.bank);
        if let Some(apic_id) = self.apic_id {
            write_or_skip(&mut text, format_args!(", APIC ID {apic_id}"));
        }
        write_or_skip(
            &mut text,
            format_args!(
                ", {}, MCi_STATUS {} [{}]",
                self.status.severity(vendor),
                self.status,
                self.status.flags(vendor).join(" ")
            ),
        );
        if vendor == CpuVendor::Intel {
            write_or_skip(
                &mut text,
                format_args!(", corrected count {}", self.status.corrected_error_count()),
            );
        }
        if let Some(ipid) = self.ipid {
            write_or_skip(
                &mut text,
                format_args!(
                    ", IPID {:#x} ({ipid}, instance {:#x}), XEC {:#x}",
                    ipid.raw(),
                    ipid.instance_id(),
                    self.status.extended_error_code()
                ),
            );
        }
        if let Some(synd) = self.synd {
            write_or_skip(&mut text, format_args!(", SYND {synd:#x}"));
        }
        if let Some(vendor) = self.vendor {
            write_or_skip(&mut text, format_args!(", {vendor}"));
        }
        if let Some(cpu) = cpu {
            write_or_skip(&mut text, format_args!(" {cpu}"));
        }
        text
    }

    fn to_json(self) -> Json {
        JsonObject::new()
            .with(
                "vendor",
                Json::optional(self.vendor, |vendor| Json::text(&vendor.to_string())),
            )
            .with("bank", Json::number(u64::from(self.bank)))
            .with("status", status_json(self.status, self.bit_vendor()))
            .with(
                "apic_id",
                Json::optional(self.apic_id, |apic_id| Json::number(u64::from(apic_id))),
            )
            .with(
                "ipid",
                Json::optional(self.ipid, |ipid| {
                    JsonObject::new()
                        .with("raw", Json::hex(ipid.raw()))
                        .with("HardwareID", Json::hex(u64::from(ipid.hardware_id())))
                        .with("McaType", Json::hex(u64::from(ipid.mca_type())))
                        .with("InstanceId", Json::hex(u64::from(ipid.instance_id())))
                        .build()
                }),
            )
            .with("synd", Json::optional(self.synd, Json::hex))
            .build()
    }
}

impl NamedBugCheck {
    /// `bug_check` with its name and its NTSTATUS parameters' texts from `messages`.
    #[must_use]
    pub fn new(bug_check: BugCheck, messages: &impl WindowsMessages) -> Self {
        let statuses: Vec<NamedStatus> = bug_check
            .status_parameters()
            .into_iter()
            .map(|parameter| NamedStatus {
                parameter,
                text: messages.ntstatus_text(parameter.status),
            })
            .collect();
        Self {
            bug_check,
            name: messages.bug_check_name(bug_check.code),
            statuses,
        }
    }

    pub(crate) fn describe(&self) -> String {
        let mut text = self.bug_check.to_string();
        if let Some(name) = &self.name {
            write_or_skip(&mut text, format_args!(" {name}"));
        }
        for status in &self.statuses {
            write_or_skip(
                &mut text,
                format_args!(
                    "; parameter {} is NTSTATUS {:#010X}",
                    status.parameter.index, status.parameter.status
                ),
            );
            if let Some(status_text) = &status.text {
                write_or_skip(&mut text, format_args!(": {status_text}"));
            }
        }
        text
    }

    fn to_json(&self) -> Json {
        JsonObject::new()
            .with("code", Json::hex(u64::from(self.bug_check.code)))
            .with("name", Json::optional(self.name.as_deref(), Json::text))
            .with(
                "parameters",
                Json::array(self.bug_check.parameters, Json::hex),
            )
            .with(
                "ntstatus_parameters",
                Json::array(&self.statuses, |status| {
                    JsonObject::new()
                        .with("index", Json::number(u64::from(status.parameter.index)))
                        .with("status", Json::hex(u64::from(status.parameter.status)))
                        .with("text", Json::optional(status.text.as_deref(), Json::text))
                        .build()
                }),
            )
            .build()
    }
}

impl RestartEvidence {
    /// The evidence in a Kernel-Power event 41, or why it can't be read: a `BugcheckCode`
    /// that is missing or not a number, or a bug check whose parameters don't read, which must
    /// not pass for a restart without one.
    fn from_event(event: &EventRecord, messages: &impl WindowsMessages) -> Result<Self, String> {
        let code = event.field("BugcheckCode").map(str::trim);
        let bug_check = match code.map(str::parse::<u32>) {
            None => return Err("it has no BugcheckCode field".to_owned()),
            Some(Err(_)) => {
                return Err(format!(
                    "its BugcheckCode {} is not a number",
                    code.unwrap_or_default()
                ));
            }
            Some(Ok(0)) => None,
            Some(Ok(code)) => Some(BugCheck::from_kernel_power(event).ok_or_else(|| {
                format!("its BugcheckCode is {code} but its BugcheckParameter fields don't read")
            })?),
        };
        let set = |name: &str| {
            event
                .field(name)
                .is_some_and(|value| !matches!(value.trim(), "" | "0" | "false"))
        };
        Ok(Self {
            bug_check: bug_check.map(|bug_check| NamedBugCheck::new(bug_check, messages)),
            power_button_pressed: set("PowerButtonTimestamp"),
            long_power_button_press: set("LongPowerButtonPressDetected"),
            sleep_in_progress: set("SleepInProgress"),
        })
    }

    fn summary(&self) -> String {
        let mut text = match &self.bug_check {
            Some(named) => format!(
                "Windows restarted without shutting down cleanly, after bug check {}",
                named.describe()
            ),
            None => "Windows restarted without shutting down cleanly, and recorded no bug check"
                .to_owned(),
        };
        if self.long_power_button_press {
            text.push_str("; the power button was held");
        } else if self.power_button_pressed {
            text.push_str("; the power button was pressed");
        }
        if self.sleep_in_progress {
            text.push_str("; it was going to sleep or waking");
        }
        text
    }

    fn to_json(&self) -> Json {
        JsonObject::new()
            .with(
                "bug_check",
                Json::optional(self.bug_check.as_ref(), NamedBugCheck::to_json),
            )
            .with(
                "power_button_pressed",
                Json::Bool(self.power_button_pressed),
            )
            .with(
                "long_power_button_press",
                Json::Bool(self.long_power_button_press),
            )
            .with("sleep_in_progress", Json::Bool(self.sleep_in_progress))
            .build()
    }
}

/// Appends `, {name} {value}` to `text` when there is a value.
fn push_location(text: &mut String, name: &str, value: Option<u16>) {
    if let Some(value) = value {
        write_or_skip(text, format_args!(", {name} {value}"));
    }
}

/// Appends formatted text to `text`. Writing to a `String` can't fail.
fn write_or_skip(text: &mut String, arguments: Arguments<'_>) {
    use std::fmt::Write as _;

    if text.write_fmt(arguments).is_err() {
        text.push('?');
    }
}

/// `status` as JSON: the value as Event Viewer shows it and its decoded fields.
fn status_json(status: MciStatus, vendor: CpuVendor) -> Json {
    let object = JsonObject::new()
        .with("raw", Json::text(&status.to_string()))
        .with("severity", Json::text(&status.severity(vendor).to_string()))
        .with("flags", Json::array(status.flags(vendor), Json::text))
        .with("error_code", Json::text(&status.error_code().to_string()))
        .with(
            "MSCOD",
            Json::hex(u64::from(status.model_specific_error_code())),
        );
    match vendor {
        CpuVendor::Intel => object.with(
            "corrected_error_count",
            Json::number(u64::from(status.corrected_error_count())),
        ),
        CpuVendor::Amd => object.with("XEC", Json::hex(u64::from(status.extended_error_code()))),
        CpuVendor::Other(_) => object,
    }
    .build()
}
