use std::fmt::{self, Display, Formatter};

use crate::doctor::crash_key::CrashKeySetting;
use crate::doctor::doctor_report::{DoctorInputs, RECOMMENDED_MINIDUMPS};
use crate::doctor::dump_settings::{CRASH_CONTROL_KEY, DEFAULT_MINIDUMPS, DumpType};
use crate::doctor::keyboard_driver::KeyboardDriver;

/// The value Windows uses for an automatic memory dump, which `--fix` sets.
const AUTOMATIC_DUMP: u32 = 7;

/// One `DWORD` value `doctor --fix` sets under `HKEY_LOCAL_MACHINE`, with the value it replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryChange {
    /// The key, under `HKEY_LOCAL_MACHINE`.
    pub key: String,
    /// The value's name.
    pub value: String,
    /// What it holds now, `None` when it isn't set.
    pub previous: Option<u32>,
    /// What `--fix` sets it to.
    pub new: u32,
}

/// Whether `doctor --fix` turns on the crash key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashKeyFix {
    /// Leave the keyboard drivers' values as they are.
    Leave,
    /// Set `CrashOnCtrlScroll` 1 for the USB and PS/2 keyboard drivers when no driver has a
    /// crash key configured, working or not.
    EnableDefault,
}

impl RegistryChange {
    /// The changes `doctor --fix` makes for what `inputs` found: automatic dumps when the dump
    /// type writes no `MEMORY.DMP`, [`RECOMMENDED_MINIDUMPS`] small dumps when Windows keeps its
    /// default 5 or fewer, `AlwaysKeepMemoryDump` 1, and with [`CrashKeyFix::EnableDefault`] the
    /// default crash key. Nothing else, and never a deletion.
    #[must_use]
    pub fn plan(inputs: &DoctorInputs, crash_key: CrashKeyFix) -> Vec<Self> {
        let dump = &inputs.dump;
        let mut changes = Vec::new();
        let crash_control = |value: &str, previous: Option<u32>, new: u32| Self {
            key: CRASH_CONTROL_KEY.to_owned(),
            value: value.to_owned(),
            previous,
            new,
        };
        if matches!(
            dump.dump_type(),
            DumpType::None | DumpType::Small | DumpType::Unknown(_)
        ) {
            changes.push(crash_control(
                "CrashDumpEnabled",
                dump.crash_dump_enabled,
                AUTOMATIC_DUMP,
            ));
        }
        if dump.minidumps_kept() <= DEFAULT_MINIDUMPS {
            changes.push(crash_control(
                "MinidumpsCount",
                dump.minidumps_count,
                RECOMMENDED_MINIDUMPS,
            ));
        }
        if dump.always_keep_memory_dump != Some(1) {
            changes.push(crash_control(
                "AlwaysKeepMemoryDump",
                dump.always_keep_memory_dump,
                1,
            ));
        }
        let configured = inputs
            .keyboards
            .iter()
            .any(|keyboard| keyboard.setting() != CrashKeySetting::Off);
        if crash_key == CrashKeyFix::EnableDefault && !configured {
            for keyboard in &inputs.keyboards {
                if keyboard.installed
                    && matches!(
                        keyboard.driver,
                        KeyboardDriver::Kbdhid | KeyboardDriver::I8042prt
                    )
                {
                    changes.push(Self {
                        key: keyboard.driver.parameters_key(),
                        value: "CrashOnCtrlScroll".to_owned(),
                        previous: keyboard.crash_on_ctrl_scroll,
                        new: 1,
                    });
                }
            }
        }
        changes
    }
}

