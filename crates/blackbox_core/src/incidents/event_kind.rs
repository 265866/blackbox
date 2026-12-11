use crate::decode::EventRecord;

/// The Windows mechanism an event the recorder captures comes from, by its provider and ID.
///
/// This names who logged the event and what part of Windows it reports on, such as the kernel
/// noting an unexpected restart or WHEA reporting a hardware error. It says nothing about the
/// cause: the codes inside each event are decoded generically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    /// Kernel-Power 41: Windows started without having shut down cleanly.
    UnexpectedRestart,
    /// Kernel-Power 86: Windows shut down for a critical thermal event (ACPI `_CRT`).
    ThermalShutdown,
    /// Kernel-Power 109: the kernel started a shutdown transition.
    ShutdownTransition,
    /// `EventLog` 6008: the previous shutdown was unexpected, with its last-alive time.
    DirtyShutdown,
    /// `EventLog` 6005: the event log service started, at boot.
    LogStarted,
    /// `EventLog` 6006: the event log service stopped, at a clean shutdown.
    LogStopped,
    /// Kernel-General 12: the operating system started, with the kernel's start time.
    KernelStarted,
    /// Kernel-General 13: the operating system shut down, with its stop time.
    KernelStopped,
    /// Kernel-Boot 20: whether the last shutdown and boot were good.
    BootStatus,
    /// `BugCheck` 1001 in the System log: Windows restarted after a bug check.
    BugCheck,
    /// Windows Error Reporting 1001 `BlueScreen`: a report of a bug check, queued with its dump.
    BugCheckReport,
    /// The volmgr 162 event: the crash dump was written.
    DumpWritten,
    /// The volmgr 161 or 46 event: the crash dump couldn't be written or set up.
    DumpFailed,
    /// Any WHEA-Logger event: a hardware error the platform reported.
    HardwareError,
    /// Windows Error Reporting 1001 `LiveKernelEvent`: a kernel component failed and Windows
    /// recovered without restarting, such as a GPU engine reset.
    KernelLiveDump,
    /// Display 4101 or any `nvlddmkm` event: the display driver reported an error or a reset.
    DisplayDriver,
    /// A disk 7, 51 or 153, a storage miniport's 11 or 129, or an Ntfs 55, 98 or 140 event.
    Storage,
    /// Application Error 1000: a program crashed.
    AppCrash,
    /// Application Hang 1002: a program stopped responding and was closed.
    AppHang,
    /// Resource-Exhaustion-Detector 2004: Windows ran low on virtual memory.
    ResourceExhaustion,
    /// Kernel Plug and Play 1010: a device was surprise removed as missing on the bus.
    DeviceRemoved,
    /// Kernel Plug and Play 1011: a device was surprise removed as failing.
    DeviceFailed,
}

/// The Kernel Plug and Play provider, matched without regard to case as the event log matches
/// names; Windows writes it with a capital P at each end.
const KERNEL_PLUG_AND_PLAY: &str = "microsoft-windows-kernel-pnp";

/// Every kind, for parsing the store's text back.
const ALL: [EventKind; 22] = [
    EventKind::UnexpectedRestart,
    EventKind::ThermalShutdown,
    EventKind::ShutdownTransition,
    EventKind::DirtyShutdown,
    EventKind::LogStarted,
    EventKind::LogStopped,
    EventKind::KernelStarted,
    EventKind::KernelStopped,
    EventKind::BootStatus,
    EventKind::BugCheck,
    EventKind::BugCheckReport,
    EventKind::DumpWritten,
    EventKind::DumpFailed,
    EventKind::HardwareError,
    EventKind::KernelLiveDump,
    EventKind::DisplayDriver,
    EventKind::Storage,
    EventKind::AppCrash,
    EventKind::AppHang,
    EventKind::ResourceExhaustion,
    EventKind::DeviceRemoved,
    EventKind::DeviceFailed,
];

impl EventKind {
    /// The kind of `event`, or `None` for an event the recorder doesn't capture.
    #[must_use]
    pub fn of(event: &EventRecord) -> Option<Self> {
        let id = event.event_id;
        let kind = match event.provider.as_str() {
            "Microsoft-Windows-Kernel-Power" => match id {
                41 => Self::UnexpectedRestart,
                86 => Self::ThermalShutdown,
                109 => Self::ShutdownTransition,
                _ => return None,
            },
            "EventLog" => match id {
                6005 => Self::LogStarted,
                6006 => Self::LogStopped,
                6008 => Self::DirtyShutdown,
                _ => return None,
            },
            "Microsoft-Windows-Kernel-General" => match id {
                12 => Self::KernelStarted,
                13 => Self::KernelStopped,
                _ => return None,
            },
            "Microsoft-Windows-Kernel-Boot" if id == 20 => Self::BootStatus,
            "Microsoft-Windows-WER-SystemErrorReporting" if id == 1001 => Self::BugCheck,
            "Windows Error Reporting" if id == 1001 => match event.field("EventName") {
                Some("BlueScreen") => Self::BugCheckReport,
                Some("LiveKernelEvent") => Self::KernelLiveDump,
                _ => return None,
            },
            "volmgr" => match id {
                162 => Self::DumpWritten,
                46 | 161 => Self::DumpFailed,
                _ => return None,
            },
            "Microsoft-Windows-WHEA-Logger" => Self::HardwareError,
            "Display" if id == 4101 => Self::DisplayDriver,
            "nvlddmkm" => Self::DisplayDriver,
            "disk" if matches!(id, 7 | 51 | 153) => Self::Storage,
            "stornvme" | "storahci" | "storport" if matches!(id, 11 | 129) => Self::Storage,
            "Microsoft-Windows-Ntfs" | "Ntfs" if matches!(id, 55 | 98 | 140) => Self::Storage,
            "Application Error" if id == 1000 => Self::AppCrash,
            "Application Hang" if id == 1002 => Self::AppHang,
            "Microsoft-Windows-Resource-Exhaustion-Detector" if id == 2004 => {
                Self::ResourceExhaustion
            }
            provider if provider.eq_ignore_ascii_case(KERNEL_PLUG_AND_PLAY) => match id {
                1010 => Self::DeviceRemoved,
                1011 => Self::DeviceFailed,
                _ => return None,
            },
            _ => return None,
        };
        Some(kind)
    }

