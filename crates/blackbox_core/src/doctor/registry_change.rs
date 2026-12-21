use std::fmt::{self, Display, Formatter};

use crate::doctor::crash_key::{CrashCombination, CrashKeySetting, KeyboardCrashSettings};
use crate::doctor::doctor_report::{DoctorInputs, DoctorReport};
use crate::doctor::keyboard_driver::KeyboardDriver;

/// The data of a registry value `doctor --fix` sets or puts back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryData {
    /// A `REG_DWORD`.
    Dword(u32),
    /// A `REG_SZ`, such as a path.
    String(String),
}

impl RegistryData {
    /// The registry type's name, as `reg add` takes it.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Dword(_) => "REG_DWORD",
            Self::String(_) => "REG_SZ",
        }
    }
}

impl Display for RegistryData {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dword(value) => write!(f, "{value}"),
            Self::String(text) => f.write_str(text),
        }
    }
}

/// One value `doctor --fix` sets under `HKEY_LOCAL_MACHINE`, with the value it replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryChange {
    /// The key, under `HKEY_LOCAL_MACHINE`.
    pub key: String,
    /// The value's name.
    pub value: String,
    /// The `DWORD` it holds now, `None` when it isn't set. `--fix` sets a string value only
    /// when it isn't set, so the undo record holds numbers alone.
    pub previous: Option<u32>,
    /// What `--fix` sets it to.
    pub new: RegistryData,
}

/// Whether `doctor --fix` turns on the crash key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashKeyFix {
    /// Leave the keyboard drivers' values as they are.
    Leave,
    /// Set `CrashOnCtrlScroll` 1 for the USB and PS/2 keyboard drivers when no driver has a
    /// crash key configured, working or not.
    EnableDefault,
    /// Set `crashdump`'s `Dump1Keys` and `Dump2Key` to the combination for the USB and PS/2
    /// keyboard drivers, in place of whatever they have, and `CrashOnCtrlScroll` to 0 where it
    /// is set, since Microsoft says a custom combination needs it 0 or absent.
    Set(CrashCombination),
}

impl RegistryChange {
    /// The change that sets the `DWORD` `key\value` from `previous` to `new`.
    #[must_use]
    pub fn dword(key: &str, value: &str, previous: Option<u32>, new: u32) -> Self {
        Self {
            key: key.to_owned(),
            value: value.to_owned(),
            previous,
            new: RegistryData::Dword(new),
        }
    }

    /// The changes `doctor --fix` makes for what `inputs` found: the changes each of
    /// [`DoctorReport::of`]'s checks carries, and the crash key `crash_key` asks for. Nothing
    /// else, and never a deletion.
    #[must_use]
    pub fn plan(inputs: &DoctorInputs, crash_key: CrashKeyFix) -> Vec<Self> {
        let mut changes: Vec<Self> = DoctorReport::of(inputs)
            .checks
            .into_iter()
            .flat_map(|check| check.changes)
            .collect();
        let configured = inputs
            .keyboards
            .iter()
            .any(|keyboard| keyboard.setting() != CrashKeySetting::Off);
        let fixed = inputs.keyboards.iter().filter(|keyboard| {
            keyboard.installed
                && matches!(
                    keyboard.driver,
                    KeyboardDriver::Kbdhid | KeyboardDriver::I8042prt
                )
        });
        match crash_key {
            CrashKeyFix::Leave => {}
            CrashKeyFix::EnableDefault => {
                if !configured {
                    changes.extend(fixed.map(|keyboard| {
                        Self::dword(
                            &keyboard.driver.parameters_key(),
                            "CrashOnCtrlScroll",
                            keyboard.crash_on_ctrl_scroll,
                            1,
                        )
                    }));
                }
            }
            CrashKeyFix::Set(combination) => {
                for keyboard in fixed {
                    changes.extend(Self::combination(keyboard, combination));
                }
            }
        }
        changes
    }