impl Display for RegistryChange {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let previous = self
            .previous
            .map_or_else(|| "not set".to_owned(), |value| value.to_string());
        write!(
            f,
            r"HKLM\{}\{}: {previous} -> {} (REG_DWORD)",
            self.key, self.value, self.new
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{CrashKeyFix, RegistryChange};
    use crate::doctor::crash_key::KeyboardCrashSettings;
    use crate::doctor::doctor_report::DoctorInputs;
    use crate::doctor::dump_settings::DumpSettings;
    use crate::doctor::keyboard_driver::KeyboardDriver;
    use crate::doctor::machine_facts::{MachineFacts, RecorderState, ServiceState};

    fn inputs(dump: DumpSettings, keyboards: Vec<KeyboardCrashSettings>) -> DoctorInputs {
        DoctorInputs {
            dump,
            keyboards,
            machine: MachineFacts {
                ram_bytes: None,
                kernel_bytes: None,
                system_drive: "C:".to_owned(),
                paging_files: Vec::new(),
                dump_volume_free: None,
                memory_dump_size: None,
                minidumps: Ok(0),
                service: ServiceState::NotInstalled,
                recorder: RecorderState::NoRing(PathBuf::from("ring.bin")),
                debugger: None,
            },
        }
    }

    fn keyboard(driver: KeyboardDriver, scroll: Option<u32>) -> KeyboardCrashSettings {
        KeyboardCrashSettings {
            driver,
            installed: true,
            crash_on_ctrl_scroll: scroll,
            dump1_keys: None,
            dump2_key: None,
        }
    }

    fn values(changes: &[RegistryChange]) -> Vec<String> {
        changes
            .iter()
            .map(|change| format!("{} {:?} -> {}", change.value, change.previous, change.new))
            .collect()
    }

    #[test]
    fn this_machines_settings_need_only_more_small_dumps() {
        let dump = DumpSettings {
            crash_dump_enabled: Some(7),
            auto_reboot: Some(1),
            always_keep_memory_dump: Some(1),
            minidumps_count: Some(5),
            ..DumpSettings::default()
        };
        let changes = RegistryChange::plan(&inputs(dump, Vec::new()), CrashKeyFix::Leave);
        assert_eq!(
            values(&changes),
            vec!["MinidumpsCount Some(5) -> 50"],
            "only MinidumpsCount"
        );
    }

    #[test]
    fn no_dumps_get_automatic_and_unset_values_record_not_set() {
        let dump = DumpSettings {
            crash_dump_enabled: Some(0),
            ..DumpSettings::default()
        };
        let changes = RegistryChange::plan(&inputs(dump, Vec::new()), CrashKeyFix::Leave);
        assert_eq!(
            values(&changes),
            vec![
                "CrashDumpEnabled Some(0) -> 7",
                "MinidumpsCount None -> 50",
                "AlwaysKeepMemoryDump None -> 1",
            ],
            "all three"
        );
        assert_eq!(
            changes[1].to_string(),
            r"HKLM\SYSTEM\CurrentControlSet\Control\CrashControl\MinidumpsCount: not set -> 50 (REG_DWORD)",
            "the printed change"
        );
    }

    #[test]
    fn kernel_and_complete_dumps_are_left_alone() {
        for value in [1, 2, 7] {
            let dump = DumpSettings {
                crash_dump_enabled: Some(value),
                minidumps_count: Some(50),
                always_keep_memory_dump: Some(1),
                ..DumpSettings::default()
            };
            assert!(
                RegistryChange::plan(&inputs(dump, Vec::new()), CrashKeyFix::Leave).is_empty(),
                "CrashDumpEnabled {value}"
            );
        }
    }

    #[test]
    fn the_crash_key_is_set_only_when_asked_and_none_is_configured() {
        let dump = DumpSettings {
            minidumps_count: Some(50),
            always_keep_memory_dump: Some(1),
            ..DumpSettings::default()
        };
        let none = vec![
            keyboard(KeyboardDriver::Kbdhid, None),
            keyboard(KeyboardDriver::I8042prt, None),
            keyboard(KeyboardDriver::Hyperkbd, None),
        ];
        assert!(
            RegistryChange::plan(&inputs(dump.clone(), none.clone()), CrashKeyFix::Leave)
                .is_empty(),
            "not asked"
        );
        let changes = RegistryChange::plan(&inputs(dump.clone(), none), CrashKeyFix::EnableDefault);
        let keys: Vec<&str> = changes.iter().map(|change| change.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                r"SYSTEM\CurrentControlSet\Services\kbdhid\Parameters",
                r"SYSTEM\CurrentControlSet\Services\i8042prt\Parameters"
            ],
            "USB and PS/2, not Hyper-V"
        );
        let configured = vec![KeyboardCrashSettings {
            dump1_keys: Some(2),
            dump2_key: Some(0x0f),
            ..keyboard(KeyboardDriver::Kbdhid, None)
        }];
        assert!(
            RegistryChange::plan(&inputs(dump, configured), CrashKeyFix::EnableDefault).is_empty(),
            "a custom combination is kept"
        );
    }
}
