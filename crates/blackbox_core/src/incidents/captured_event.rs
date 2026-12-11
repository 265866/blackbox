use crate::decode;
use crate::decode::{
    BugCheck, DecodedEvent, EventMessage, EventRecord, Evidence, Fingerprint, NamedBugCheck,
    WindowsMessages,
};
use crate::incidents::event_kind::EventKind;

/// The longest summary taken from an event's message, in characters.
const SUMMARY_CHARS: usize = 200;

/// The provider of the Application log's report events.
const REPORTING_PROVIDER: &str = "Windows Error Reporting";

/// An event the recorder captured from the event log, with what it means and its fingerprint,
/// as the store keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedEvent {
    /// The event, read generically.
    pub record: EventRecord,
    /// The event's XML as `EvtRender` wrote it, kept whole.
    pub xml: String,
    /// The Windows mechanism it comes from.
    pub kind: EventKind,
    /// One line saying what it means.
    pub summary: String,
    /// What to search for and group repeats by.
    pub fingerprint: Fingerprint,
    /// The Windows Error Reporting report it is about. WER logs a queued report again each
    /// time it retries sending it, so only the first event of each report is kept.
    pub report_id: Option<String>,
}

impl CapturedEvent {
    /// `record`, rendered as `xml`, decoded with `messages`, or `None` when the recorder
    /// doesn't capture its kind.
    #[must_use]
    pub fn new(record: EventRecord, xml: String, messages: &impl WindowsMessages) -> Option<Self> {
        let kind = EventKind::of(&record)?;
        let report_id = Self::report_id_of(&record).map(str::to_owned);
        let described = match kind {
            EventKind::HardwareError | EventKind::BugCheck | EventKind::UnexpectedRestart => {
                let decoded = DecodedEvent::decode(record.clone(), messages);
                Some(Described {
                    summary: decoded.summary(),
                    fingerprint: decoded.fingerprint,
                })
            }
            EventKind::BugCheckReport => bug_check_report(&record, messages),
            EventKind::KernelLiveDump => live_kernel_report(&record, messages),
            EventKind::AppCrash => app_crash(&record),
            EventKind::AppHang => app_hang(&record),
            EventKind::ThermalShutdown
            | EventKind::ShutdownTransition
            | EventKind::DirtyShutdown
            | EventKind::LogStarted
            | EventKind::LogStopped
            | EventKind::KernelStarted
            | EventKind::KernelStopped
            | EventKind::BootStatus
            | EventKind::DumpWritten
            | EventKind::DumpFailed
            | EventKind::DisplayDriver
            | EventKind::Storage
            | EventKind::ResourceExhaustion
            | EventKind::DeviceRemoved
            | EventKind::DeviceFailed => None,
        }
        .unwrap_or_else(|| generic(&record));
        Some(Self {
            record,
            xml,
            kind,
            summary: described.summary,
            fingerprint: described.fingerprint,
            report_id,
        })
    }

    /// The report a Windows Error Reporting event 1001 is about, the key its repeats share.
    #[must_use]
    pub fn report_id_of(record: &EventRecord) -> Option<&str> {
        if record.provider != REPORTING_PROVIDER || record.event_id != 1001 {
            return None;
        }
        record
            .field("ReportId")
            .map(str::trim)
            .filter(|id| !id.is_empty())
    }
}

/// An event's summary and fingerprint.
#[derive(Debug)]
struct Described {
    summary: String,
    fingerprint: Fingerprint,
}

/// A queued `BlueScreen` report: `P1` is the bug check code and `P2` to `P5` its parameters, in
/// hexadecimal. Its fingerprint is the bug check's, so it groups with `BugCheck` 1001 and
/// Kernel-Power 41 for the same crash.
fn bug_check_report(record: &EventRecord, messages: &impl WindowsMessages) -> Option<Described> {
    let code = u32::try_from(hex_field(record, "P1")?).ok()?;
    let mut parameters = [0; 4];
    for (slot, name) in parameters.iter_mut().zip(["P2", "P3", "P4", "P5"]) {
        *slot = hex_field(record, name)?;
    }
    let named = NamedBugCheck::new(BugCheck { code, parameters }, messages);
    let summary = format!(
        "Windows Error Reporting queued a report of bug check {}",
        named.describe()
    );
    let fingerprint = Fingerprint::of(record, &Evidence::BugCheck(named));
    Some(Described {
        summary,
        fingerprint,
    })
}

