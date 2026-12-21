use std::path::PathBuf;

use blackbox_core::doctor::{
    CRASH_CONTROL_KEY, DumpSettings, KeyboardCrashSettings, KeyboardDriver, RegistryChange,
    RegistryData, UndoEntry,
};
use blackbox_core::dumps::{ArchiveKind, ArchiveSource};

use crate::data_dir_error::DataDirError;
use crate::win_error::WinError;
use crate::{data_dir, registry};

/// The crash dump settings under `CrashControl`, which any account can read, with `DumpFile`
/// defaulting to `MEMORY.DMP` in the Windows folder `SystemRoot` names.
#[must_use]
pub fn dump_settings() -> DumpSettings {
    let dword = |value: &str| registry::dword(CRASH_CONTROL_KEY, value);
    let path = |value: &str| registry::string(CRASH_CONTROL_KEY, value).map(PathBuf::from);
    DumpSettings {
        crash_dump_enabled: dword("CrashDumpEnabled"),
        filter_pages: dword("FilterPages"),
        always_keep_memory_dump: dword("AlwaysKeepMemoryDump"),
        minidumps_count: dword("MinidumpsCount"),
        dump_file: path("DumpFile").unwrap_or_else(|| windows_dir().join("MEMORY.DMP")),
        minidump_dir: path("MinidumpDir"),
        dedicated_dump_file: path("DedicatedDumpFile"),
        dump_file_size_mib: dword("DumpFileSize"),
    }
}

/// Each keyboard driver's crash key values, and whether its service is installed.
#[must_use]
pub fn keyboard_crash_settings() -> Vec<KeyboardCrashSettings> {
    KeyboardDriver::ALL
        .into_iter()
        .map(|driver| KeyboardCrashSettings {
            driver,
            installed: registry::key_exists(&format!(
                r"SYSTEM\CurrentControlSet\Services\{}",
                driver.service()
            )),
            crash_on_ctrl_scroll: registry::dword(&driver.parameters_key(), "CrashOnCtrlScroll"),
            dump1_keys: registry::dword(&driver.crashdump_key(), "Dump1Keys"),
            dump2_key: registry::dword(&driver.crashdump_key(), "Dump2Key"),
        })
        .collect()
}

/// Sets the value `change` names to its new value.
///
/// # Errors
///
/// Returns the registry's error, such as access denied without elevation.
pub fn apply_registry_change(change: &RegistryChange) -> Result<(), WinError> {
    set(&change.key, &change.value, &change.new)
}

fn set(key: &str, value: &str, data: &RegistryData) -> Result<(), WinError> {
    match data {
        RegistryData::Dword(number) => registry::set_dword(key, value, *number),
        RegistryData::String(text) => registry::set_string(key, value, text),
    }
}

/// Puts back the value `entry` recorded: sets it to its previous value, or removes it when it
/// wasn't set before.
///
/// # Errors
///
/// Returns the registry's error, such as access denied without elevation.
pub fn restore_registry_value(entry: &UndoEntry) -> Result<(), WinError> {
    match entry.previous {
        Some(previous) => registry::set_dword(&entry.key, &entry.value, previous),
        None => registry::delete_value(&entry.key, &entry.value),
    }
}

/// The registry key of the Windows folder, as `SystemRoot`, which no account but an
/// administrator can change, unlike the environment variable.
const WINDOWS_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// Where Windows keeps crash evidence: the small dumps in `MinidumpDir`, the live kernel reports
/// in `LiveKernelReports` or the folder `LiveKernelReportsPath` names, the kernel reports of
/// Windows Error Reporting under `%ProgramData%\Microsoft\Windows\WER`, queued and archived, and
/// `MEMORY.DMP` at `DumpFile`.
///
/// # Errors
///
/// Returns an error when Windows can't say where `%ProgramData%` is.
pub fn crash_evidence_sources() -> Result<Vec<ArchiveSource>, DataDirError> {
    let settings = dump_settings();
    let windows = windows_dir();
    let live = registry::string(
        &format!(r"{CRASH_CONTROL_KEY}\LiveKernelReports"),
        "LiveKernelReportsPath",
    )
    .map_or_else(|| windows.join("LiveKernelReports"), PathBuf::from);
    let reporting = data_dir::program_data_dir()?
        .parent()
        .map_or_else(PathBuf::new, |data| data.join(r"Microsoft\Windows\WER"));
    let source = |kind, path| ArchiveSource { kind, path };
    Ok(vec![
        source(
            ArchiveKind::Minidump,
            settings
                .minidump_dir
                .unwrap_or_else(|| windows.join("Minidump")),
        ),
        source(ArchiveKind::LiveKernelDump, live),
        source(ArchiveKind::WerReport, reporting.join("ReportQueue")),
        source(ArchiveKind::WerReport, reporting.join("ReportArchive")),
        source(ArchiveKind::MemoryDump, settings.dump_file),
    ])
}

/// The Windows folder, from `SystemRoot` under [`WINDOWS_KEY`].
fn windows_dir() -> PathBuf {
    registry::string(WINDOWS_KEY, "SystemRoot")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
}

/// The current value of `HKEY_LOCAL_MACHINE\{key}\{value}`, read as the type of `like`, to check
/// a change took.
#[must_use]
pub fn registry_data(key: &str, value: &str, like: &RegistryData) -> Option<RegistryData> {
    match like {
        RegistryData::Dword(_) => registry::dword(key, value).map(RegistryData::Dword),
        RegistryData::String(_) => registry::string(key, value).map(RegistryData::String),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn this_machines_dump_paths_are_expanded() {
        let settings = super::dump_settings();
        let file = settings.dump_file.display().to_string();
        assert!(!file.contains('%'), "the variables are expanded: {file}");
        assert!(
            file.to_ascii_uppercase().ends_with("MEMORY.DMP"),
            "the memory dump: {file}"
        );
    }

    #[test]
    fn every_keyboard_driver_is_read() {
        let keyboards = super::keyboard_crash_settings();
        assert_eq!(keyboards.len(), 3, "kbdhid, i8042prt and hyperkbd");
        assert!(
            keyboards[0].installed,
            "every Windows has kbdhid for USB keyboards"
        );
    }
}
