use std::fmt::{self, Display, Formatter};

use crate::doctor::dump_settings::CRASH_CONTROL_KEY;
use crate::doctor::keyboard_driver::KeyboardDriver;
use crate::doctor::registry_change::RegistryChange;

/// The first line of the file `doctor --fix` keeps its previous values in.
const HEADER: &str = "blackbox doctor undo 1";

/// The values `doctor --fix` replaced, which `doctor --undo` puts back: one line each of key,
/// value name and previous value, or `-` for a value that wasn't set, separated by tabs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UndoRecord {
    /// Each value and what it held before the first `--fix` that changed it.
    pub entries: Vec<UndoEntry>,
}

/// One value `doctor --undo` restores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoEntry {
    /// The key, under `HKEY_LOCAL_MACHINE`.
    pub key: String,
    /// The value's name.
    pub value: String,
    /// What it held, `None` when it wasn't set, so the undo removes it again.
    pub previous: Option<u32>,
}

/// Why a stored undo record doesn't read.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line} of the undo record doesn't read: {text}")]
pub struct UndoRecordError {
    /// The line, from 1.
    pub line: usize,
    /// Its text.
    pub text: String,
}

impl UndoRecord {
    /// The record `text` holds.
    ///
    /// # Errors
    ///
    /// Returns the first line that isn't the header or an entry for a value `doctor --fix` sets:
    /// `CrashDumpEnabled`, `MinidumpsCount`, `AlwaysKeepMemoryDump` or `DumpFileSize` under
    /// `CrashControl`, `DedicatedDumpFile` there as `-` alone, since `--fix` sets it only when it
    /// isn't set, `CrashOnCtrlScroll` under the USB or PS/2 keyboard driver's `Parameters`, or
    /// `Dump1Keys` or `Dump2Key` under its `crashdump`, so `--undo` touches nothing else.
    pub fn parse(text: &str) -> Result<Self, UndoRecordError> {
        let mut entries = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let error = || UndoRecordError {
                line: index + 1,
                text: line.to_owned(),
            };
            if index == 0 {
                if line != HEADER {
                    return Err(error());
                }
                continue;
            }
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            let [key, value, previous] = parts.as_slice() else {
                return Err(error());
            };
            let crash_control = *key == CRASH_CONTROL_KEY
                && [
                    "CrashDumpEnabled",
                    "MinidumpsCount",
                    "AlwaysKeepMemoryDump",
                    "DumpFileSize",
                ]
                .contains(value);
            let dedicated =
                *key == CRASH_CONTROL_KEY && *value == "DedicatedDumpFile" && *previous == "-";
            let fixed = [KeyboardDriver::Kbdhid, KeyboardDriver::I8042prt];
            let crash_key = (*value == "CrashOnCtrlScroll"
                && fixed.iter().any(|driver| *key == driver.parameters_key()))
                || (["Dump1Keys", "Dump2Key"].contains(value)
                    && fixed.iter().any(|driver| *key == driver.crashdump_key()));
            if !crash_control && !crash_key && !dedicated {
                return Err(error());
            }
            let previous = match *previous {
                "-" => None,
                number => Some(number.parse().map_err(|_| error())?),
            };
            entries.push(UndoEntry {
                key: (*key).to_owned(),
                value: (*value).to_owned(),
                previous,
            });
        }
        Ok(Self { entries })
    }

    /// Adds the previous value of each of `changes`, keeping the one already recorded for a
    /// value an earlier `--fix` changed, so an undo returns to what was there before the first.
    pub fn add(&mut self, changes: &[RegistryChange]) {
        for change in changes {
            let known = self.entries.iter().any(|entry| {
                entry.key.eq_ignore_ascii_case(&change.key)
                    && entry.value.eq_ignore_ascii_case(&change.value)
            });
            if !known {
                self.entries.push(UndoEntry {
                    key: change.key.clone(),
                    value: change.value.clone(),
                    previous: change.previous,
                });
            }
        }
    }
}

