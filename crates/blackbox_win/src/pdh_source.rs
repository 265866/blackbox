use std::{ptr, slice};

use blackbox_core::{
    Channel, Prominence, Source, SourceCadence, SourceError, SourceReport, SourceState, Unit,
};
use windows_sys::Win32::System::Performance::{
    PDH_COUNTER_INFO_W, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT,
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddCounterW,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhExpandWildCardPathW,
    PdhGetCounterInfoW, PdhGetFormattedCounterValue, PdhOpenQueryW, PdhRemoveCounter,
};

use crate::opaque_handle::OpaqueHandle;
use crate::opened_source::OpenedSource;
use crate::wide;
use crate::win_error::WinError;

const SOURCE: &str = "pdh";

/// `PDH_FMT_NOCAP100` from `pdh.h`: don't cap percentages at 100, since processor performance
/// passes 100 while the CPU boosts.
const PDH_FMT_NOCAP100: PDH_FMT = 0x8000;

const FORMAT: PDH_FMT = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// The Windows performance counters, every 100 ms: CPU power from the Energy Meter (RAPL), CPU
/// frequency, utility and limit flags from Processor Information, disk latency and queue depth,
/// and memory commit. They need neither a driver nor elevation, and are named in English, so
/// they work on every display language.
#[derive(Debug)]
pub struct PdhSource {
    query: OpaqueHandle,
    counters: Vec<Counter>,
    channels: Vec<Channel>,
    missing: Vec<&'static str>,
}

/// One counter in the query and the channel its value goes to.
#[derive(Debug)]
struct Counter {
    handle: OpaqueHandle,
    scale: f64,
    channel: usize,
}

/// A counter path and how its values become channels.
struct Spec {
    path: &'static str,
    unit: Unit,
    scale: f64,
    naming: Naming,
}

enum Naming {
    /// One channel with this key.
    Fixed {
        key: &'static str,
        prominence: Prominence,
    },
    /// A channel per instance, named by this function, or none when it returns `None`.
    PerInstance(fn(&str) -> Option<InstanceKey>),
}

/// The key and prominence of an instance's channel.
#[derive(Debug, Clone, PartialEq, Eq)]
struct InstanceKey {
    key: String,
    prominence: Prominence,
}

/// An instance of a wildcard counter: its channel's key and its full, localized path.
struct NamedInstance {
    key: InstanceKey,
    path: String,
}

