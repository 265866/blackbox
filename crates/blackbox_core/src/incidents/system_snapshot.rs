use std::collections::BTreeMap;

use crate::decode::CpuSignature;
use crate::utc_micros::UtcMicros;

/// The key of the processor's signature in a snapshot.
pub const CPU_SIGNATURE: &str = "cpu.signature";

/// The key of the processor's microcode revision in a snapshot.
pub const CPU_MICROCODE: &str = "cpu.microcode";

/// What the machine was, taken once per recorder session: the processor and its microcode, the
/// firmware, the board, each memory module, each GPU and its driver, each drive and its
/// firmware, and the Windows build, as dotted keys such as `bios.version` to their values.
///
/// Keeping the values as plain keys lets two snapshots be compared without knowing what each
/// key means, so a new kind of value needs no new comparison code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSnapshot {
    /// When it was taken.
    pub taken: UtcMicros,
    /// When the Windows session it was taken in started.
    pub boot: Option<UtcMicros>,
    /// Each value by its key.
    pub items: BTreeMap<String, String>,
}

/// One value that differs between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotChange {
    /// The value's key, such as `gpu.0000.driver`.
    pub key: String,
    /// The value in the earlier snapshot, or `None` when it had none.
    pub before: Option<String>,
    /// The value in the later snapshot, or `None` when it has none.
    pub after: Option<String>,
}

impl SystemSnapshot {
    /// An empty snapshot taken at `taken` in the Windows session that started at `boot`.
    #[must_use]
    pub fn new(taken: UtcMicros, boot: Option<UtcMicros>) -> Self {
        Self {
            taken,
            boot,
            items: BTreeMap::new(),
        }
    }

    /// Sets `key` to `value`, trimmed, unless it is empty.
    pub fn set(&mut self, key: &str, value: &str) {
        let value = value.trim();
        if !value.is_empty() {
            self.items.insert(key.to_owned(), value.to_owned());
        }
    }

    /// The value of `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.items.get(key).map(String::as_str)
    }

    /// The values that differ from `earlier`, in key order.
    #[must_use]
    pub fn changes_since(&self, earlier: &Self) -> Vec<SnapshotChange> {
        let mut changes = Vec::new();
        for (key, before) in &earlier.items {
            match self.items.get(key) {
                Some(after) if after == before => {}
                after => changes.push(SnapshotChange {
                    key: key.clone(),
                    before: Some(before.clone()),
                    after: after.cloned(),
                }),
            }
        }
        for (key, after) in &self.items {
            if !earlier.items.contains_key(key) {
                changes.push(SnapshotChange {
                    key: key.clone(),
                    before: None,
                    after: Some(after.clone()),
                });
            }
        }
        changes.sort_by(|left, right| left.key.cmp(&right.key));
        changes
    }

    /// The processor signature in Windows' `Identifier` text for it, such as
    /// `Intel64 Family 6 Model 158 Stepping 13`, rebuilt as `CPUID` leaf 1 encodes it: a family
    /// past 15 goes in the extended family field, and a model past 15 in the extended model.
    #[must_use]
    pub fn signature_from_identifier(identifier: &str) -> Option<CpuSignature> {
        let mut words = identifier.split_whitespace();
        let mut value_after = |name: &str| -> Option<u32> {
            words
                .by_ref()
                .skip_while(|word| *word != name)
                .nth(1)?
                .parse()
                .ok()
        };
        let family = value_after("Family")?;
        let model = value_after("Model")?;
        let stepping = value_after("Stepping")?;
        if stepping > 0xf || model > 0xff || family > 0xff + 0xf {
            return None;
        }
        let base_family = family.min(0xf);
        let extended_family = family - base_family;
        Some(CpuSignature::new(
            (extended_family << 20)
                | ((model >> 4) << 16)
                | (base_family << 8)
                | ((model & 0xf) << 4)
                | stepping,
        ))
    }

    /// The microcode revision in Windows' `Update Revision` value, which holds it as a
    /// little-endian number in 4 bytes, or in the upper half of 8 bytes on older builds.
    #[must_use]
    pub fn microcode_from_update_revision(bytes: &[u8]) -> Option<String> {
        if bytes.is_empty() || bytes.len() > 8 {
            return None;
        }
        let mut padded = [0; 8];
        padded[..bytes.len()].copy_from_slice(bytes);
        let value = u64::from_le_bytes(padded);
        let revision = if value > u64::from(u32::MAX) {
            value >> 32
        } else {
            value
        };
        Some(format!("0x{revision:x}"))
    }
}

