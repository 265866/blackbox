use std::fmt::{self, Display, Formatter};

/// A logical processor, by its processor group and its number in the group, as Windows numbers
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LogicalCpu {
    /// The processor group.
    pub group: u16,
    /// The number within the group, 0 to 63.
    pub number: u8,
}

/// Why a `GetLogicalProcessorInformationEx` buffer couldn't be read.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the processor information is malformed at byte {offset}: {problem}")]
pub struct ProcessorInfoError {
    offset: usize,
    problem: &'static str,
}

/// `RelationProcessorCore` in `LOGICAL_PROCESSOR_RELATIONSHIP`.
const RELATION_PROCESSOR_CORE: u32 = 0;

/// The offset of `GroupMask` in `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX`: `Relationship` and
/// `Size`, then `PROCESSOR_RELATIONSHIP`'s `Flags`, `EfficiencyClass`, 20 reserved bytes and
/// `GroupCount`.
const GROUP_MASK_OFFSET: usize = 32;

/// The size of a `GROUP_AFFINITY` on x64: an 8-byte `Mask`, a 2-byte `Group` and 6 reserved
/// bytes.
const GROUP_AFFINITY_LEN: usize = 16;

impl LogicalCpu {
    /// The first logical processor of each processor core in `info`, the buffer
    /// `GetLogicalProcessorInformationEx(RelationProcessorCore)` fills, in the order Windows
    /// lists the cores. A per-core register read on that processor reads its core.
    ///
    /// # Errors
    ///
    /// Returns an error when an entry's size runs past the buffer or is too small for its
    /// fields, or a core has no processor in its mask.
    pub fn first_of_each_core(info: &[u8]) -> Result<Vec<Self>, ProcessorInfoError> {
        let mut cores = Vec::new();
        let mut offset = 0;
        while offset < info.len() {
            let fail = |problem| ProcessorInfoError { offset, problem };
            let entry = info.get(offset..).ok_or(fail("past the end"))?;
            let relationship = read_u32(entry, 0).ok_or(fail("a truncated header"))?;
            let size = read_u32(entry, 4).ok_or(fail("a truncated header"))?;
            let size = usize::try_from(size).map_err(|_| fail("an entry too large"))?;
            if size < 8 || size > entry.len() {
                return Err(fail("an entry size outside the buffer"));
            }
            let entry = &entry[..size];
            if relationship == RELATION_PROCESSOR_CORE {
                let mask_end = GROUP_MASK_OFFSET + GROUP_AFFINITY_LEN;
                let mask = entry
                    .get(GROUP_MASK_OFFSET..mask_end)
                    .ok_or(fail("a core entry without a group mask"))?;
                let bits = u64::from_le_bytes(mask[..8].try_into().map_err(|_| fail("a mask"))?);
                let group = u16::from_le_bytes([mask[8], mask[9]]);
                if bits == 0 {
                    return Err(fail("a core with no processor"));
                }
                let number = u8::try_from(bits.trailing_zeros()).map_err(|_| fail("a mask"))?;
                cores.push(Self { group, number });
            }
            offset += size;
        }
        Ok(cores)
    }
}

impl Display for LogicalCpu {
    /// `6` for processor 6 of group 0, `1-6` for processor 6 of group 1, as the `pdh` source
    /// names its per-processor channels.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if self.group == 0 {
            write!(f, "{}", self.number)
        } else {
            write!(f, "{}-{}", self.group, self.number)
        }
    }
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::LogicalCpu;

    fn core_entry(mask: u64, group: u16) -> Vec<u8> {
        let mut entry = vec![0; 48];
        entry[4..8].copy_from_slice(&48u32.to_le_bytes());
        entry[8] = 1;
        entry[30..32].copy_from_slice(&1u16.to_le_bytes());
        entry[32..40].copy_from_slice(&mask.to_le_bytes());
        entry[40..42].copy_from_slice(&group.to_le_bytes());
        entry
    }

    #[test]
    fn each_core_gives_its_first_processor() {
        let mut info = core_entry(0b11, 0);
        info.extend(core_entry(0b1100, 0));
        info.extend(core_entry(0b1, 1));
        let cores = LogicalCpu::first_of_each_core(&info).expect("well formed");
        assert_eq!(
            cores,
            [
                LogicalCpu {
                    group: 0,
                    number: 0
                },
                LogicalCpu {
                    group: 0,
                    number: 2
                },
                LogicalCpu {
                    group: 1,
                    number: 0
                },
            ],
            "two hyperthreaded cores, then one in group 1"
        );
        let names: Vec<String> = cores.iter().map(ToString::to_string).collect();
        assert_eq!(names, ["0", "2", "1-0"], "named as pdh names processors");
    }

    #[test]
    fn other_relationships_are_skipped() {
        let mut info = vec![0; 16];
        info[0..4].copy_from_slice(&2u32.to_le_bytes());
        info[4..8].copy_from_slice(&16u32.to_le_bytes());
        info.extend(core_entry(0b10, 0));
        let cores = LogicalCpu::first_of_each_core(&info).expect("well formed");
        assert_eq!(
            cores,
            [LogicalCpu {
                group: 0,
                number: 1
            }],
            "the cache entry before the core is skipped"
        );
    }

    #[test]
    fn malformed_buffers_are_errors() {
        let mut short = core_entry(1, 0);
        short[4..8].copy_from_slice(&64u32.to_le_bytes());
        assert!(
            LogicalCpu::first_of_each_core(&short).is_err(),
            "a size past the end"
        );
        let mut zero = core_entry(1, 0);
        zero[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert!(
            LogicalCpu::first_of_each_core(&zero).is_err(),
            "a zero size would never advance"
        );
        assert!(
            LogicalCpu::first_of_each_core(&core_entry(0, 0)).is_err(),
            "an empty mask"
        );
        assert!(
            LogicalCpu::first_of_each_core(&[0; 5]).is_err(),
            "a truncated header"
        );
        assert_eq!(
            LogicalCpu::first_of_each_core(&[]).expect("empty"),
            [],
            "no entries, no cores"
        );
    }
}
