use std::ffi::{CStr, c_char, c_void};
use std::mem::offset_of;
use std::time::{Duration, Instant};
use std::{ptr, thread};

use blackbox_core::{
    Channel, GpuMetric, IgclGpu, IgclItem, IgclTelemetry, PciLocation, ReadCost, Source,
    SourceCadence, SourceError, SourceReport, SourceState,
};

use crate::library::Library;
use crate::narrow;
use crate::opaque_handle::OpaqueHandle;
use crate::opened_source::OpenedSource;

const SOURCE: &str = "igcl";

/// `ctl_api_handle_t`, `ctl_device_adapter_handle_t` and `ctl_mem_handle_t`: opaque pointers
/// valid until `ctlClose`.
type Handle = *mut c_void;

type InitFn = unsafe extern "C" fn(*mut InitArgs, *mut Handle) -> u32;
type CloseFn = unsafe extern "C" fn(Handle) -> u32;
type EnumerateFn = unsafe extern "C" fn(Handle, *mut u32, *mut Handle) -> u32;
type PropertiesFn = unsafe extern "C" fn(Handle, *mut AdapterProperties) -> u32;
type TelemetryFn = unsafe extern "C" fn(Handle, *mut PowerTelemetry) -> u32;
type MemoryStateFn = unsafe extern "C" fn(Handle, *mut MemoryState) -> u32;

/// `CTL_RESULT_SUCCESS`.
const SUCCESS: u32 = 0;
/// `CTL_MAKE_VERSION(CTL_IMPL_MAJOR_VERSION, CTL_IMPL_MINOR_VERSION)` of the 1.1 headers.
const APP_VERSION: u32 = (1 << 16) | 1;
/// `CTL_INIT_FLAG_USE_LEVEL_ZERO`, which `igcl_api.h` says telemetry needs.
const USE_LEVEL_ZERO: u32 = 1;
/// `CTL_DEVICE_TYPE_GRAPHICS`.
const DEVICE_TYPE_GRAPHICS: u32 = 1;
/// `CTL_ADAPTER_PROPERTIES_FLAG_INTEGRATED`.
const INTEGRATED: u32 = 1;
/// Intel's PCI vendor ID.
const INTEL_VENDOR_ID: u32 = 0x8086;
/// `ctlPowerTelemetryGet` returns the same reading to calls under 50 ms apart, so timed reads
/// wait out the cache to measure the driver.
const TELEMETRY_CACHE: Duration = Duration::from_millis(60);

/// `ctl_init_args_t`. `application_uid` stands for the 16-byte `ctl_application_id_t`, which
/// has the alignment of its leading `uint32_t` and is left zero, the default ID.
#[repr(C)]
struct InitArgs {
    size: u32,
    version: u8,
    app_version: u32,
    flags: u32,
    supported_version: u32,
    application_uid: [u32; 4],
}

const _: () = assert!(size_of::<InitArgs>() == 36, "ctl_init_args_t's C size");
const _: () = assert!(
    offset_of!(InitArgs, application_uid) == 20,
    "ApplicationUID follows SupportedVersion"
);

/// `ctl_device_adapter_properties_t`, version 2, which adds `adapter_bdf`. `adapter_flags` is
/// `graphics_adapter_properties`.
#[repr(C)]
struct AdapterProperties {
    size: u32,
    version: u8,
    device_id: *mut c_void,
    device_id_size: u32,
    device_type: u32,
    supported_subfunction_flags: u32,
    driver_version: u64,
    firmware_version: [u64; 3],
    pci_vendor_id: u32,
    pci_device_id: u32,
    rev_id: u32,
    num_eus_per_sub_slice: u32,
    num_sub_slices_per_slice: u32,
    num_slices: u32,
    name: [c_char; 100],
    adapter_flags: u32,
    frequency: u32,
    pci_subsys_id: u16,
    pci_subsys_vendor_id: u16,
    adapter_bdf: [u8; 3],
    num_xe_cores: u32,
    reserved: [c_char; 108],
}

const _: () = assert!(
    size_of::<AdapterProperties>() == 320,
    "ctl_device_adapter_properties_t's C size"
);
const _: () = assert!(
    offset_of!(AdapterProperties, pci_vendor_id) == 64,
    "pci_vendor_id follows firmware_version"
);
const _: () = assert!(
    offset_of!(AdapterProperties, name) == 88,
    "name follows num_slices"
);
const _: () = assert!(
    offset_of!(AdapterProperties, adapter_bdf) == 200,
    "adapter_bdf follows the subsystem IDs"
);
const _: () = assert!(
    offset_of!(AdapterProperties, reserved) == 208,
    "reserved follows num_xe_cores"
);