/// The counters read. Processor Information's `% Processor Performance` is left out:
/// `Actual Frequency` carries the same ratio, and each of them adds about 80 µs to every
/// collection.
const SPECS: &[Spec] = &[
    Spec {
        path: r"\Energy Meter(*)\Power",
        unit: Unit::Watts,
        scale: 0.001,
        naming: Naming::PerInstance(energy_key),
    },
    Spec {
        path: r"\Processor Information(_Total)\Actual Frequency",
        unit: Unit::Megahertz,
        scale: 1.0,
        naming: Naming::Fixed {
            key: "cpu.frequency",
            prominence: Prominence::Summary,
        },
    },
    Spec {
        path: r"\Processor Information(_Total)\% Processor Utility",
        unit: Unit::Percent,
        scale: 1.0,
        naming: Naming::Fixed {
            key: "cpu.utility",
            prominence: Prominence::Summary,
        },
    },
    Spec {
        path: r"\Processor Information(_Total)\% Performance Limit",
        unit: Unit::Percent,
        scale: 1.0,
        naming: Naming::Fixed {
            key: "cpu.performance_limit",
            prominence: Prominence::Detail,
        },
    },
    Spec {
        path: r"\Processor Information(_Total)\Performance Limit Flags",
        unit: Unit::Flags,
        scale: 1.0,
        naming: Naming::Fixed {
            key: "cpu.limit_flags",
            prominence: Prominence::Detail,
        },
    },
    Spec {
        path: r"\Processor Information(_Total)\% DPC Time",
        unit: Unit::Percent,
        scale: 1.0,
        naming: Naming::Fixed {
            key: "cpu.dpc_time",
            prominence: Prominence::Detail,
        },
    },
    Spec {
        path: r"\Processor Information(_Total)\% Interrupt Time",
        unit: Unit::Percent,
        scale: 1.0,
        naming: Naming::Fixed {
            key: "cpu.interrupt_time",
            prominence: Prominence::Detail,
        },
    },
    Spec {
        path: r"\Processor Information(*)\Actual Frequency",
        unit: Unit::Megahertz,
        scale: 1.0,
        naming: Naming::PerInstance(processor_key),
    },
    Spec {
        path: r"\PhysicalDisk(*)\Avg. Disk sec/Transfer",
        unit: Unit::Milliseconds,
        scale: 1000.0,
        naming: Naming::PerInstance(disk_latency_key),
    },
    Spec {
        path: r"\PhysicalDisk(*)\Current Disk Queue Length",
        unit: Unit::Count,
        scale: 1.0,
        naming: Naming::PerInstance(disk_queue_key),
    },
    Spec {
        path: r"\Memory\Committed Bytes",
        unit: Unit::Gibibytes,
        scale: 1.0 / GIB,
        naming: Naming::Fixed {
            key: "memory.committed",
            prominence: Prominence::Detail,
        },
    },
    Spec {
        path: r"\Memory\Commit Limit",
        unit: Unit::Gibibytes,
        scale: 1.0 / GIB,
        naming: Naming::Fixed {
            key: "memory.commit_limit",
            prominence: Prominence::Detail,
        },
    },
    Spec {
        path: r"\Memory\Available Bytes",
        unit: Unit::Gibibytes,
        scale: 1.0 / GIB,
        naming: Naming::Fixed {
            key: "memory.available",
            prominence: Prominence::Detail,
        },
    },
];

impl PdhSource {
    /// Opens a query of every counter this machine has, and a report of what it found.
    #[must_use]
    pub fn open() -> OpenedSource<Self> {
        let report = |state, detail| SourceReport {
            name: SOURCE.to_owned(),
            state,
            detail,
        };
        match Self::try_open() {
            Ok(source) if !source.channels.is_empty() => {
                let detail = if source.missing.is_empty() {
                    String::new()
                } else {
                    format!("missing {}", source.missing.join(", "))
                };
                let state = SourceState::Available {
                    channels: u16::try_from(source.channels.len()).unwrap_or(u16::MAX),
                };
                OpenedSource {
                    source: Some(source),
                    report: report(state, detail),
                }
            }
            Ok(_) => OpenedSource {
                source: None,
                report: report(
                    SourceState::Absent {
                        reason: "no performance counter this source reads exists here".to_owned(),
                    },
                    String::new(),
                ),
            },
            Err(error) => OpenedSource {
                source: None,
                report: report(
                    SourceState::Failed {
                        reason: error.to_string(),
                    },
                    String::new(),
                ),
            },
        }
    }

