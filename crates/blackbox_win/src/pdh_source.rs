use std::num::NonZeroU32;
use std::{mem, ptr, slice};

use blackbox_core::{
    Channel, Prominence, Source, SourceCadence, SourceError, SourceReport, SourceState, Unit,
};
use windows_sys::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT, PDH_FMT_COUNTERVALUE,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PDH_RAW_COUNTER_ITEM_W, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
    PdhGetFormattedCounterArrayW, PdhGetFormattedCounterValue, PdhGetRawCounterArrayW,
    PdhOpenQueryW,
};

use crate::opaque_handle::OpaqueHandle;
use crate::opened_source::OpenedSource;
use crate::wide;
use crate::win_error::WinError;

/// `PDH_FMT_NOCAP100` from `pdh.h`: don't cap percentages at 100, since processor performance
/// passes 100 while the CPU boosts.
const PDH_FMT_NOCAP100: PDH_FMT = 0x8000;

const FORMAT: PDH_FMT = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// The Windows performance counters: CPU power from the Energy Meter (RAPL), CPU frequency,
/// utility and limit flags from Processor Information, and disk latency and queue depth every
/// 100 ms, and memory commit every second. They need neither a driver nor elevation, and use
/// English counter names, so they work on every display language.
#[derive(Debug)]
pub struct PdhSource {
    lane: PdhLane,
    query: OpaqueHandle,
    counters: Vec<Counter>,
    channels: Vec<Channel>,
    buffer: Vec<u64>,
    missing: Vec<&'static str>,
}

/// One counter path added to the query.
#[derive(Debug)]
struct Counter {
    handle: OpaqueHandle,
    scale: f64,
    target: Target,
}

/// Where a counter's values go.
#[derive(Debug)]
enum Target {
    /// A single instance, into this channel.
    One(usize),
    /// Each instance, by its name in UTF-16, into its channel.
    Instances(Vec<InstanceChannel>),
}

#[derive(Debug)]
struct InstanceChannel {
    name: Vec<u16>,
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

/// Which counters a [`PdhSource`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdhLane {
    /// CPU power, frequency, utility and limits, and disk latency and queue, every 100 ms.
    Fast,
    /// Memory commit, every second.
    Slow,
}

impl PdhLane {
    fn name(self) -> &'static str {
        match self {
            Self::Fast => "pdh",
            Self::Slow => "pdh-slow",
        }
    }

    fn specs(self) -> &'static [Spec] {
        match self {
            Self::Fast => FAST_SPECS,
            Self::Slow => SLOW_SPECS,
        }
    }
}

/// The counters the fast lane reads. Processor Information's `% Processor Performance` is left
/// out: `Actual Frequency` carries the same ratio, and each of them adds about 80 µs to every
/// collection.
const FAST_SPECS: &[Spec] = &[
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
];

