use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::time::Instant;

use blackbox_core::{
    ADL_PM_LOG_SENSORS, AdlAdapter, AdlPmLog, AdlSensor, Channel, GpuMetric, GpuReadings, ReadCost,
    Source, SourceCadence, SourceError, SourceReport, SourceState,
};
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapAlloc};

use crate::library::Library;
use crate::narrow;
use crate::opaque_handle::OpaqueHandle;
use crate::opened_source::OpenedSource;

const SOURCE: &str = "adl";

/// `ADL_MAX_PATH`, the length of every string in `AdapterInfo`.
const MAX_PATH: usize = 256;

/// `ADL_OK`.
const OK: i32 = 0;

/// `ADL_CONTEXT_HANDLE`, an opaque pointer valid until `ADL2_Main_Control_Destroy`.
type Context = *mut c_void;

/// `ADL_MAIN_MALLOC_CALLBACK`, which `adl_sdk.h` declares `__stdcall`.
type AllocFn = unsafe extern "system" fn(i32) -> *mut c_void;
type CreateFn = unsafe extern "C" fn(AllocFn, i32, *mut Context) -> i32;
type DestroyFn = unsafe extern "C" fn(Context) -> i32;
type CountFn = unsafe extern "C" fn(Context, *mut i32) -> i32;
type InfoFn = unsafe extern "C" fn(Context, *mut AdapterInfo, i32) -> i32;
type PmLogFn = unsafe extern "C" fn(Context, i32, *mut PmLogOutput) -> i32;
type MemoryFn = unsafe extern "C" fn(Context, i32, *mut i32) -> i32;

/// `AdapterInfo` from `adl_structures.h`, with the members it has on Windows. `device_id` is
/// the header's unique device ID string, the second member.
#[repr(C)]
struct AdapterInfo {
    size: i32,
    adapter_index: i32,
    device_id: [c_char; MAX_PATH],
    bus_number: i32,
    device_number: i32,
    function_number: i32,
    vendor_id: i32,
    adapter_name: [c_char; MAX_PATH],
    display_name: [c_char; MAX_PATH],
    present: i32,
    exist: i32,
    driver_path: [c_char; MAX_PATH],
    driver_path_ext: [c_char; MAX_PATH],
    pnp_string: [c_char; MAX_PATH],
    os_display_index: i32,
}

const _: () = assert!(size_of::<AdapterInfo>() == 1572, "AdapterInfo's C size");
const _: () = assert!(
    std::mem::offset_of!(AdapterInfo, bus_number) == 264,
    "iBusNumber follows the 256-byte device ID"
);
const _: () = assert!(
    std::mem::offset_of!(AdapterInfo, adapter_name) == 280,
    "strAdapterName follows iVendorID"
);
const _: () = assert!(
    std::mem::offset_of!(AdapterInfo, os_display_index) == 1568,
    "iOSDisplayIndex is last"
);

/// `ADLPMLogDataOutput` from `adl_structures.h`.
#[repr(C)]
struct PmLogOutput {
    size: i32,
    sensors: [AdlSensor; ADL_PM_LOG_SENSORS],
}

const _: () = assert!(
    size_of::<PmLogOutput>() == 2052,
    "ADLPMLogDataOutput's C size"
);
const _: () = assert!(
    std::mem::offset_of!(PmLogOutput, sensors) == 4,
    "the sensors follow the size"
);

impl PmLogOutput {
    fn zeroed() -> Self {
        Self {
            size: 0,
            sensors: [AdlSensor::default(); ADL_PM_LOG_SENSORS],
        }
    }
}

/// AMD GPUs through the AMD Display Library, `atiadlxx.dll`, which every AMD graphics driver
/// installs in System32. `ADL2_New_QueryPMLogData_Get` gives the Overdrive 8 sensors of the
/// Radeon VII, RX 5000 series and later: temperatures (edge, hotspot, memory), power, clocks,
/// fan and activity. `ADL2_Adapter_DedicatedVRAMUsage_Get` gives the video memory in use. A
/// machine without an AMD driver has no `atiadlxx.dll`, which makes the source absent.
///
/// Each GPU is numbered by its place on the PCI bus, as `amdgpu0`, `amdgpu1`, so it keeps its
/// channels across boots. The source is read every 100 ms when a read costs at most a
/// millisecond, timed when it opens, and every second otherwise.
#[derive(Debug)]
pub struct AdlSource {
    adl: Adl,
    gpus: Vec<Gpu>,
    channels: Vec<Channel>,
    cadence: SourceCadence,
}