    #[expect(
        unsafe_code,
        reason = "the PDH query is opened and first collected by Win32 calls"
    )]
    fn try_open() -> Result<Self, WinError> {
        let mut query: PDH_HQUERY = ptr::null_mut();
        // SAFETY: A null data source means live data; `query` receives the new query.
        let status = unsafe { PdhOpenQueryW(ptr::null(), 0, &raw mut query) };
        if status != 0 {
            return Err(WinError::from_code("PdhOpenQueryW", status));
        }
        let mut source = Self {
            query: OpaqueHandle::new(query),
            counters: Vec::new(),
            channels: Vec::new(),
            missing: Vec::new(),
        };
        for spec in SPECS {
            match spec.naming {
                Naming::Fixed { key, prominence } => {
                    let Ok(counter) = add_english(query, spec.path) else {
                        source.missing.push(spec.path);
                        continue;
                    };
                    source.push(
                        counter,
                        spec,
                        Channel::new(key, spec.unit, SOURCE, prominence),
                    );
                }
                Naming::PerInstance(name) => {
                    let Ok(mut instances) = expand_english(query, spec.path, name) else {
                        source.missing.push(spec.path);
                        continue;
                    };
                    instances.sort_by(|left, right| {
                        (left.key.key.len(), &left.key.key)
                            .cmp(&(right.key.key.len(), &right.key.key))
                    });
                    for instance in instances {
                        let Ok(counter) = add_localized(query, &instance.path) else {
                            continue;
                        };
                        let channel = Channel::new(
                            &instance.key.key,
                            spec.unit,
                            SOURCE,
                            instance.key.prominence,
                        );
                        source.push(counter, spec, channel);
                    }
                }
            }
        }
        // SAFETY: The query is open. Rate counters need a first collection before their first
        // value.
        let status = unsafe { PdhCollectQueryData(query) };
        if status != 0 {
            return Err(WinError::from_code("PdhCollectQueryData", status));
        }
        Ok(source)
    }

    /// Adds `counter`, read by `spec`, as `channel`.
    fn push(&mut self, counter: PDH_HCOUNTER, spec: &Spec, channel: Channel) {
        self.counters.push(Counter {
            handle: OpaqueHandle::new(counter),
            scale: spec.scale,
            channel: self.channels.len(),
        });
        self.channels.push(channel);
    }
}

/// Adds the counter at the English `path` to `query`.
#[expect(unsafe_code, reason = "PdhAddEnglishCounterW is a Win32 call")]
fn add_english(query: PDH_HQUERY, path: &str) -> Result<PDH_HCOUNTER, WinError> {
    let path = wide::wide(path.as_ref());
    let mut counter: PDH_HCOUNTER = ptr::null_mut();
    // SAFETY: The query is open, the path is NUL-terminated, and `counter` receives the new
    // counter, which the query owns.
    let status = unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &raw mut counter) };
    if status != 0 {
        return Err(WinError::from_code("PdhAddEnglishCounterW", status));
    }
    Ok(counter)
}

/// Adds the counter at the localized `path` to `query`.
#[expect(unsafe_code, reason = "PdhAddCounterW is a Win32 call")]
fn add_localized(query: PDH_HQUERY, path: &str) -> Result<PDH_HCOUNTER, WinError> {
    let path = wide::wide(path.as_ref());
    let mut counter: PDH_HCOUNTER = ptr::null_mut();
    // SAFETY: As in `add_english`.
    let status = unsafe { PdhAddCounterW(query, path.as_ptr(), 0, &raw mut counter) };
    if status != 0 {
        return Err(WinError::from_code("PdhAddCounterW", status));
    }
    Ok(counter)
}

/// The instances of the English wildcard `path` that `name` gives a channel, each with its
/// localized path, found the way `PdhAddEnglishCounterW`'s documentation describes: the
/// counter is added in English to learn its localized path, which is then expanded.
#[expect(unsafe_code, reason = "PdhRemoveCounter is a Win32 call")]
fn expand_english(
    query: PDH_HQUERY,
    path: &str,
    name: fn(&str) -> Option<InstanceKey>,
) -> Result<Vec<NamedInstance>, WinError> {
    let counter = add_english(query, path)?;
    let pattern = full_path(counter);
    // SAFETY: The counter belongs to the open query and isn't used after this.
    unsafe { PdhRemoveCounter(counter) };
    let pattern = pattern?;
    Ok(expand(&pattern)?
        .into_iter()
        .filter_map(|path| {
            let key = name(instance_of(&pattern, &path)?)?;
            Some(NamedInstance { key, path })
        })
        .collect())
}