#[cfg(test)]
mod tests {
    use super::SystemSnapshot;
    use crate::utc_micros::UtcMicros;

    fn snapshot(items: &[[&str; 2]]) -> SystemSnapshot {
        let mut snapshot = SystemSnapshot::new(UtcMicros::from_micros(0), None);
        for [key, value] in items {
            snapshot.set(key, value);
        }
        snapshot
    }

    #[test]
    fn changes_list_what_changed_appeared_and_went() {
        let earlier = snapshot(&[
            ["bios.version", "F13"],
            ["cpu.model", "Example CPU"],
            ["gpu.0000.driver", "31.0.15.1"],
            ["memory.DIMM_A1.configured_speed", "2666 MT/s"],
        ]);
        let later = snapshot(&[
            ["bios.version", "F14a"],
            ["cpu.model", "Example CPU"],
            ["gpu.0000.driver", "31.0.15.1"],
            ["memory.DIMM_B1.configured_speed", "3600 MT/s"],
        ]);
        let changes = later.changes_since(&earlier);
        let lines: Vec<String> = changes
            .iter()
            .map(|change| format!("{} {:?} -> {:?}", change.key, change.before, change.after))
            .collect();
        assert_eq!(
            lines,
            [
                "bios.version Some(\"F13\") -> Some(\"F14a\")",
                "memory.DIMM_A1.configured_speed Some(\"2666 MT/s\") -> None",
                "memory.DIMM_B1.configured_speed None -> Some(\"3600 MT/s\")",
            ],
            "unchanged values stay out"
        );
        assert!(
            later.changes_since(&later).is_empty(),
            "a snapshot has no changes from itself"
        );
    }

    #[test]
    fn empty_values_are_left_out() {
        let snapshot = snapshot(&[["board", "  "], ["os.build", " 10.0.26200.9974 "]]);
        assert_eq!(snapshot.get("board"), None, "blank");
        assert_eq!(snapshot.get("os.build"), Some("10.0.26200.9974"), "trimmed");
    }

    #[test]
    fn the_signature_is_rebuilt_from_windows_identifier() {
        let signature = |text: &str| {
            SystemSnapshot::signature_from_identifier(text).map(|signature| signature.to_string())
        };
        assert_eq!(
            signature("Intel64 Family 6 Model 158 Stepping 13").as_deref(),
            Some("906ED"),
            "Coffee Lake, as CPUID reports it"
        );
        assert_eq!(
            signature("AMD64 Family 25 Model 33 Stepping 2").as_deref(),
            Some("A20F12"),
            "Zen 3: family 25 is 0xF plus extended family 0xA"
        );
        assert_eq!(signature("Intel64 Family 6"), None, "incomplete");
    }

    #[test]
    fn the_microcode_revision_reads_from_either_layout() {
        assert_eq!(
            SystemSnapshot::microcode_from_update_revision(&[0x04, 0x01, 0, 0]).as_deref(),
            Some("0x104"),
            "the 4-byte value on this machine"
        );
        assert_eq!(
            SystemSnapshot::microcode_from_update_revision(&[0, 0, 0, 0, 0xde, 0, 0, 0]).as_deref(),
            Some("0xde"),
            "the 8-byte value with the revision in its upper half"
        );
        assert_eq!(
            SystemSnapshot::microcode_from_update_revision(&[]),
            None,
            "empty"
        );
    }
}