/// `ctl_oc_telemetry_item_t`. `bSupported` is a C `bool`, kept as a byte so a value other
/// than 0 or 1 can't make an invalid Rust `bool`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct TelemetryItem {
    supported: u8,
    units: u32,
    data_type: u32,
    value: u64,
}

const _: () = assert!(
    size_of::<TelemetryItem>() == 24,
    "ctl_oc_telemetry_item_t's C size"
);
const _: () = assert!(
    offset_of!(TelemetryItem, value) == 16,
    "the 8-byte union is 8-byte aligned"
);

impl TelemetryItem {
    fn item(self) -> IgclItem {
        IgclItem {
            supported: self.supported != 0,
            units: self.units,
            data_type: self.data_type,
            value: self.value,
        }
    }
}

/// `ctl_psu_info_t`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct PsuInfo {
    supported: u8,
    psu_type: u32,
    energy_counter: TelemetryItem,
    voltage: TelemetryItem,
}

const _: () = assert!(size_of::<PsuInfo>() == 56, "ctl_psu_info_t's C size");

/// `ctl_power_telemetry_t`, version 1.
#[repr(C)]
#[derive(Debug, Default)]
struct PowerTelemetry {
    size: u32,
    version: u8,
    timestamp: TelemetryItem,
    gpu_energy_counter: TelemetryItem,
    gpu_voltage: TelemetryItem,
    gpu_current_clock_frequency: TelemetryItem,
    gpu_current_temperature: TelemetryItem,
    global_activity_counter: TelemetryItem,
    render_compute_activity_counter: TelemetryItem,
    media_activity_counter: TelemetryItem,
    gpu_limited: [u8; 5],
    vram_energy_counter: TelemetryItem,
    vram_voltage: TelemetryItem,
    vram_current_clock_frequency: TelemetryItem,
    vram_current_effective_frequency: TelemetryItem,
    vram_read_bandwidth_counter: TelemetryItem,
    vram_write_bandwidth_counter: TelemetryItem,
    vram_current_temperature: TelemetryItem,
    vram_limited: [u8; 5],
    total_card_energy_counter: TelemetryItem,
    psu: [PsuInfo; 5],
    fan_speed: [TelemetryItem; 5],
    gpu_vr_temp: TelemetryItem,
    vram_vr_temp: TelemetryItem,
    sa_vr_temp: TelemetryItem,
    gpu_effective_clock: TelemetryItem,
    gpu_over_voltage_percent: TelemetryItem,
    gpu_power_percent: TelemetryItem,
    gpu_temperature_percent: TelemetryItem,
    vram_read_bandwidth: TelemetryItem,
    vram_write_bandwidth: TelemetryItem,
}

const _: () = assert!(
    size_of::<PowerTelemetry>() == 1024,
    "ctl_power_telemetry_t's C size"
);
const _: () = assert!(
    offset_of!(PowerTelemetry, timestamp) == 8,
    "timeStamp follows the version"
);
const _: () = assert!(
    offset_of!(PowerTelemetry, gpu_current_temperature) == 104,
    "gpuCurrentTemperature is the fifth item"
);
const _: () = assert!(
    offset_of!(PowerTelemetry, vram_energy_counter) == 208,
    "vramEnergyCounter follows the five GPU limit flags"
);
const _: () = assert!(
    offset_of!(PowerTelemetry, vram_current_temperature) == 352,
    "vramCurrentTemperature is the seventh VRAM item"
);
const _: () = assert!(
    offset_of!(PowerTelemetry, total_card_energy_counter) == 384,
    "totalCardEnergyCounter follows the five VRAM limit flags"
);
const _: () = assert!(
    offset_of!(PowerTelemetry, fan_speed) == 688,
    "fanSpeed follows the five PSUs"
);
const _: () = assert!(
    offset_of!(PowerTelemetry, vram_write_bandwidth) == 1000,
    "vramWriteBandwidth is last"
);

impl PowerTelemetry {
    fn telemetry(&self) -> IgclTelemetry {
        IgclTelemetry {
            timestamp: self.timestamp.item(),
            gpu_energy: self.gpu_energy_counter.item(),
            card_energy: self.total_card_energy_counter.item(),
            gpu_clock: self.gpu_current_clock_frequency.item(),
            gpu_temperature: self.gpu_current_temperature.item(),
            global_activity: self.global_activity_counter.item(),
            vram_clock: self.vram_current_clock_frequency.item(),
            vram_temperature: self.vram_current_temperature.item(),
            fan_speed: self.fan_speed[0].item(),
        }
    }
}