#[derive(Debug)]
struct Gpu {
    index: i32,
    metrics: Vec<GpuMetric>,
}

impl AdlSource {
    /// Loads ADL and finds the metrics each AMD GPU answers.
    #[must_use]
    pub fn open() -> OpenedSource<Self> {
        let adl = match Adl::load() {
            Ok(adl) => adl,
            Err(Unavailable::Absent(reason)) => {
                return opened(None, SourceState::Absent { reason }, String::new());
            }
            Err(Unavailable::Failed(reason)) => {
                return opened(None, SourceState::Failed { reason }, String::new());
            }
        };
        let mut gpus = Vec::new();
        let mut channels = Vec::new();
        let mut names = Vec::new();
        for (number, found) in AdlAdapter::distinct_gpus(&adl.adapters())
            .into_iter()
            .enumerate()
        {
            let label = format!("amdgpu{number}");
            names.push(format!("{label}: {} at {}", found.name, found.location));
            let readings = adl.read(found.index, &GpuMetric::ALL);
            let metrics: Vec<GpuMetric> = GpuMetric::ALL
                .into_iter()
                .filter(|&metric| readings.get(metric).is_some())
                .collect();
            for &metric in &metrics {
                channels.push(metric.channel(&label, SOURCE));
            }
            if !metrics.is_empty() {
                gpus.push(Gpu {
                    index: found.index,
                    metrics,
                });
            }
        }
        if channels.is_empty() {
            let reason = if names.is_empty() {
                "ADL lists no AMD GPU"
            } else {
                "no AMD GPU answers ADL's performance log or memory use"
            };
            return opened(
                None,
                SourceState::Absent {
                    reason: reason.to_owned(),
                },
                names.join("; "),
            );
        }
        let mut source = Self {
            adl,
            gpus,
            channels,
            cadence: SourceCadence::Fast,
        };
        let cost = source.time_reads();
        source.cadence = cost.map_or(SourceCadence::Fast, ReadCost::cadence);
        if let Some(cost) = cost {
            names.push(cost.to_string());
        }
        let state = SourceState::Available {
            channels: u16::try_from(source.channels.len()).unwrap_or(u16::MAX),
        };
        opened(Some(source), state, names.join("; "))
    }

    /// Times five reads of every GPU.
    fn time_reads(&mut self) -> Option<ReadCost> {
        let mut values = vec![None; self.channels.len()];
        let mut reads = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            if self.sample(&mut values).is_err() {
                return None;
            }
            reads.push(start.elapsed());
        }
        ReadCost::of_reads(&reads)
    }
}

fn opened(
    source: Option<AdlSource>,
    state: SourceState,
    detail: String,
) -> OpenedSource<AdlSource> {
    OpenedSource {
        source,
        report: SourceReport {
            name: SOURCE.to_owned(),
            state,
            detail,
        },
    }
}

impl Source for AdlSource {
    fn name(&self) -> &'static str {
        SOURCE
    }

    fn cadence(&self) -> SourceCadence {
        self.cadence
    }

    fn channels(&self) -> &[Channel] {
        &self.channels
    }

    fn sample(&mut self, values: &mut [Option<f64>]) -> Result<(), SourceError> {
        let mut any = false;
        let mut slots = values.iter_mut();
        for gpu in &self.gpus {
            let readings = self.adl.read(gpu.index, &gpu.metrics);
            any |= readings.any();
            for (&metric, slot) in gpu.metrics.iter().zip(slots.by_ref()) {
                *slot = readings.get(metric);
            }
        }
        if any {
            Ok(())
        } else {
            Err(SourceError::new(
                "no AMD GPU answered ADL; the driver may have reset or stopped".to_owned(),
            ))
        }
    }
}

