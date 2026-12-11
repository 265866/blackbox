use std::ffi::c_void;
use std::ptr;

use blackbox_core::{
    Channel, Prominence, Source, SourceCadence, SourceError, SourceReport, SourceState, Unit,
};
use windows_sys::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTERINFO, D3DKMT_CLOSEADAPTER, D3DKMT_DRIVER_DESCRIPTION,
    D3DKMT_ENUMADAPTERS2, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter, D3DKMTEnumAdapters2,
    D3DKMTQueryAdapterInfo, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_DRIVER_DESCRIPTION,
    KMTQUERYADAPTERINFOTYPE,
};
use windows_sys::Win32::Foundation::STATUS_BUFFER_TOO_SMALL;

use crate::opened_source::OpenedSource;
use crate::wide;
use crate::win_error::WinError;

const SOURCE: &str = "d3dkmt";

/// Every GPU through the Windows display kernel's performance data, the vendor-neutral source
/// Task Manager reads: temperature, power as a share of the limit, fan speed and memory clock.
/// It needs no vendor library and no elevation.
#[derive(Debug)]
pub struct D3dkmtSource {
    adapters: Vec<u32>,
    channels: Vec<Channel>,
}

impl D3dkmtSource {
    /// Finds the adapters that report performance data. `prominence` sets whether their
    /// temperatures are among the summary channels, which suits a machine without NVML.
    #[must_use]
    pub fn open(prominence: Prominence) -> OpenedSource<Self> {
        let infos = match enumerate() {
            Ok(infos) => infos,
            Err(error) => {
                return OpenedSource {
                    source: None,
                    report: report(
                        SourceState::Failed {
                            reason: error.to_string(),
                        },
                        String::new(),
                    ),
                };
            }
        };
        let mut adapters = Vec::new();
        let mut channels = Vec::new();
        let mut names = Vec::new();
        for info in infos {
            if query_perf(info.hAdapter).is_none() {
                close(info.hAdapter);
                continue;
            }
            let index = adapters.len();
            names.push(format!("adapter{index}: {}", description(info.hAdapter)));
            let channel = |name: &str, unit, prominence| {
                Channel::new(&format!("adapter{index}.{name}"), unit, SOURCE, prominence)
            };
            channels.extend([
                channel("temperature", Unit::Celsius, prominence),
                channel("power", Unit::Percent, Prominence::Detail),
                channel("fan", Unit::Rpm, Prominence::Detail),
                channel("memory_clock", Unit::Megahertz, Prominence::Detail),
            ]);
            adapters.push(info.hAdapter);
        }
        if adapters.is_empty() {
            return OpenedSource {
                source: None,
                report: report(
                    SourceState::Absent {
                        reason: "no adapter reports performance data".to_owned(),
                    },
                    String::new(),
                ),
            };
        }
        let state = SourceState::Available {
            channels: u16::try_from(channels.len()).unwrap_or(u16::MAX),
        };
        OpenedSource {
            source: Some(Self { adapters, channels }),
            report: report(state, names.join("; ")),
        }
    }
}

impl Source for D3dkmtSource {
    fn name(&self) -> &'static str {
        SOURCE
    }

    fn cadence(&self) -> SourceCadence {
        SourceCadence::Fast
    }

    fn channels(&self) -> &[Channel] {
        &self.channels
    }

    fn sample(&mut self, values: &mut [Option<f64>]) -> Result<(), SourceError> {
        let mut any = false;
        for (&adapter, slots) in self.adapters.iter().zip(values.chunks_mut(4)) {
            let Some(perf) = query_perf(adapter) else {
                continue;
            };
            any = true;
            let readings = [
                f64::from(perf.Temperature) / 10.0,
                f64::from(perf.Power) / 10.0,
                f64::from(perf.FanRPM),
                megahertz(perf.MemoryFrequency),
            ];
            for (slot, value) in slots.iter_mut().zip(readings) {
                *slot = Some(value);
            }
        }
        if any {
            Ok(())
        } else {
            Err(SourceError::new(
                "no adapter answered KMTQAITYPE_ADAPTERPERFDATA".to_owned(),
            ))
        }
    }
}

impl Drop for D3dkmtSource {
    fn drop(&mut self) {
        for &adapter in &self.adapters {
            close(adapter);
        }
    }
}

fn report(state: SourceState, detail: String) -> SourceReport {
    SourceReport {
        name: SOURCE.to_owned(),
        state,
        detail,
    }
}