/// `ctl_mem_state_t`.
#[repr(C)]
#[derive(Debug, Default)]
struct MemoryState {
    size: u32,
    version: u8,
    free: u64,
    total: u64,
}

const _: () = assert!(size_of::<MemoryState>() == 24, "ctl_mem_state_t's C size");

/// Intel GPUs through the Intel Graphics Control Library, `ControlLib.dll`, which Intel's
/// graphics driver installs in System32. `ctlPowerTelemetryGet` gives the temperatures, energy
/// counters (read as power), clocks, activity counter (read as utilization) and fan, each
/// flagged as supported or not; integrated GPUs report fewer of them than Arc cards. For a
/// discrete card, `ctlMemoryGetState` gives the video memory in use. A machine without an
/// Intel graphics driver has no `ControlLib.dll`, which makes the source absent.
///
/// Each GPU is numbered by its place on the PCI bus, as `intelgpu0`, `intelgpu1`. The driver
/// refreshes telemetry at most every 50 ms, so a 100 ms read sees new values. The source is
/// read every 100 ms when a read costs at most a millisecond, timed when it opens, and every
/// second otherwise.
#[derive(Debug)]
pub struct IgclSource {
    igcl: Igcl,
    gpus: Vec<Gpu>,
    channels: Vec<Channel>,
    cadence: SourceCadence,
}

#[derive(Debug)]
struct Gpu {
    device: OpaqueHandle,
    memory: Vec<OpaqueHandle>,
    metrics: Vec<GpuMetric>,
    state: IgclGpu,
}

/// An Intel GPU IGCL lists, before its metrics are known.
struct Found {
    device: OpaqueHandle,
    location: PciLocation,
    name: String,
    integrated: bool,
}