    /// The name the store keeps, such as `unexpected_restart`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnexpectedRestart => "unexpected_restart",
            Self::ThermalShutdown => "thermal_shutdown",
            Self::ShutdownTransition => "shutdown_transition",
            Self::DirtyShutdown => "dirty_shutdown",
            Self::LogStarted => "log_started",
            Self::LogStopped => "log_stopped",
            Self::KernelStarted => "kernel_started",
            Self::KernelStopped => "kernel_stopped",
            Self::BootStatus => "boot_status",
            Self::BugCheck => "bug_check",
            Self::BugCheckReport => "bug_check_report",
            Self::DumpWritten => "dump_written",
            Self::DumpFailed => "dump_failed",
            Self::HardwareError => "hardware_error",
            Self::KernelLiveDump => "kernel_live_dump",
            Self::DisplayDriver => "display_driver",
            Self::Storage => "storage",
            Self::AppCrash => "app_crash",
            Self::AppHang => "app_hang",
            Self::ResourceExhaustion => "resource_exhaustion",
            Self::DeviceRemoved => "device_removed",
            Self::DeviceFailed => "device_failed",
        }
    }

    /// The kind the store's name `text` stands for, or `None` for a name no version wrote.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        ALL.into_iter().find(|kind| kind.as_str() == text)
    }

    /// Whether the event tells how the Windows session before it ended. Windows logs these early
    /// in the next session, except `BugCheck` 1001, which can come minutes after the boot.
    #[must_use]
    pub fn is_boot_evidence(self) -> bool {
        matches!(
            self,
            Self::UnexpectedRestart
                | Self::DirtyShutdown
                | Self::BootStatus
                | Self::BugCheck
                | Self::BugCheckReport
                | Self::DumpWritten
                | Self::DumpFailed
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{ALL, EventKind};
    use crate::decode::{EventMessage, EventRecord};

    fn event(provider: &str, id: u32, fields: &str) -> EventRecord {
        let xml = format!(
            "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System>\
             <Provider Name='{provider}'/><EventID>{id}</EventID><Level>2</Level>\
             <TimeCreated SystemTime='2026-11-01T00:00:00.0000000Z'/>\
             <EventRecordID>1</EventRecordID><Channel>System</Channel></System>\
             <EventData>{fields}</EventData></Event>"
        );
        EventRecord::from_xml(&xml, EventMessage::Unavailable(String::new())).expect("an event")
    }

    #[test]
    fn every_kind_survives_its_stored_name() {
        for kind in ALL {
            assert_eq!(EventKind::parse(kind.as_str()), Some(kind), "{kind:?}");
        }
        assert_eq!(EventKind::parse("no_such_kind"), None, "unknown names fail");
    }

    #[test]
    fn kinds_come_from_the_provider_and_id() {
        assert_eq!(
            EventKind::of(&event("Microsoft-Windows-Kernel-Power", 41, "")),
            Some(EventKind::UnexpectedRestart),
            "Kernel-Power 41"
        );
        assert_eq!(
            EventKind::of(&event("Microsoft-Windows-Kernel-Power", 125, "")),
            None,
            "a thermal zone being enumerated is not captured"
        );
        assert_eq!(
            EventKind::of(&event("volmgr", 46, "")),
            Some(EventKind::DumpFailed),
            "dump initialization failed"
        );
        assert_eq!(
            EventKind::of(&event("nvlddmkm", 13, "")),
            Some(EventKind::DisplayDriver),
            "any nvlddmkm event"
        );
        assert_eq!(
            EventKind::of(&event(
                &format!("Microsoft-Windows-Kernel-{p}n{p}", p = 'P'),
                1011,
                ""
            )),
            Some(EventKind::DeviceFailed),
            "the provider as Windows writes it, with capitals"
        );
        assert_eq!(
            EventKind::of(&event("disk", 158, "")),
            None,
            "a duplicate disk signature is not a storage error"
        );
    }

    #[test]
    fn a_windows_error_report_is_captured_only_for_kernel_reports() {
        let report = |name: &str| {
            event(
                "Windows Error Reporting",
                1001,
                &format!("<Data Name='EventName'>{name}</Data>"),
            )
        };
        assert_eq!(
            EventKind::of(&report("LiveKernelEvent")),
            Some(EventKind::KernelLiveDump),
            "live kernel event"
        );
        assert_eq!(
            EventKind::of(&report("BlueScreen")),
            Some(EventKind::BugCheckReport),
            "blue screen"
        );
        assert_eq!(EventKind::of(&report("APPCRASH")), None, "app crash report");
    }
}