/// The localized full path of `counter`, wildcards kept.
#[expect(
    unsafe_code,
    reason = "PDH fills a buffer of a structure that points into it"
)]
fn full_path(counter: PDH_HCOUNTER) -> Result<String, WinError> {
    let mut size = 0;
    // SAFETY: A null buffer of size 0 asks for the size needed.
    let status = unsafe { PdhGetCounterInfoW(counter, false, &raw mut size, ptr::null_mut()) };
    if status != PDH_MORE_DATA {
        return Err(WinError::from_code("PdhGetCounterInfoW", status));
    }
    let words = usize::try_from(size)
        .unwrap_or(usize::MAX)
        .div_ceil(8)
        .max(size_of::<PDH_COUNTER_INFO_W>().div_ceil(8));
    let mut buffer = vec![0_u64; words];
    let mut size = u32::try_from(words * 8).unwrap_or(u32::MAX);
    // SAFETY: The buffer holds `size` bytes, aligned to 8 as the structure needs.
    let status = unsafe {
        PdhGetCounterInfoW(
            counter,
            false,
            &raw mut size,
            buffer.as_mut_ptr().cast::<PDH_COUNTER_INFO_W>(),
        )
    };
    if status != 0 {
        return Err(WinError::from_code("PdhGetCounterInfoW", status));
    }
    // SAFETY: PDH wrote the structure at the start of the buffer, which is long and aligned
    // enough for it.
    let info = unsafe { &*buffer.as_ptr().cast::<PDH_COUNTER_INFO_W>() };
    // SAFETY: The buffer is `len * 8` initialized bytes, which are `len * 4` valid `u16`s at a
    // stricter alignment than `u16` needs.
    let units = unsafe { slice::from_raw_parts(buffer.as_ptr().cast::<u16>(), buffer.len() * 4) };
    let start = info
        .szFullPath
        .addr()
        .checked_sub(buffer.as_ptr().addr())
        .map(|offset| offset / 2)
        .and_then(|start| units.get(start..))
        .ok_or_else(|| WinError::from_code("PdhGetCounterInfoW", PDH_MORE_DATA))?;
    Ok(wide::from_wide(start))
}

/// The paths the wildcard `pattern` matches, asking again once when an instance appeared
/// between sizing the list and filling it.
fn expand(pattern: &str) -> Result<Vec<String>, WinError> {
    match expand_once(pattern) {
        Err(error) if error.code() == PDH_MORE_DATA => expand_once(pattern),
        result => result,
    }
}

/// The paths the wildcard `pattern` matches: the list's size, then the list.
#[expect(unsafe_code, reason = "PdhExpandWildCardPathW is a Win32 call")]
fn expand_once(pattern: &str) -> Result<Vec<String>, WinError> {
    let pattern = wide::wide(pattern.as_ref());
    let mut len = 0;
    // SAFETY: The pattern is NUL-terminated; a null list of length 0 asks for the length.
    let status = unsafe {
        PdhExpandWildCardPathW(
            ptr::null(),
            pattern.as_ptr(),
            ptr::null_mut(),
            &raw mut len,
            0,
        )
    };
    if status != PDH_MORE_DATA {
        return Err(WinError::from_code("PdhExpandWildCardPathW", status));
    }
    let mut list = vec![0_u16; usize::try_from(len).unwrap_or(0) + 2];
    let mut len = u32::try_from(list.len()).unwrap_or(u32::MAX);
    // SAFETY: The list holds `len` units for the call to fill.
    let status = unsafe {
        PdhExpandWildCardPathW(
            ptr::null(),
            pattern.as_ptr(),
            list.as_mut_ptr(),
            &raw mut len,
            0,
        )
    };
    if status != 0 {
        return Err(WinError::from_code("PdhExpandWildCardPathW", status));
    }
    Ok(list
        .split(|&unit| unit == 0)
        .take_while(|path| !path.is_empty())
        .map(String::from_utf16_lossy)
        .collect())
}