impl IgclSource {
    /// Loads IGCL and finds the metrics each Intel GPU answers.
    #[must_use]
    pub fn open() -> OpenedSource<Self> {
        let igcl = match Igcl::load() {
            Ok(igcl) => igcl,
            Err(Unavailable::Absent(reason)) => {
                return opened(None, SourceState::Absent { reason }, String::new());
            }
            Err(Unavailable::Failed(reason)) => {
                return opened(None, SourceState::Failed { reason }, String::new());
            }
        };
        let mut found: Vec<Found> = igcl
            .devices()
            .into_iter()
            .filter_map(|device| igcl.properties(device))
            .collect();
        found.sort_by_key(|gpu| gpu.location);
        let mut gpus = Vec::new();
        let mut channels = Vec::new();
        let mut names = Vec::new();
        for (number, gpu) in found.into_iter().enumerate() {
            let label = format!("intelgpu{number}");
            names.push(format!("{label}: {} at {}", gpu.name, gpu.location));
            let memory = if gpu.integrated {
                Vec::new()
            } else {
                igcl.memory_modules(gpu.device)
            };
            let Some(telemetry) = igcl.telemetry(gpu.device) else {
                continue;
            };
            let metrics = telemetry.metrics(igcl.memory_used(&memory));
            for &metric in &metrics {
                channels.push(metric.channel(&label, SOURCE));
            }
            if !metrics.is_empty() {
                gpus.push(Gpu {
                    device: gpu.device,
                    memory,
                    metrics,
                    state: IgclGpu::default(),
                });
            }
        }
        if channels.is_empty() {
            let reason = if names.is_empty() {
                "IGCL lists no Intel GPU"
            } else {
                "no Intel GPU answers IGCL's telemetry"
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
            igcl,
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

    /// Times five reads of every GPU, each after the driver's telemetry cache has expired.
    fn time_reads(&mut self) -> Option<ReadCost> {
        let mut values = vec![None; self.channels.len()];
        let mut reads = Vec::new();
        for _ in 0..5 {
            thread::sleep(TELEMETRY_CACHE);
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
    source: Option<IgclSource>,
    state: SourceState,
    detail: String,
) -> OpenedSource<IgclSource> {
    OpenedSource {
        source,
        report: SourceReport {
            name: SOURCE.to_owned(),
            state,
            detail,
        },
    }
}

impl Source for IgclSource {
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
        for gpu in &mut self.gpus {
            let telemetry = self.igcl.telemetry(gpu.device);
            let memory = self.igcl.memory_used(&gpu.memory);
            any |= telemetry.is_some() || memory.is_some();
            let readings = gpu.state.readings(&telemetry.unwrap_or_default(), memory);
            for (&metric, slot) in gpu.metrics.iter().zip(slots.by_ref()) {
                *slot = readings.get(metric);
            }
        }
        if any {
            Ok(())
        } else {
            Err(SourceError::new(
                "no Intel GPU answered IGCL; the driver may have reset or stopped".to_owned(),
            ))
        }
    }
}

/// An initialized IGCL and the functions this source calls. Dropping it closes IGCL, then
/// frees the library.
#[derive(Debug)]
struct Igcl {
    api_handle: OpaqueHandle,
    api: Api,
    _library: Library,
}

#[derive(Debug, Clone, Copy)]
struct Api {
    close: CloseFn,
    enumerate: EnumerateFn,
    properties: PropertiesFn,
    telemetry: TelemetryFn,
    memory_modules: Option<EnumerateFn>,
    memory_state: Option<MemoryStateFn>,
}

/// Why IGCL can't be used.
enum Unavailable {
    Absent(String),
    Failed(String),
}

impl Igcl {
    #[expect(
        unsafe_code,
        reason = "IGCL's functions are resolved and called through FFI"
    )]
    fn load() -> Result<Self, Unavailable> {
        let library = Library::load_system32("ControlLib.dll").ok_or_else(|| {
            Unavailable::Absent(
                "ControlLib.dll isn't in System32, so there is no Intel graphics driver".to_owned(),
            )
        })?;
        let required = |name: &CStr| {
            Unavailable::Failed(format!("ControlLib.dll has no {}", name.to_string_lossy()))
        };
        // SAFETY: Each function type below is the C signature `igcl_api.h` declares for the
        // symbol it is resolved from; `CTL_APICALL` is `__cdecl`, the C convention.
        let init: Option<InitFn> = unsafe { library.function(c"ctlInit") };
        // SAFETY: As above.
        let close: Option<CloseFn> = unsafe { library.function(c"ctlClose") };
        // SAFETY: As above.
        let enumerate: Option<EnumerateFn> = unsafe { library.function(c"ctlEnumerateDevices") };
        let properties: Option<PropertiesFn> =
            // SAFETY: As above.
            unsafe { library.function(c"ctlGetDeviceProperties") };
        let telemetry: Option<TelemetryFn> =
            // SAFETY: As above.
            unsafe { library.function(c"ctlPowerTelemetryGet") };
        let memory_modules: Option<EnumerateFn> =
            // SAFETY: As above; ctlEnumMemoryModules has ctlEnumerateDevices's shape, with a
            // device handle in and memory handles out.
            unsafe { library.function(c"ctlEnumMemoryModules") };
        let memory_state: Option<MemoryStateFn> =
            // SAFETY: As above.
            unsafe { library.function(c"ctlMemoryGetState") };
        let api = Api {
            close: close.ok_or_else(|| required(c"ctlClose"))?,
            enumerate: enumerate.ok_or_else(|| required(c"ctlEnumerateDevices"))?,
            properties: properties.ok_or_else(|| required(c"ctlGetDeviceProperties"))?,
            telemetry: telemetry.ok_or_else(|| required(c"ctlPowerTelemetryGet"))?,
            memory_modules,
            memory_state,
        };
        let init = init.ok_or_else(|| required(c"ctlInit"))?;
        let mut args = InitArgs {
            size: u32::try_from(size_of::<InitArgs>()).unwrap_or(0),
            version: 0,
            app_version: APP_VERSION,
            flags: USE_LEVEL_ZERO,
            supported_version: 0,
            application_uid: [0; 4],
        };
        let mut handle = ptr::null_mut();
        // SAFETY: `args` is a `ctl_init_args_t` with its size set, and `handle` is the output.
        // On failure no handle exists, and the library is freed without closing one.
        let status = unsafe { init(&raw mut args, &raw mut handle) };
        if status != SUCCESS || handle.is_null() {
            return Err(Unavailable::Absent(format!(
                "IGCL couldn't open an Intel GPU (ctlInit returned {status:#010x}); its driver may be left from a removed or disabled GPU"
            )));
        }
        Ok(Self {
            api_handle: OpaqueHandle::new(handle),
            api,
            _library: library,
        })
    }

    /// Every adapter IGCL lists.
    fn devices(&self) -> Vec<OpaqueHandle> {
        handles(self.api.enumerate, self.api_handle)
    }

    /// The adapter's place, name and kind, or `None` when it isn't an Intel GPU.
    #[expect(unsafe_code, reason = "IGCL is called through FFI")]
    fn properties(&self, device: OpaqueHandle) -> Option<Found> {
        let mut luid = [0_u8; 8];
        let mut properties = AdapterProperties {
            size: u32::try_from(size_of::<AdapterProperties>()).unwrap_or(0),
            version: 2,
            device_id: luid.as_mut_ptr().cast(),
            device_id_size: u32::try_from(luid.len()).unwrap_or(0),
            device_type: 0,
            supported_subfunction_flags: 0,
            driver_version: 0,
            firmware_version: [0; 3],
            pci_vendor_id: 0,
            pci_device_id: 0,
            rev_id: 0,
            num_eus_per_sub_slice: 0,
            num_sub_slices_per_slice: 0,
            num_slices: 0,
            name: [0; 100],
            adapter_flags: 0,
            frequency: 0,
            pci_subsys_id: 0,
            pci_subsys_vendor_id: 0,
            adapter_bdf: [0; 3],
            num_xe_cores: 0,
            reserved: [0; 108],
        };
        // SAFETY: The handle came from ctlEnumerateDevices, the properties have their size and
        // version set, and `device_id` points at the 8 bytes of a LUID, as Intel's sample
        // passes.
        if unsafe { (self.api.properties)(device.get(), &raw mut properties) } != SUCCESS {
            return None;
        }
        if properties.device_type != DEVICE_TYPE_GRAPHICS
            || properties.pci_vendor_id != INTEL_VENDOR_ID
        {
            return None;
        }
        let [bus, slot, function] = properties.adapter_bdf;
        Some(Found {
            device,
            location: PciLocation {
                bus: u32::from(bus),
                device: u32::from(slot),
                function: u32::from(function),
            },
            name: narrow::from_narrow(&properties.name),
            integrated: properties.adapter_flags & INTEGRATED != 0,
        })
    }

    /// One telemetry read, or `None` when the driver doesn't answer.
    #[expect(unsafe_code, reason = "IGCL is called through FFI")]
    fn telemetry(&self, device: OpaqueHandle) -> Option<IgclTelemetry> {
        let mut telemetry = PowerTelemetry {
            size: u32::try_from(size_of::<PowerTelemetry>()).unwrap_or(0),
            version: 1,
            ..PowerTelemetry::default()
        };
        // SAFETY: The handle came from ctlEnumerateDevices and the output is a zeroed
        // `ctl_power_telemetry_t` with its size and version set, as Intel's sample passes.
        (unsafe { (self.api.telemetry)(device.get(), &raw mut telemetry) } == SUCCESS)
            .then(|| telemetry.telemetry())
    }

    /// The memory modules of a discrete card.
    fn memory_modules(&self, device: OpaqueHandle) -> Vec<OpaqueHandle> {
        self.api
            .memory_modules
            .map_or_else(Vec::new, |function| handles(function, device))
    }

    /// The bytes in use across `modules`, or `None` when none answers.
    #[expect(unsafe_code, reason = "IGCL is called through FFI")]
    fn memory_used(&self, modules: &[OpaqueHandle]) -> Option<u64> {
        let function = self.api.memory_state?;
        let mut used = None;
        for module in modules {
            let mut state = MemoryState {
                size: u32::try_from(size_of::<MemoryState>()).unwrap_or(0),
                ..MemoryState::default()
            };
            // SAFETY: The handle came from ctlEnumMemoryModules and the output is a
            // `ctl_mem_state_t` with its size set.
            if unsafe { function(module.get(), &raw mut state) } == SUCCESS {
                let in_use = state.total.saturating_sub(state.free);
                used = Some(used.unwrap_or(0_u64).saturating_add(in_use));
            }
        }
        used
    }
}

/// The handles an IGCL enumeration lists under `parent`: the count, then the list.
#[expect(unsafe_code, reason = "IGCL is called through FFI")]
fn handles(function: EnumerateFn, parent: OpaqueHandle) -> Vec<OpaqueHandle> {
    let mut count = 0;
    // SAFETY: The parent handle is live, a count of 0 with a null array asks for the count, and
    // `count` is the output.
    if unsafe { function(parent.get(), &raw mut count, ptr::null_mut()) } != SUCCESS {
        return Vec::new();
    }
    let mut list = vec![ptr::null_mut(); usize::try_from(count).unwrap_or(0)];
    // SAFETY: As above, with an array of `count` handles to fill.
    if unsafe { function(parent.get(), &raw mut count, list.as_mut_ptr()) } != SUCCESS {
        return Vec::new();
    }
    list.truncate(usize::try_from(count).unwrap_or(0));
    list.into_iter()
        .filter(|handle| !handle.is_null())
        .map(OpaqueHandle::new)
        .collect()
}

impl Drop for Igcl {
    #[expect(unsafe_code, reason = "ctlClose is called through FFI")]
    fn drop(&mut self) {
        // SAFETY: The handle was opened by `load`, and nothing uses it or the device and memory
        // handles under it after this.
        unsafe { (self.api.close)(self.api_handle.get()) };
    }
}