/// The counters the slow lane reads.
const SLOW_SPECS: &[Spec] = &[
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
    pub fn open(lane: PdhLane) -> OpenedSource<Self> {
        match Self::try_open(lane) {
            Ok(source) if !source.channels.is_empty() => {
                let detail = if source.missing.is_empty() {
                    String::new()
                } else {
                    format!("missing {}", source.missing.join(", "))
                };
                let report = SourceReport {
                    name: lane.name().to_owned(),
                    state: SourceState::Available {
                        channels: u16::try_from(source.channels.len()).unwrap_or(u16::MAX),
                    },
                    detail,
                };
                OpenedSource {
                    source: Some(source),
                    report,
                }
            }
            Ok(_) => OpenedSource {
                source: None,
                report: report(
                    lane,
                    SourceState::Absent {
                        reason: "no performance counter this source reads exists here".to_owned(),
                    },
                ),
            },
            Err(error) => OpenedSource {
                source: None,
                report: report(
                    lane,
                    SourceState::Failed {
                        reason: error.to_string(),
                    },
                ),
            },
        }
    }

    #[expect(unsafe_code, reason = "the PDH query is built by Win32 calls")]
    fn try_open(lane: PdhLane) -> Result<Self, WinError> {
        let mut query: PDH_HQUERY = ptr::null_mut();
        // SAFETY: A null data source means live data; `query` receives the new query.
        let status = unsafe { PdhOpenQueryW(ptr::null(), 0, &raw mut query) };
        if status != 0 {
            return Err(WinError::from_code("PdhOpenQueryW", status));
        }
        let mut source = Self {
            lane,
            query: OpaqueHandle::new(query),
            counters: Vec::new(),
            channels: Vec::new(),
            buffer: Vec::new(),
            missing: Vec::new(),
        };
        let mut added = Vec::new();
        for spec in lane.specs() {
            let path = wide::wide(spec.path.as_ref());
            let mut counter: PDH_HCOUNTER = ptr::null_mut();
            let query = source.query.get();
            let status =
                // SAFETY: The query is open, the path is NUL-terminated, and `counter` receives
                // the new counter, which the query owns.
                unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &raw mut counter) };
            if status == 0 {
                added.push(AddedCounter { spec, counter });
            } else {
                source.missing.push(spec.path);
            }
        }
        // SAFETY: The query is open. The first collection lists the instances, and rate
        // counters need it before their first value.
        let status = unsafe { PdhCollectQueryData(source.query.get()) };
        if status != 0 {
            return Err(WinError::from_code("PdhCollectQueryData", status));
        }
        for AddedCounter { spec, counter } in added {
            let target = match spec.naming {
                Naming::Fixed { key, prominence } => {
                    source
                        .channels
                        .push(Channel::new(key, spec.unit, lane.name(), prominence));
                    Target::One(source.channels.len() - 1)
                }
                Naming::PerInstance(name) => {
                    let mut instances = Vec::new();
                    let mut keys = Vec::new();
                    for instance in source.instance_names(counter)? {
                        let text = String::from_utf16_lossy(&instance);
                        if let Some(key) = name(&text) {
                            keys.push(NamedInstance {
                                name: instance,
                                key,
                            });
                        }
                    }
                    keys.sort_by(|left, right| {
                        (left.key.key.len(), &left.key.key)
                            .cmp(&(right.key.key.len(), &right.key.key))
                    });
                    for NamedInstance { name, key } in keys {
                        source.channels.push(Channel::new(
                            &key.key,
                            spec.unit,
                            lane.name(),
                            key.prominence,
                        ));
                        instances.push(InstanceChannel {
                            name,
                            channel: source.channels.len() - 1,
                        });
                    }
                    Target::Instances(instances)
                }
            };
            source.counters.push(Counter {
                handle: OpaqueHandle::new(counter),
                scale: spec.scale,
                target,
            });
        }
        Ok(source)
    }

    /// The instance names of `counter`'s last collection. They come from the raw values, which
    /// a rate counter has after one collection, while its formatted values need two.
    #[expect(unsafe_code, reason = "PDH fills a buffer of items that point into it")]
    fn instance_names(&mut self, counter: PDH_HCOUNTER) -> Result<Vec<Vec<u16>>, WinError> {
        let mut size = 0;
        let mut count = 0;
        // SAFETY: A null buffer of size 0 asks for the size needed.
        let status = unsafe {
            PdhGetRawCounterArrayW(counter, &raw mut size, &raw mut count, ptr::null_mut())
        };
        if status != PDH_MORE_DATA {
            return if status == 0 {
                Ok(Vec::new())
            } else {
                Err(WinError::from_code("PdhGetRawCounterArrayW", status))
            };
        }
        let words = usize::try_from(size).unwrap_or(usize::MAX).div_ceil(8);
        self.buffer.clear();
        self.buffer.resize(words, 0);
        // SAFETY: The buffer holds at least `size` bytes, aligned to 8 as the items need.
        let status = unsafe {
            PdhGetRawCounterArrayW(
                counter,
                &raw mut size,
                &raw mut count,
                self.buffer.as_mut_ptr().cast::<PDH_RAW_COUNTER_ITEM_W>(),
            )
        };
        if status != 0 {
            return Err(WinError::from_code("PdhGetRawCounterArrayW", status));
        }
        let count = usize::try_from(count).unwrap_or(0);
        if count.saturating_mul(size_of::<PDH_RAW_COUNTER_ITEM_W>()) > self.buffer.len() * 8 {
            return Ok(Vec::new());
        }
        // SAFETY: PDH wrote `count` items at the start of the buffer, which is long and
        // aligned enough for them, and they live as long as the borrow of the buffer.
        let items = unsafe {
            slice::from_raw_parts(self.buffer.as_ptr().cast::<PDH_RAW_COUNTER_ITEM_W>(), count)
        };
        let units = buffer_units(&self.buffer);
        let base = self.buffer.as_ptr().addr();
        Ok(items
            .iter()
            .filter_map(|item| name_at(units, base, item.szName).map(<[u16]>::to_vec))
            .collect())
    }

    /// Calls `each` with the name and value of every instance of `counter`'s last collection.
    #[expect(unsafe_code, reason = "PDH fills a buffer of items that point into it")]
    fn for_each_instance(
        &mut self,
        counter: PDH_HCOUNTER,
        mut each: impl FnMut(&[u16], Option<f64>),
    ) -> Result<(), WinError> {
        let mut count = 0;
        let mut status = PDH_MORE_DATA;
        for _ in 0..3 {
            let mut size = u32::try_from(self.buffer.len() * 8).unwrap_or(u32::MAX);
            let items = if self.buffer.is_empty() {
                ptr::null_mut()
            } else {
                self.buffer
                    .as_mut_ptr()
                    .cast::<PDH_FMT_COUNTERVALUE_ITEM_W>()
            };
            // SAFETY: `size` is the buffer's length in bytes, or 0 with a null buffer, which
            // asks for the size needed; the buffer is aligned to 8 as the items need.
            status = unsafe {
                PdhGetFormattedCounterArrayW(counter, FORMAT, &raw mut size, &raw mut count, items)
            };
            if status != PDH_MORE_DATA {
                break;
            }
            let words = usize::try_from(size).unwrap_or(usize::MAX).div_ceil(8);
            self.buffer.resize(words.max(self.buffer.len() + 1), 0);
        }
        if status != 0 {
            return Err(WinError::from_code("PdhGetFormattedCounterArrayW", status));
        }
        let count = usize::try_from(count).unwrap_or(0);
        let item_bytes = count.saturating_mul(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
        if item_bytes > self.buffer.len() * 8 {
            return Ok(());
        }
        // SAFETY: PDH wrote `count` items at the start of the buffer, which is long and
        // aligned enough for them, and they live as long as the borrow of the buffer.
        let items = unsafe {
            slice::from_raw_parts(
                self.buffer.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                count,
            )
        };
        let units = buffer_units(&self.buffer);
        let base = self.buffer.as_ptr().addr();
        for item in items {
            if let Some(name) = name_at(units, base, item.szName) {
                each(name, value_of(&item.FmtValue));
            }
        }
        Ok(())
    }
}