/// The instance name in `path`, which the wildcard `pattern` matched at its `(*)`. Either may
/// start with a computer name, as expanded paths do.
fn instance_of<'path>(pattern: &str, path: &'path str) -> Option<&'path str> {
    let (prefix, suffix) = local_part(pattern).split_once("(*)")?;
    local_part(path)
        .strip_prefix(prefix)?
        .strip_prefix('(')?
        .strip_suffix(suffix)?
        .strip_suffix(')')
}

/// `path` without its leading `\\computer`, if it has one.
fn local_part(path: &str) -> &str {
    path.strip_prefix(r"\\")
        .and_then(|rest| rest.find('\\').map(|start| &rest[start..]))
        .unwrap_or(path)
}

/// The value in `value`, or `None` when its status says it has none.
#[expect(unsafe_code, reason = "the value is a C union")]
fn value_of(value: &PDH_FMT_COUNTERVALUE) -> Option<f64> {
    if value.CStatus != PDH_CSTATUS_VALID_DATA && value.CStatus != PDH_CSTATUS_NEW_DATA {
        return None;
    }
    // SAFETY: PDH_FMT_DOUBLE was asked for, so the union holds `doubleValue`.
    let number = unsafe { value.Anonymous.doubleValue };
    number.is_finite().then_some(number)
}

impl Source for PdhSource {
    fn name(&self) -> &'static str {
        SOURCE
    }

    fn cadence(&self) -> SourceCadence {
        SourceCadence::Fast
    }

    fn channels(&self) -> &[Channel] {
        &self.channels
    }

    #[expect(unsafe_code, reason = "PDH is read by Win32 calls")]
    fn sample(&mut self, values: &mut [Option<f64>]) -> Result<(), SourceError> {
        // SAFETY: The query is open for the life of `self`.
        let status = unsafe { PdhCollectQueryData(self.query.get()) };
        if status != 0 {
            return Err(SourceError::new(
                WinError::from_code("PdhCollectQueryData", status).to_string(),
            ));
        }
        for counter in &self.counters {
            let mut value = PDH_FMT_COUNTERVALUE::default();
            // SAFETY: The counter belongs to the open query and `value` is the structure the
            // call fills.
            let status = unsafe {
                PdhGetFormattedCounterValue(
                    counter.handle.get(),
                    FORMAT,
                    ptr::null_mut(),
                    &raw mut value,
                )
            };
            if status == 0
                && let Some(slot) = values.get_mut(counter.channel)
            {
                *slot = value_of(&value).map(|number| number * counter.scale);
            }
        }
        Ok(())
    }
}

impl Drop for PdhSource {
    #[expect(unsafe_code, reason = "PdhCloseQuery is a Win32 call")]
    fn drop(&mut self) {
        // SAFETY: The query is open and nothing uses it after this; closing it closes its
        // counters too.
        unsafe { PdhCloseQuery(self.query.get()) };
    }
}

/// The channel of an Energy Meter instance: the RAPL domains of package 0 by name, others by
/// their instance name.
fn energy_key(instance: &str) -> Option<InstanceKey> {
    let (key, prominence) = match instance {
        "_Total" => return None,
        "RAPL_Package0_PKG" => ("cpu.package.power".to_owned(), Prominence::Summary),
        "RAPL_Package0_PP0" => ("cpu.cores.power".to_owned(), Prominence::Detail),
        "RAPL_Package0_PP1" => ("cpu.graphics.power".to_owned(), Prominence::Detail),
        "RAPL_Package0_DRAM" => ("dram.power".to_owned(), Prominence::Detail),
        other => (
            format!("energy.{}.power", sanitized(other)),
            Prominence::Detail,
        ),
    };
    Some(InstanceKey { key, prominence })
}

/// The channel of a logical processor's frequency, such as `cpu.5.frequency` for `0,5`, or
/// `cpu.1-5.frequency` in processor group 1.
fn processor_key(instance: &str) -> Option<InstanceKey> {
    let (group, number) = instance.split_once(',')?;
    if !group.bytes().all(|byte| byte.is_ascii_digit())
        || number.is_empty()
        || !number.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let key = if group == "0" {
        format!("cpu.{number}.frequency")
    } else {
        format!("cpu.{group}-{number}.frequency")
    };
    Some(InstanceKey {
        key,
        prominence: Prominence::Detail,
    })
}

