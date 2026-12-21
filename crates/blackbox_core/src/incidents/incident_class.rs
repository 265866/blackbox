use std::fmt::{self, Display, Formatter};

use crate::incidents::event_kind::EventKind;

/// How a failure showed itself: one of the fixed ways a Windows session can end, or a failure
/// Windows survived.
///
/// The classes follow the mechanisms Windows has for ending a session and reporting a
/// failure, not causes: a bug check either wrote its dump or didn't, the power button was held
/// or it wasn't. The evidence inside each event is decoded generically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IncidentClass {
    /// Windows shut down or restarted cleanly. Not an incident.
    CleanShutdown,
    /// A bug check, and Windows wrote its crash dump.
    BugCheckWithDump,
    /// A bug check whose crash dump wasn't written.
    BugCheckWithoutDump,
    /// Bug check `0xE2`, `MANUALLY_INITIATED_CRASH`: someone pressed the crash key, usually
    /// during a freeze.
    ManualCrash,
    /// Bug check `0x1C8`, `MANUALLY_INITIATED_POWER_BUTTON_HOLD`: Windows turned a held power
    /// button into a bug check, so the machine was hung.
    PowerButtonBugCheck,
    /// Windows shut down for a critical thermal event the firmware reported.
    ThermalShutdown,
    /// The power button was held until the machine turned off, and Windows saw it.
    PowerButtonHold,
    /// Windows stopped with no bug check, no button press and no freeze before it: power loss,
    /// a reset, or a power supply, voltage regulator or thermal trip, which look the same to
    /// Windows.
    HardResetOrPowerLoss,
    /// Windows stopped with no bug check and no button press, minutes after it went silent: the
    /// machine hung and was reset, or lost power and was switched back on, which Windows can't
    /// tell apart.
    SilentThenReset,
    /// The recorder stopped without its clean-shutdown marker while Windows kept running: its
    /// process was killed or crashed.
    RecorderStopped,
    /// A hardware error that WHEA reported, such as a corrected machine check.
    HardwareError,
    /// A kernel component failed and Windows recovered with a live kernel report.
    KernelLiveDump,
    /// The display driver reported an error or reset the GPU.
    DisplayDriverError,
    /// A disk, storage controller or file system error.
    StorageError,
    /// A program crashed.
    AppCrash,
    /// A program hung and was closed.
    AppHang,
    /// Windows ran low on virtual memory.
    ResourceExhaustion,
    /// A device was removed because it was failing.
    DeviceFailure,
}

/// Every class, for parsing the store's text back.
const ALL: [IncidentClass; 18] = [
    IncidentClass::CleanShutdown,
    IncidentClass::BugCheckWithDump,
    IncidentClass::BugCheckWithoutDump,
    IncidentClass::ManualCrash,
    IncidentClass::PowerButtonBugCheck,
    IncidentClass::ThermalShutdown,
    IncidentClass::PowerButtonHold,
    IncidentClass::HardResetOrPowerLoss,
    IncidentClass::SilentThenReset,
    IncidentClass::RecorderStopped,
    IncidentClass::HardwareError,
    IncidentClass::KernelLiveDump,
    IncidentClass::DisplayDriverError,
    IncidentClass::StorageError,
    IncidentClass::AppCrash,
    IncidentClass::AppHang,
    IncidentClass::ResourceExhaustion,
    IncidentClass::DeviceFailure,
];