/// An ADL context and the functions this source calls. Dropping it destroys the context, then
/// frees the library.
#[derive(Debug)]
struct Adl {
    context: OpaqueHandle,
    api: Api,
    _library: Library,
}

#[derive(Debug, Clone, Copy)]
struct Api {
    destroy: DestroyFn,
    count: CountFn,
    info: InfoFn,
    pm_log: Option<PmLogFn>,
    memory: Option<MemoryFn>,
}

/// Why ADL can't be used.
enum Unavailable {
    Absent(String),
    Failed(String),
}

impl Adl {
    #[expect(
        unsafe_code,
        reason = "ADL's functions are resolved and called through FFI"
    )]
    fn load() -> Result<Self, Unavailable> {
        let library = Library::load_system32("atiadlxx.dll").ok_or_else(|| {
            Unavailable::Absent(
                "atiadlxx.dll isn't in System32, so there is no AMD graphics driver".to_owned(),
            )
        })?;
        let required = |name: &CStr| {
            Unavailable::Failed(format!("atiadlxx.dll has no {}", name.to_string_lossy()))
        };
        // SAFETY: Each function type below is the C signature AMD's ADL SDK declares for the
        // symbol it is resolved from (the `ADL2_*` typedefs in its samples and `adl_sdk.h`'s
        // documentation).
        let create: Option<CreateFn> = unsafe { library.function(c"ADL2_Main_Control_Create") };
        let destroy: Option<DestroyFn> =
            // SAFETY: As above.
            unsafe { library.function(c"ADL2_Main_Control_Destroy") };
        let count: Option<CountFn> =
            // SAFETY: As above.
            unsafe { library.function(c"ADL2_Adapter_NumberOfAdapters_Get") };
        let info: Option<InfoFn> =
            // SAFETY: As above.
            unsafe { library.function(c"ADL2_Adapter_AdapterInfo_Get") };
        let pm_log: Option<PmLogFn> =
            // SAFETY: As above.
            unsafe { library.function(c"ADL2_New_QueryPMLogData_Get") };
        let memory: Option<MemoryFn> =
            // SAFETY: As above.
            unsafe { library.function(c"ADL2_Adapter_DedicatedVRAMUsage_Get") };
        let api = Api {
            destroy: destroy.ok_or_else(|| required(c"ADL2_Main_Control_Destroy"))?,
            count: count.ok_or_else(|| required(c"ADL2_Adapter_NumberOfAdapters_Get"))?,
            info: info.ok_or_else(|| required(c"ADL2_Adapter_AdapterInfo_Get"))?,
            pm_log,
            memory,
        };
        let create = create.ok_or_else(|| required(c"ADL2_Main_Control_Create"))?;
        let mut context = ptr::null_mut();
        // SAFETY: The callback allocates as `ADL_MAIN_MALLOC_CALLBACK` asks, 1 asks for the
        // connected adapters only, and `context` is the output. On failure no context exists,
        // and the library is freed without destroying one.
        let status = unsafe { create(allocate, 1, &raw mut context) };
        if status != OK || context.is_null() {
            return Err(Unavailable::Absent(format!(
                "ADL couldn't open an AMD GPU (ADL2_Main_Control_Create returned {status}); its driver may be left from a removed card"
            )));
        }
        Ok(Self {
            context: OpaqueHandle::new(context),
            api,
            _library: library,
        })
    }

    /// Every entry of ADL's adapter list.
    #[expect(unsafe_code, reason = "ADL is called through FFI")]
    fn adapters(&self) -> Vec<AdlAdapter> {
        let mut count = 0;
        // SAFETY: The context is live and `count` is the output.
        if unsafe { (self.api.count)(self.context.get(), &raw mut count) } != OK {
            return Vec::new();
        }
        let Ok(len) = usize::try_from(count) else {
            return Vec::new();
        };
        if len == 0 {
            return Vec::new();
        }
        let mut infos: Vec<AdapterInfo> = (0..len).map(|_| AdapterInfo::zeroed()).collect();
        let Ok(bytes) = i32::try_from(len * size_of::<AdapterInfo>()) else {
            return Vec::new();
        };
        // SAFETY: The context is live and the buffer holds `bytes` bytes of `AdapterInfo`, the
        // size passed.
        if unsafe { (self.api.info)(self.context.get(), infos.as_mut_ptr(), bytes) } != OK {
            return Vec::new();
        }
        infos
            .iter()
            .map(|info| AdlAdapter {
                index: info.adapter_index,
                bus: info.bus_number,
                device: info.device_number,
                function: info.function_number,
                vendor_id: info.vendor_id,
                name: narrow::from_narrow(&info.adapter_name),
            })
            .collect()
    }

    /// The `metrics` of the adapter `index` that ADL answers this time.
    fn read(&self, index: i32, metrics: &[GpuMetric]) -> GpuReadings {
        let mut readings = GpuReadings::default();
        if metrics
            .iter()
            .any(|&metric| metric != GpuMetric::MemoryUsed)
            && let Some(sensors) = self.pm_log(index)
        {
            readings = AdlPmLog::new(&sensors.sensors).readings();
        }
        if metrics.contains(&GpuMetric::MemoryUsed) {
            readings.set(
                GpuMetric::MemoryUsed,
                self.memory_used(index).and_then(AdlPmLog::memory_used),
            );
        }
        readings
    }

    #[expect(unsafe_code, reason = "ADL is called through FFI")]
    fn pm_log(&self, index: i32) -> Option<Box<PmLogOutput>> {
        let function = self.api.pm_log?;
        let mut output = Box::new(PmLogOutput::zeroed());
        // SAFETY: The context is live, the index came from its adapter list, and the output is
        // a zeroed `ADLPMLogDataOutput`, as AMD's sample passes.
        (unsafe { function(self.context.get(), index, &raw mut *output) } == OK).then_some(output)
    }

    #[expect(unsafe_code, reason = "ADL is called through FFI")]
    fn memory_used(&self, index: i32) -> Option<i32> {
        let function = self.api.memory?;
        let mut mebibytes = 0;
        // SAFETY: The context is live, the index came from its adapter list, and the output is
        // an `int`.
        (unsafe { function(self.context.get(), index, &raw mut mebibytes) } == OK)
            .then_some(mebibytes)
    }
}