fn disk_latency_key(instance: &str) -> Option<InstanceKey> {
    disk_key(instance, "latency")
}

fn disk_queue_key(instance: &str) -> Option<InstanceKey> {
    disk_key(instance, "queue")
}

/// The channel of a physical disk by its number, such as `disk.0.latency` for `0 C:`.
fn disk_key(instance: &str, metric: &str) -> Option<InstanceKey> {
    let number = instance.split(' ').next()?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(InstanceKey {
        key: format!("disk.{number}.{metric}"),
        prominence: Prominence::Detail,
    })
}

/// `name` in lowercase ASCII letters, digits and underscores.
fn sanitized(name: &str) -> String {
    name.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use blackbox_core::Prominence;

    use super::InstanceKey;

    fn key(text: &str, prominence: Prominence) -> InstanceKey {
        InstanceKey {
            key: text.to_owned(),
            prominence,
        }
    }

    #[test]
    fn energy_meter_instances_name_the_rapl_domains() {
        assert_eq!(
            super::energy_key("RAPL_Package0_PKG"),
            Some(key("cpu.package.power", Prominence::Summary)),
            "package"
        );
        assert_eq!(
            super::energy_key("RAPL_Package0_DRAM"),
            Some(key("dram.power", Prominence::Detail)),
            "DRAM"
        );
        assert_eq!(
            super::energy_key("RAPL_Package1_PKG"),
            Some(key("energy.rapl_package1_pkg.power", Prominence::Detail)),
            "a second package"
        );
        assert_eq!(
            super::energy_key("_Total"),
            None,
            "the total repeats the domains"
        );
    }

    #[test]
    fn processor_instances_skip_totals() {
        assert_eq!(
            super::processor_key("0,13"),
            Some(key("cpu.13.frequency", Prominence::Detail)),
            "group 0"
        );
        assert_eq!(
            super::processor_key("1,2"),
            Some(key("cpu.1-2.frequency", Prominence::Detail)),
            "group 1"
        );
        assert_eq!(super::processor_key("0,_Total"), None, "the group total");
        assert_eq!(super::processor_key("_Total"), None, "the total");
    }

    #[test]
    fn disks_are_named_by_number() {
        assert_eq!(
            super::disk_latency_key("2 D:"),
            Some(key("disk.2.latency", Prominence::Detail)),
            "a disk with a letter"
        );
        assert_eq!(
            super::disk_queue_key("3"),
            Some(key("disk.3.queue", Prominence::Detail)),
            "a disk without a letter"
        );
        assert_eq!(super::disk_queue_key("_Total"), None, "the total");
    }

    #[test]
    fn instances_are_read_where_the_wildcard_matched() {
        let pattern = r"\Processor Information(*)\Actual Frequency";
        assert_eq!(
            super::instance_of(
                pattern,
                r"\\HOST\Processor Information(0,5)\Actual Frequency"
            ),
            Some("0,5"),
            "an expanded path names the computer"
        );
        assert_eq!(
            super::instance_of(
                r"\\HOST\Processor Information(*)\Actual Frequency",
                r"\\HOST\Processor Information(0,5)\Actual Frequency"
            ),
            Some("0,5"),
            "both name it"
        );
        assert_eq!(
            super::instance_of(
                r"\PhysicalDisk(*)\Avg. Disk sec/Transfer",
                r"\PhysicalDisk(0 C: (boot))\Avg. Disk sec/Transfer"
            ),
            Some("0 C: (boot)"),
            "parentheses inside the instance"
        );
        assert_eq!(
            super::instance_of(pattern, r"\\HOST\Memory\Committed Bytes"),
            None,
            "another counter"
        );
    }
}
