//! `blackbox doctor`: whether this machine will leave evidence when it crashes or freezes. It
//! decides each check from values read elsewhere: the crash dump settings, each keyboard
//! driver's crash key, the page files, memory and disk space, the service, the recorder, the
//! debugger and the `PawnIO` driver, and plans the registry changes `doctor --fix` makes and
//! `doctor --undo` reverts.

mod crash_key;
mod doctor_check;
mod doctor_report;
mod dump_settings;
mod keyboard_driver;
mod machine_facts;
mod paging_file;
mod registry_change;
mod undo_record;

#[cfg(test)]
mod tests;

pub use crash_key::{CrashKey, CrashKeySetting, KeyboardCrashSettings};
pub use doctor_check::{DoctorCheck, Verdict};
pub use doctor_report::{DoctorInputs, DoctorReport, RECOMMENDED_MINIDUMPS};
pub use dump_settings::{CRASH_CONTROL_KEY, DEFAULT_MINIDUMPS, DumpSettings, DumpType};
pub use keyboard_driver::KeyboardDriver;
pub use machine_facts::{MachineFacts, PawnioState, RecorderState, ServiceState};
pub use paging_file::{MEMORY_MANAGEMENT_KEY, PagingFile, PagingFileSizing, drive_of};
pub use registry_change::{CrashKeyFix, RegistryChange};
pub use undo_record::{UndoEntry, UndoRecord, UndoRecordError};