impl Display for UndoRecord {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        writeln!(f, "{HEADER}")?;
        for entry in &self.entries {
            match entry.previous {
                Some(value) => writeln!(f, "{}\t{}\t{value}", entry.key, entry.value)?,
                None => writeln!(f, "{}\t{}\t-", entry.key, entry.value)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::UndoRecord;
    use crate::doctor::dump_settings::CRASH_CONTROL_KEY;
    use crate::doctor::registry_change::{RegistryChange, RegistryData};

    fn change(value: &str, previous: Option<u32>, new: u32) -> RegistryChange {
        RegistryChange::dword(CRASH_CONTROL_KEY, value, previous, new)
    }

    #[test]
    fn a_record_reads_back_as_written() {
        let mut record = UndoRecord::default();
        record.add(&[
            change("MinidumpsCount", Some(5), 50),
            change("AlwaysKeepMemoryDump", None, 1),
            RegistryChange {
                key: CRASH_CONTROL_KEY.to_owned(),
                value: "DedicatedDumpFile".to_owned(),
                previous: None,
                new: RegistryData::String(r"C:\DedicatedDump.sys".to_owned()),
            },
            change("DumpFileSize", None, 65_793),
        ]);
        let text = record.to_string();
        assert_eq!(
            UndoRecord::parse(&text).expect("its own output"),
            record,
            "{text}"
        );
    }

    #[test]
    fn a_second_fix_keeps_the_first_previous_value() {
        let mut record = UndoRecord::default();
        record.add(&[change("MinidumpsCount", Some(5), 50)]);
        record.add(&[change("MinidumpsCount", Some(50), 60)]);
        assert_eq!(record.entries.len(), 1, "one entry");
        assert_eq!(record.entries[0].previous, Some(5), "the original value");
    }

    #[test]
    fn a_damaged_record_is_refused() {
        assert!(UndoRecord::parse("something else\n").is_err(), "header");
        assert!(
            UndoRecord::parse("blackbox doctor undo 1\nkey\tvalue\n").is_err(),
            "two fields"
        );
        assert!(
            UndoRecord::parse(&format!(
                "blackbox doctor undo 1\n{CRASH_CONTROL_KEY}\tMinidumpsCount\tfive\n"
            ))
            .is_err(),
            "not a number"
        );
    }

    #[test]
    fn only_values_fix_sets_are_accepted() {
        let accepted = format!(
            "blackbox doctor undo 1\n{CRASH_CONTROL_KEY}\tCrashDumpEnabled\t3\n\
             {CRASH_CONTROL_KEY}\tDumpFileSize\t4096\n\
             {CRASH_CONTROL_KEY}\tDedicatedDumpFile\t-\n\
             SYSTEM\\CurrentControlSet\\Services\\i8042prt\\Parameters\tCrashOnCtrlScroll\t-\n\
             SYSTEM\\CurrentControlSet\\Services\\kbdhid\\crashdump\tDump1Keys\t2\n\
             SYSTEM\\CurrentControlSet\\Services\\kbdhid\\crashdump\tDump2Key\t15\n\
             SYSTEM\\CurrentControlSet\\Services\\i8042prt\\crashdump\tDump1Keys\t-\n\
             SYSTEM\\CurrentControlSet\\Services\\i8042prt\\crashdump\tDump2Key\t-\n"
        );
        assert_eq!(
            UndoRecord::parse(&accepted)
                .expect("both kinds")
                .entries
                .len(),
            8,
            "{accepted}"
        );
        for line in [
            format!("{CRASH_CONTROL_KEY}\tDumpFile\t1"),
            format!("{CRASH_CONTROL_KEY}\tDedicatedDumpFile\t1"),
            "SYSTEM\\CurrentControlSet\\Services\\hyperkbd\\Parameters\tCrashOnCtrlScroll\t1"
                .to_owned(),
            "SYSTEM\\CurrentControlSet\\Services\\kbdhid\\Parameters\tStart\t4".to_owned(),
            "SYSTEM\\CurrentControlSet\\Services\\hyperkbd\\crashdump\tDump1Keys\t2".to_owned(),
            "SYSTEM\\CurrentControlSet\\Services\\kbdhid\\Parameters\tDump1Keys\t2".to_owned(),
            "SYSTEM\\CurrentControlSet\\Services\\kbdhid\\crashdump\tCrashOnCtrlScroll\t1"
                .to_owned(),
            "SYSTEM\\CurrentControlSet\\Services\\kbdhid\\crashdump\tDump2Key\ttwo".to_owned(),
            "SYSTEM\\CurrentControlSet\\Services\\kbdhid\\crashdump\tDumpFile\t1".to_owned(),
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run\tCrashDumpEnabled\t1".to_owned(),
        ] {
            assert!(
                UndoRecord::parse(&format!("blackbox doctor undo 1\n{line}\n")).is_err(),
                "{line}"
            );
        }
    }
}