impl AdapterInfo {
    fn zeroed() -> Self {
        Self {
            size: 0,
            adapter_index: 0,
            device_id: [0; MAX_PATH],
            bus_number: 0,
            device_number: 0,
            function_number: 0,
            vendor_id: 0,
            adapter_name: [0; MAX_PATH],
            display_name: [0; MAX_PATH],
            present: 0,
            exist: 0,
            driver_path: [0; MAX_PATH],
            driver_path_ext: [0; MAX_PATH],
            pnp_string: [0; MAX_PATH],
            os_display_index: 0,
        }
    }
}

/// `ADL_MAIN_MALLOC_CALLBACK`: memory ADL asks for, from the process heap. None of the calls
/// this source makes returns memory ADL allocated, so none of it is freed here.
#[expect(unsafe_code, reason = "HeapAlloc is a Win32 call")]
extern "system" fn allocate(size: i32) -> *mut c_void {
    let Ok(size) = usize::try_from(size) else {
        return ptr::null_mut();
    };
    // SAFETY: GetProcessHeap takes no arguments.
    let heap = unsafe { GetProcessHeap() };
    // SAFETY: The process heap stays valid for the process's life, and HeapAlloc returns null
    // when it can't allocate `size` bytes.
    unsafe { HeapAlloc(heap, 0, size) }
}

impl Drop for Adl {
    #[expect(
        unsafe_code,
        reason = "ADL2_Main_Control_Destroy is called through FFI"
    )]
    fn drop(&mut self) {
        // SAFETY: The context was created by `load`, and nothing uses it after this.
        unsafe { (self.api.destroy)(self.context.get()) };
    }
}