    /// The changes that make `keyboard`'s crash key `combination`: `Dump1Keys` and `Dump2Key`
    /// first, then `CrashOnCtrlScroll` 0, so a write that fails part way leaves the old key
    /// working. A value that already holds what it should is left alone.
    fn combination(keyboard: &KeyboardCrashSettings, combination: CrashCombination) -> Vec<Self> {
        let crashdump = keyboard.driver.crashdump_key();
        let mut changes = Vec::new();
        for (value, previous, new) in [
            ("Dump1Keys", keyboard.dump1_keys, combination.dump1_keys()),
            ("Dump2Key", keyboard.dump2_key, combination.dump2_key()),
        ] {
            if previous != Some(new) {
                changes.push(Self::dword(&crashdump, value, previous, new));
            }
        }
        if keyboard
            .crash_on_ctrl_scroll
            .is_some_and(|value| value != 0)
        {
            changes.push(Self::dword(
                &keyboard.driver.parameters_key(),
                "CrashOnCtrlScroll",
                keyboard.crash_on_ctrl_scroll,
                0,
            ));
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
            r"HKLM\{}\{}: {previous} -> {} ({})",
            self.key,
            self.value,
            self.new,
            self.new.type_name()
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{CrashKeyFix, RegistryChange};
    use crate::doctor::crash_key::{CrashCombination, KeyboardCrashSettings};
    use crate::doctor::doctor_report::DoctorInputs;
    use crate::doctor::dump_settings::DumpSettings;
    use crate::doctor::keyboard_driver::KeyboardDriver;
    use crate::doctor::machine_facts::{
        LastBugCheck, MachineFacts, PawnioState, RecorderState, ServiceState,
    };

    const GIB: u64 = 1 << 30;

    fn inputs(dump: DumpSettings, keyboards: Vec<KeyboardCrashSettings>) -> DoctorInputs {
        DoctorInputs {
            dump,
            keyboards,
            machine: MachineFacts {
                ram_bytes: None,
                kernel_bytes: None,
                system_drive: "C:".to_owned(),
                paging_files: Vec::new(),
                dedicated_dump_bytes: None,
                dump_volume_free: None,
                service: ServiceState::NotInstalled,
                recorder: RecorderState::NoRing(PathBuf::from("ring.bin")),
                debugger: None,
                pawnio: PawnioState::NotInstalled,
                last_bug_check: LastBugCheck::None,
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
    fn settings_as_recommended_need_only_more_small_dumps() {
        let dump = DumpSettings {
            crash_dump_enabled: Some(7),
            always_keep_memory_dump: Some(1),
            minidumps_count: Some(5),
            ..DumpSettings::default()
        };
        let changes = RegistryChange::plan(&inputs(dump, Vec::new()), CrashKeyFix::Leave);
        assert_eq!(
            values(&changes),
            vec!["MinidumpsCount Some(5) -> 50"],
            "only MinidumpsCount, since memory is unknown"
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
                "AlwaysKeepMemoryDump None -> 1",
                "MinidumpsCount None -> 50",
            ],
            "all three"
        );
        assert_eq!(
            changes[2].to_string(),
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
    fn a_dump_without_room_gets_a_dedicated_dump_file() {
        let dump = DumpSettings {
            crash_dump_enabled: Some(7),
            minidumps_count: Some(50),
            always_keep_memory_dump: Some(1),
            dump_file: PathBuf::from(r"C:\Windows\MEMORY.DMP"),
            ..DumpSettings::default()
        };
        let mut inputs = inputs(dump, Vec::new());
        inputs.machine.ram_bytes = Some(64 * GIB);
        inputs.machine.dump_volume_free = Some(248 * GIB);
        let changes = RegistryChange::plan(&inputs, CrashKeyFix::Leave);
        assert_eq!(
            changes.iter().map(ToString::to_string).collect::<Vec<_>>(),
            vec![
                r"HKLM\SYSTEM\CurrentControlSet\Control\CrashControl\DedicatedDumpFile: not set -> C:\DedicatedDump.sys (REG_SZ)",
                r"HKLM\SYSTEM\CurrentControlSet\Control\CrashControl\DumpFileSize: not set -> 65793 (REG_DWORD)",
            ],
            "memory plus 257 MiB on the dump's drive"
        );
        inputs.machine.dump_volume_free = Some(100 * GIB);
        assert!(
            RegistryChange::plan(&inputs, CrashKeyFix::Leave).is_empty(),
            "under twice the file's size free"
        );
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

    fn recommended() -> DumpSettings {
        DumpSettings {
            minidumps_count: Some(50),
            always_keep_memory_dump: Some(1),
            ..DumpSettings::default()
        }
    }

    fn set(text: &str) -> CrashKeyFix {
        CrashKeyFix::Set(
            text.parse::<CrashCombination>()
                .expect("a valid combination"),
        )
    }

    #[test]
    fn a_named_combination_replaces_this_machines_custom_one() {
        let this_machine = vec![
            KeyboardCrashSettings {
                dump1_keys: Some(2),
                dump2_key: Some(0x0f),
                ..keyboard(KeyboardDriver::Kbdhid, None)
            },
            keyboard(KeyboardDriver::I8042prt, None),
            keyboard(KeyboardDriver::Hyperkbd, None),
        ];
        let changes =
            RegistryChange::plan(&inputs(recommended(), this_machine), set("right-ctrl+f12"));
        assert_eq!(
            changes.iter().map(ToString::to_string).collect::<Vec<_>>(),
            vec![
                r"HKLM\SYSTEM\CurrentControlSet\Services\kbdhid\crashdump\Dump2Key: 15 -> 123 (REG_DWORD)",
                r"HKLM\SYSTEM\CurrentControlSet\Services\i8042prt\crashdump\Dump1Keys: not set -> 2 (REG_DWORD)",
                r"HKLM\SYSTEM\CurrentControlSet\Services\i8042prt\crashdump\Dump2Key: not set -> 123 (REG_DWORD)",
            ],
            "Dump1Keys 2 stays on kbdhid, and Hyper-V's keyboard is left alone"
        );
    }

    #[test]
    fn a_named_combination_turns_off_crash_on_ctrl_scroll_and_skips_what_holds() {
        let keyboards = vec![
            keyboard(KeyboardDriver::Kbdhid, Some(1)),
            KeyboardCrashSettings {
                dump1_keys: Some(2),
                dump2_key: Some(125),
                ..keyboard(KeyboardDriver::I8042prt, Some(0))
            },
            KeyboardCrashSettings {
                installed: false,
                ..keyboard(KeyboardDriver::Hyperkbd, Some(1))
            },
        ];
        let changes = RegistryChange::plan(
            &inputs(recommended(), keyboards),
            set("right-ctrl+scroll-lock"),
        );
        assert_eq!(
            values(&changes),
            vec![
                "Dump1Keys None -> 2",
                "Dump2Key None -> 125",
                "CrashOnCtrlScroll Some(1) -> 0",
            ],
            "kbdhid gets the default as crashdump values; i8042prt has them already"
        );
        assert_eq!(
            changes[2].key, r"SYSTEM\CurrentControlSet\Services\kbdhid\Parameters",
            "CrashOnCtrlScroll last"
        );
    }

    #[test]
    fn a_named_combination_skips_drivers_that_arent_installed() {
        let keyboards = vec![
            KeyboardCrashSettings {
                installed: false,
                ..keyboard(KeyboardDriver::I8042prt, None)
            },
            KeyboardCrashSettings {
                dump1_keys: Some(2),
                dump2_key: Some(0x0f),
                ..keyboard(KeyboardDriver::Kbdhid, None)
            },
        ];
        assert!(
            RegistryChange::plan(
                &inputs(recommended(), keyboards),
                set("right-ctrl+backspace")
            )
            .is_empty(),
            "kbdhid has it already and i8042prt isn't installed"
        );
    }
}