impl IncidentClass {
    /// The name the store keeps and `incidents` prints, such as `bug_check_with_dump`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CleanShutdown => "clean_shutdown",
            Self::BugCheckWithDump => "bug_check_with_dump",
            Self::BugCheckWithoutDump => "bug_check_without_dump",
            Self::ManualCrash => "manual_crash",
            Self::PowerButtonBugCheck => "power_button_bug_check",
            Self::ThermalShutdown => "thermal_shutdown",
            Self::PowerButtonHold => "power_button_hold",
            Self::HardResetOrPowerLoss => "hard_reset_or_power_loss",
            Self::SilentThenReset => "silent_then_reset",
            Self::RecorderStopped => "recorder_stopped",
            Self::HardwareError => "hardware_error",
            Self::KernelLiveDump => "kernel_live_dump",
            Self::DisplayDriverError => "display_driver_error",
            Self::StorageError => "storage_error",
            Self::AppCrash => "app_crash",
            Self::AppHang => "app_hang",
            Self::ResourceExhaustion => "resource_exhaustion",
            Self::DeviceFailure => "device_failure",
        }
    }

    /// The class the store's name `text` stands for, or `None` for a name no version wrote.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        ALL.into_iter().find(|class| class.as_str() == text)
    }

    /// The incident a captured event of `kind` at `level` is on its own, when Windows kept
    /// running: a failure it reported and survived. `None` for an event that only tells how a
    /// session ended or started, which the boot classifier reads instead, and for an
    /// informational storage or device event, such as Ntfs saying a volume is healthy.
    #[must_use]
    pub fn of_live_event(kind: EventKind, level: u8) -> Option<Self> {
        let warning_or_worse = (1..=3).contains(&level);
        let class = match kind {
            EventKind::HardwareError => Self::HardwareError,
            EventKind::KernelLiveDump => Self::KernelLiveDump,
            EventKind::DisplayDriver => Self::DisplayDriverError,
            EventKind::Storage if warning_or_worse => Self::StorageError,
            EventKind::AppCrash => Self::AppCrash,
            EventKind::AppHang => Self::AppHang,
            EventKind::ResourceExhaustion => Self::ResourceExhaustion,
            EventKind::DeviceFailed => Self::DeviceFailure,
            EventKind::Storage
            | EventKind::UnexpectedRestart
            | EventKind::ThermalShutdown
            | EventKind::DirtyShutdown
            | EventKind::LogStopped
            | EventKind::KernelStarted
            | EventKind::KernelStopped
            | EventKind::BootStatus
            | EventKind::BugCheck
            | EventKind::BugCheckReport
            | EventKind::DumpWritten
            | EventKind::DumpFailed => return None,
        };
        Some(class)
    }

    /// Whether this class is a bug check, which writes a crash dump when the dump settings allow
    /// one.
    #[must_use]
    pub fn is_bug_check(self) -> bool {
        matches!(
            self,
            Self::BugCheckWithDump
                | Self::BugCheckWithoutDump
                | Self::ManualCrash
                | Self::PowerButtonBugCheck
        )
    }

    /// Whether this class ends a Windows session, as opposed to a failure Windows survived.
    #[must_use]
    pub fn ends_session(self) -> bool {
        matches!(
            self,
            Self::CleanShutdown
                | Self::BugCheckWithDump
                | Self::BugCheckWithoutDump
                | Self::ManualCrash
                | Self::PowerButtonBugCheck
                | Self::ThermalShutdown
                | Self::PowerButtonHold
                | Self::HardResetOrPowerLoss
                | Self::SilentThenReset
        )
    }
}

impl Display for IncidentClass {
    /// The class in words, such as `bug check with dump`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_str().replace('_', " "))
    }
}

#[cfg(test)]
mod tests {
    use super::{ALL, IncidentClass};
    use crate::incidents::event_kind::EventKind;

    #[test]
    fn every_class_survives_its_stored_name() {
        for class in ALL {
            assert_eq!(IncidentClass::parse(class.as_str()), Some(class), "{class}");
        }
        assert_eq!(IncidentClass::parse(""), None, "unknown names fail");
    }

    #[test]
    fn informational_storage_events_are_not_incidents() {
        assert_eq!(
            IncidentClass::of_live_event(EventKind::Storage, 4),
            None,
            "Ntfs 98 saying a volume is healthy"
        );
        assert_eq!(
            IncidentClass::of_live_event(EventKind::Storage, 2),
            Some(IncidentClass::StorageError),
            "an error"
        );
        assert_eq!(
            IncidentClass::of_live_event(EventKind::KernelLiveDump, 4),
            Some(IncidentClass::KernelLiveDump),
            "WER logs live kernel reports as information"
        );
        assert_eq!(
            IncidentClass::of_live_event(EventKind::UnexpectedRestart, 1),
            None,
            "the boot classifier reads restarts"
        );
    }
}