/// A live kernel report: `P1` is a code in the bug check namespace, named by Windows' own
/// message table, such as `0x141 VIDEO_ENGINE_TIMEOUT_DETECTED`.
fn live_kernel_report(record: &EventRecord, messages: &impl WindowsMessages) -> Option<Described> {
    let code = u32::try_from(hex_field(record, "P1")?).ok()?;
    let name = messages
        .bug_check_name(code)
        .map_or_else(String::new, |name| format!(" {name}"));
    Some(Described {
        summary: format!(
            "Live kernel report 0x{code:X}{name}: a kernel component failed and Windows \
             recovered without restarting"
        ),
        fingerprint: Fingerprint {
            search: format!("LiveKernelEvent 0x{code:X}{name}"),
            grouping_key: format!("LiveKernelEvent|code=0x{code:x}"),
        },
    })
}

/// Application Error 1000: the program, the module that faulted, the exception code, and the
/// offset in the module, which stays the same for one bug in one build.
fn app_crash(record: &EventRecord) -> Option<Described> {
    let app = record.field("AppName")?;
    let app_version = record.field("AppVersion").unwrap_or("");
    let module = record.field("ModuleName").unwrap_or("");
    let module_version = record.field("ModuleVersion").unwrap_or("");
    let exception = record.field("ExceptionCode").unwrap_or("");
    let offset = record.field("FaultingOffset").unwrap_or("");
    Some(Described {
        summary: format!(
            "{app} {app_version} crashed in {module} {module_version} with exception 0x{exception}"
        ),
        fingerprint: Fingerprint {
            search: format!(
                "Application Error 1000 {app} {app_version} {module} {module_version} 0x{exception}"
            ),
            grouping_key: format!(
                "AppCrash|app={app}|app_version={app_version}|module={module}|\
                 module_version={module_version}|exception={exception}|offset={offset}"
            ),
        },
    })
}

/// Application Hang 1002: the program and how it hung.
fn app_hang(record: &EventRecord) -> Option<Described> {
    let app = record.field("AppName")?;
    let version = record.field("AppVersion").unwrap_or("");
    let hang = record.field("HangType").unwrap_or("");
    Some(Described {
        summary: format!("{app} {version} stopped responding and was closed ({hang})"),
        fingerprint: Fingerprint {
            search: format!("Application Hang 1002 {app} {version}"),
            grouping_key: format!("AppHang|app={app}|app_version={version}|hang={hang}"),
        },
    })
}

/// Any other event: its message as the summary, and its provider and ID as its fingerprint.
fn generic(record: &EventRecord) -> Described {
    let provider = decode::short_provider(&record.provider);
    let summary = match &record.message {
        EventMessage::Text(text) => first_line(text),
        EventMessage::Unavailable(_) => {
            let values: Vec<&str> = record
                .fields
                .iter()
                .map(|field| field.value.trim())
                .filter(|value| !value.is_empty())
                .collect();
            first_line(&format!(
                "{provider} {} (no message): {}",
                record.event_id,
                values.join("; ")
            ))
        }
    };
    Described {
        summary,
        fingerprint: Fingerprint {
            search: format!("{provider} {}", record.event_id),
            grouping_key: format!("{provider}|{}", record.event_id),
        },
    }
}

/// The first line of `text`, cut to [`SUMMARY_CHARS`], without the left-to-right and
/// right-to-left marks Windows puts around the parts of a formatted date.
fn first_line(text: &str) -> String {
    let text = text.replace(['\u{200e}', '\u{200f}'], "");
    let line = text.lines().map(str::trim).find(|line| !line.is_empty());
    let line = line.unwrap_or("");
    if line.chars().count() > SUMMARY_CHARS {
        let cut: String = line.chars().take(SUMMARY_CHARS).collect();
        format!("{cut}...")
    } else {
        line.to_owned()
    }
}

/// The field `name` read as hexadecimal without a prefix, as WER writes `P1` to `P10`.
fn hex_field(record: &EventRecord, name: &str) -> Option<u64> {
    let text = record.field(name)?.trim();
    u64::from_str_radix(text.strip_prefix("0x").unwrap_or(text), 16).ok()
}

#[cfg(test)]
mod tests {
    use super::CapturedEvent;
    use crate::decode::{EventMessage, EventRecord, WindowsMessages};
    use crate::incidents::event_kind::EventKind;

    /// Names bug checks the way this machine's kernel does for the codes the tests use.
    #[derive(Debug)]
    struct Names;