/// The item buffer as UTF-16 units, where the instance names sit after the items.
#[expect(
    unsafe_code,
    reason = "PDH's item buffer holds both structures and strings"
)]
fn buffer_units(buffer: &[u64]) -> &[u16] {
    // SAFETY: The buffer is `len * 8` initialized bytes, which are `len * 4` valid `u16`s at
    // a stricter alignment than `u16` needs, borrowed as long as `buffer`.
    unsafe { slice::from_raw_parts(buffer.as_ptr().cast::<u16>(), buffer.len() * 4) }
}

/// The NUL-terminated name `pointer` points at inside the buffer whose units are `units` and
/// whose address is `base`, or `None` when it points elsewhere.
fn name_at(units: &[u16], base: usize, pointer: *mut u16) -> Option<&[u16]> {
    let start = pointer.addr().checked_sub(base)? / 2;
    let rest = units.get(start..)?;
    let end = rest.iter().position(|&unit| unit == 0)?;
    Some(&rest[..end])
}

/// A counter added to the query, before its channels are known.
struct AddedCounter {
    spec: &'static Spec,
    counter: PDH_HCOUNTER,
}

/// An instance and its channel's key.
struct NamedInstance {
    name: Vec<u16>,
    key: InstanceKey,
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

fn report(lane: PdhLane, state: SourceState) -> SourceReport {
    SourceReport {
        name: lane.name().to_owned(),
        state,
        detail: String::new(),
    }
}

impl Source for PdhSource {
    fn name(&self) -> &'static str {
        self.lane.name()
    }

    fn cadence(&self) -> SourceCadence {
        match self.lane {
            PdhLane::Fast => SourceCadence::Fast,
            PdhLane::Slow => SourceCadence::Slow {
                every: NonZeroU32::MIN,
            },
        }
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
        let counters = mem::take(&mut self.counters);
        for counter in &counters {
            match &counter.target {
                Target::One(channel) => {
                    let mut value = PDH_FMT_COUNTERVALUE::default();
                    // SAFETY: The counter belongs to the open query and `value` is the
                    // structure the call fills.
                    let status = unsafe {
                        PdhGetFormattedCounterValue(
                            counter.handle.get(),
                            FORMAT,
                            ptr::null_mut(),
                            &raw mut value,
                        )
                    };
                    if status == 0
                        && let Some(slot) = values.get_mut(*channel)
                    {
                        *slot = value_of(&value).map(|number| number * counter.scale);
                    }
                }
                Target::Instances(instances) => {
                    let result = self.for_each_instance(counter.handle.get(), |name, value| {
                        if let Some(instance) =
                            instances.iter().find(|instance| instance.name == name)
                            && let Some(slot) = values.get_mut(instance.channel)
                        {
                            *slot = value.map(|number| number * counter.scale);
                        }
                    });
                    if let Err(error) = result {
                        tracing::debug!(%error, "a PDH counter array failed");
                    }
                }
            }
        }
        self.counters = counters;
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
}