/// `hertz` in megahertz.
#[expect(
    clippy::cast_precision_loss,
    reason = "memory clocks in hertz stay far below 2^53, where a float is exact"
)]
fn megahertz(hertz: u64) -> f64 {
    hertz as f64 / 1_000_000.0
}

/// Every adapter, each opened by the call, asking again once when an adapter appeared between
/// counting them and listing them.
fn enumerate() -> Result<Vec<D3DKMT_ADAPTERINFO>, WinError> {
    match enumerate_once() {
        Err(error) if error.code() == STATUS_BUFFER_TOO_SMALL.cast_unsigned() => enumerate_once(),
        result => result,
    }
}

/// Every adapter, each opened by the call: the count, then the list.
#[expect(unsafe_code, reason = "D3DKMTEnumAdapters2 is a kernel-thunk call")]
fn enumerate_once() -> Result<Vec<D3DKMT_ADAPTERINFO>, WinError> {
    let mut request = D3DKMT_ENUMADAPTERS2 {
        NumAdapters: 0,
        pAdapters: ptr::null_mut(),
    };
    // SAFETY: A null array asks for the number of adapters.
    let status = unsafe { D3DKMTEnumAdapters2(&raw mut request) };
    if status != 0 {
        return Err(WinError::from_code(
            "D3DKMTEnumAdapters2",
            status.cast_unsigned(),
        ));
    }
    let count = usize::try_from(request.NumAdapters).unwrap_or(0);
    let mut infos = vec![D3DKMT_ADAPTERINFO::default(); count];
    request.pAdapters = infos.as_mut_ptr();
    // SAFETY: The array holds `NumAdapters` entries for the call to fill.
    let status = unsafe { D3DKMTEnumAdapters2(&raw mut request) };
    if status != 0 {
        return Err(WinError::from_code(
            "D3DKMTEnumAdapters2",
            status.cast_unsigned(),
        ));
    }
    infos.truncate(usize::try_from(request.NumAdapters).unwrap_or(0));
    Ok(infos)
}

/// The adapter's performance data, or `None` when it has none, as a software adapter.
#[expect(unsafe_code, reason = "D3DKMTQueryAdapterInfo is a kernel-thunk call")]
fn query_perf(adapter: u32) -> Option<D3DKMT_ADAPTER_PERFDATA> {
    let mut perf = D3DKMT_ADAPTER_PERFDATA::default();
    let mut request = request(
        adapter,
        KMTQAITYPE_ADAPTERPERFDATA,
        ptr::from_mut(&mut perf).cast(),
        size_of::<D3DKMT_ADAPTER_PERFDATA>(),
    );
    // SAFETY: The adapter handle is open and the request points at a
    // D3DKMT_ADAPTER_PERFDATA of its size, the output KMTQAITYPE_ADAPTERPERFDATA writes.
    (unsafe { D3DKMTQueryAdapterInfo(&raw mut request) } == 0).then_some(perf)
}

/// The adapter's driver description, such as its product name.
#[expect(unsafe_code, reason = "D3DKMTQueryAdapterInfo is a kernel-thunk call")]
fn description(adapter: u32) -> String {
    let mut text = D3DKMT_DRIVER_DESCRIPTION {
        DriverDescription: [0; 4096],
    };
    let mut request = request(
        adapter,
        KMTQAITYPE_DRIVER_DESCRIPTION,
        ptr::from_mut(&mut text).cast(),
        size_of::<D3DKMT_DRIVER_DESCRIPTION>(),
    );
    // SAFETY: The adapter handle is open and the request points at a
    // D3DKMT_DRIVER_DESCRIPTION of its size, the output KMTQAITYPE_DRIVER_DESCRIPTION writes.
    if unsafe { D3DKMTQueryAdapterInfo(&raw mut request) } == 0 {
        wide::from_wide(&text.DriverDescription)
    } else {
        "unknown".to_owned()
    }
}

/// A request for the adapter information of `kind` into `size` bytes at `output`.
fn request(
    adapter: u32,
    kind: KMTQUERYADAPTERINFOTYPE,
    output: *mut c_void,
    size: usize,
) -> D3DKMT_QUERYADAPTERINFO {
    D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: kind,
        pPrivateDriverData: output,
        PrivateDriverDataSize: u32::try_from(size).unwrap_or(0),
    }
}

/// Closes an adapter handle the enumeration opened.
#[expect(unsafe_code, reason = "D3DKMTCloseAdapter is a kernel-thunk call")]
fn close(adapter: u32) {
    let request = D3DKMT_CLOSEADAPTER { hAdapter: adapter };
    // SAFETY: The handle came from the enumeration and is closed once.
    unsafe { D3DKMTCloseAdapter(&raw const request) };
}