    impl WindowsMessages for Names {
        fn bug_check_name(&self, code: u32) -> Option<String> {
            match code {
                0x1a => Some("MEMORY_MANAGEMENT".to_owned()),
                0x141 => Some("VIDEO_ENGINE_TIMEOUT_DETECTED".to_owned()),
                _ => None,
            }
        }

        fn ntstatus_text(&self, _status: u32) -> Option<String> {
            None
        }
    }

    fn capture(provider: &str, id: u32, channel: &str, fields: &str) -> CapturedEvent {
        let xml = format!(
            "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System>\
             <Provider Name='{provider}'/><EventID>{id}</EventID><Level>4</Level>\
             <TimeCreated SystemTime='2026-10-23T00:55:00.0000000Z'/>\
             <EventRecordID>7</EventRecordID><Channel>{channel}</Channel></System>\
             <EventData>{fields}</EventData></Event>"
        );
        let record = EventRecord::from_xml(
            &xml,
            EventMessage::Unavailable("no message file".to_owned()),
        )
        .expect("an event");
        CapturedEvent::new(record, xml, &Names).expect("a captured kind")
    }

    #[test]
    fn a_live_kernel_report_is_named_by_windows_and_keyed_by_its_report() {
        let event = capture(
            "Windows Error Reporting",
            1001,
            "Application",
            "<Data Name='EventName'>LiveKernelEvent</Data><Data Name='P1'>141</Data>\
             <Data Name='P2'>ffffd00012345678</Data>\
             <Data Name='ReportId'>00000000-1111-2222-3333-444444444444</Data>",
        );
        assert_eq!(event.kind, EventKind::KernelLiveDump, "kind");
        assert_eq!(
            event.fingerprint.search, "LiveKernelEvent 0x141 VIDEO_ENGINE_TIMEOUT_DETECTED",
            "named by the kernel's message table, without the pointer in P2"
        );
        assert_eq!(
            event.report_id.as_deref(),
            Some("00000000-1111-2222-3333-444444444444"),
            "report id"
        );
    }

    #[test]
    fn a_blue_screen_report_groups_with_the_bug_check_it_reports() {
        let event = capture(
            "Windows Error Reporting",
            1001,
            "Application",
            "<Data Name='EventName'>BlueScreen</Data><Data Name='P1'>1a</Data>\
             <Data Name='P2'>9696</Data><Data Name='P3'>ffffa500301857f0</Data>\
             <Data Name='P4'>0</Data><Data Name='P5'>0</Data>\
             <Data Name='ReportId'>55555555-6666-7777-8888-999999999999</Data>",
        );
        assert_eq!(event.kind, EventKind::BugCheckReport, "kind");
        assert_eq!(
            event.fingerprint.search, "BSOD 0x1A MEMORY_MANAGEMENT 0x9696",
            "the same search string as BugCheck 1001 and Kernel-Power 41"
        );
    }

    #[test]
    fn an_app_crash_keys_on_the_program_module_and_exception() {
        let event = capture(
            "Application Error",
            1000,
            "Application",
            "<Data Name='AppName'>example.exe</Data><Data Name='AppVersion'>1.2.3.4</Data>\
             <Data Name='ModuleName'>example.dll</Data><Data Name='ModuleVersion'>5.6.7.8</Data>\
             <Data Name='ExceptionCode'>c0000005</Data>\
             <Data Name='FaultingOffset'>000000000067728f</Data>",
        );
        assert_eq!(
            event.fingerprint.search,
            "Application Error 1000 example.exe 1.2.3.4 example.dll 5.6.7.8 0xc0000005",
            "search"
        );
        assert!(
            event
                .fingerprint
                .grouping_key
                .ends_with("|offset=000000000067728f"),
            "the offset groups repeats: {}",
            event.fingerprint.grouping_key
        );
        assert_eq!(event.report_id, None, "only WER 1001 events are re-logged");
    }

    #[test]
    fn an_event_without_a_message_summarizes_its_fields() {
        let event = capture(
            "nvlddmkm",
            153,
            "System",
            "<Data>\\Device\\Video3</Data><Data>Error occurred on GPUID: 100</Data>",
        );
        assert_eq!(event.kind, EventKind::DisplayDriver, "kind");
        assert_eq!(event.fingerprint.search, "nvlddmkm 153", "search");
        assert_eq!(
            event.summary,
            "nvlddmkm 153 (no message): \\Device\\Video3; Error occurred on GPUID: 100",
            "summary"
        );
    }
}
