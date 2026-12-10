use std::ffi::{CStr, c_char, c_void};
use std::num::NonZeroU32;
use std::{mem, ptr};

use blackbox_core::{
    Channel, Prominence, Source, SourceCadence, SourceError, SourceReport, SourceState, Unit,
};
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

use crate::opaque_handle::OpaqueHandle;
use crate::opened_source::OpenedSource;
use crate::wide;

/// `nvmlDevice_t`, an opaque pointer valid while NVML is initialized.
type DeviceHandle = *mut c_void;

type InitFn = unsafe extern "C" fn() -> i32;
type CountFn = unsafe extern "C" fn(*mut u32) -> i32;
type HandleFn = unsafe extern "C" fn(u32, *mut DeviceHandle) -> i32;
type NameFn = unsafe extern "C" fn(DeviceHandle, *mut c_char, u32) -> i32;
type U32Fn = unsafe extern "C" fn(DeviceHandle, *mut u32) -> i32;
type U64Fn = unsafe extern "C" fn(DeviceHandle, *mut u64) -> i32;
type I32Fn = unsafe extern "C" fn(DeviceHandle, *mut i32) -> i32;
type IndexedU32Fn = unsafe extern "C" fn(DeviceHandle, u32, *mut u32) -> i32;
type UtilizationFn = unsafe extern "C" fn(DeviceHandle, *mut Utilization) -> i32;

/// `nvmlUtilization_t`.
#[repr(C)]
#[derive(Debug, Default)]
struct Utilization {
    gpu: u32,
    memory: u32,
}

/// `NVML_ERROR_DRIVER_NOT_LOADED`.
const DRIVER_NOT_LOADED: i32 = 9;

/// `NVML_TEMPERATURE_GPU`, and the `nvmlClockType_t` values.
const TEMPERATURE_GPU: u32 = 0;
const CLOCK_GRAPHICS: u32 = 0;
const CLOCK_SM: u32 = 1;
const CLOCK_MEMORY: u32 = 2;

/// NVIDIA GPUs through NVML, loaded from System32 at run time, never from the search path, so
/// a planted `nvml.dll` can't run inside the service. A machine without an NVIDIA driver has no
/// `nvml.dll` there, which makes the source absent rather than failed.
///
/// Two instances read different metrics: the fast one every 100 ms, the slow one, for calls
/// that cost half a millisecond such as the fan speed, once a second. NVML counts its
/// initializations, so each holds its own.
#[derive(Debug)]
pub struct NvmlSource {
    nvml: Nvml,
    name: &'static str,
    cadence: SourceCadence,
    readings: Vec<Reading>,
    channels: Vec<Channel>,
}

/// Which metrics an [`NvmlSource`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvmlLane {
    /// Temperature, power, clocks, utilization, performance state and clock-event reasons.
    Fast,
    /// Fan speed and the PCI Express link generation and width.
    Slow,
}

#[derive(Debug, Clone, Copy)]
struct Reading {
    device: OpaqueHandle,
    metric: Metric,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Metric {
    Temperature,
    Power,
    GraphicsClock,
    SmClock,
    MemoryClock,
    GpuUtilization,
    MemoryUtilization,
    PerformanceState,
    ClockReasons,
    Fan,
    PcieGeneration,
    PcieWidth,
}

const FAST_METRICS: [Metric; 9] = [
    Metric::Temperature,
    Metric::Power,
    Metric::GraphicsClock,
    Metric::SmClock,
    Metric::MemoryClock,
    Metric::GpuUtilization,
    Metric::MemoryUtilization,
    Metric::PerformanceState,
    Metric::ClockReasons,
];

const SLOW_METRICS: [Metric; 3] = [Metric::Fan, Metric::PcieGeneration, Metric::PcieWidth];

impl Metric {
    fn key(self) -> &'static str {
        match self {
            Self::Temperature => "temperature",
            Self::Power => "power",
            Self::GraphicsClock => "clock.graphics",
            Self::SmClock => "clock.sm",
            Self::MemoryClock => "clock.memory",
            Self::GpuUtilization => "utilization",
            Self::MemoryUtilization => "memory_utilization",
            Self::PerformanceState => "pstate",
            Self::ClockReasons => "clock_reasons",
            Self::Fan => "fan",
            Self::PcieGeneration => "pcie.generation",
            Self::PcieWidth => "pcie.width",
        }
    }

    fn unit(self) -> Unit {
        match self {
            Self::Temperature => Unit::Celsius,
            Self::Power => Unit::Watts,
            Self::GraphicsClock | Self::SmClock | Self::MemoryClock => Unit::Megahertz,
            Self::GpuUtilization | Self::MemoryUtilization | Self::Fan => Unit::Percent,
            Self::PerformanceState | Self::PcieGeneration | Self::PcieWidth => Unit::Count,
            Self::ClockReasons => Unit::Flags,
        }
    }

    fn prominence(self) -> Prominence {
        match self {
            Self::Temperature | Self::Power | Self::GraphicsClock => Prominence::Summary,
            Self::SmClock
            | Self::MemoryClock
            | Self::GpuUtilization
            | Self::MemoryUtilization
            | Self::PerformanceState
            | Self::ClockReasons
            | Self::Fan
            | Self::PcieGeneration
            | Self::PcieWidth => Prominence::Detail,
        }
    }
}

impl NvmlSource {
    /// Loads NVML and finds the metrics of `lane` that each GPU answers.
    #[must_use]
    pub fn open(lane: NvmlLane) -> OpenedSource<Self> {
        let (name, cadence, metrics): (_, _, &[Metric]) = match lane {
            NvmlLane::Fast => ("nvml", SourceCadence::Fast, &FAST_METRICS),
            NvmlLane::Slow => (
                "nvml-slow",
                SourceCadence::Slow {
                    every: NonZeroU32::MIN,
                },
                &SLOW_METRICS,
            ),
        };
        let report = |state, detail| SourceReport {
            name: name.to_owned(),
            state,
            detail,
        };
        let nvml = match Nvml::load() {
            Ok(nvml) => nvml,
            Err(NvmlUnavailable::Absent(reason)) => {
                return OpenedSource {
                    source: None,
                    report: report(SourceState::Absent { reason }, String::new()),
                };
            }
            Err(NvmlUnavailable::Failed(reason)) => {
                return OpenedSource {
                    source: None,
                    report: report(SourceState::Failed { reason }, String::new()),
                };
            }
        };
        let mut readings = Vec::new();
        let mut channels = Vec::new();
        let mut gpus = Vec::new();
        for (index, device) in nvml.devices().into_iter().enumerate() {
            gpus.push(format!("GPU {index}: {}", nvml.device_name(device)));
            for &metric in metrics {
                if nvml.read(device, metric).is_some() {
                    let key = format!("gpu{index}.{}", metric.key());
                    channels.push(Channel::new(&key, metric.unit(), name, metric.prominence()));
                    readings.push(Reading { device, metric });
                }
            }
        }
        if channels.is_empty() {
            return OpenedSource {
                source: None,
                report: report(
                    SourceState::Absent {
                        reason: "NVML lists no GPU that answers these metrics".to_owned(),
                    },
                    gpus.join("; "),
                ),
            };
        }
        let state = SourceState::Available {
            channels: u16::try_from(channels.len()).unwrap_or(u16::MAX),
        };
        OpenedSource {
            source: Some(Self {
                nvml,
                name,
                cadence,
                readings,
                channels,
            }),
            report: report(state, gpus.join("; ")),
        }
    }
}

impl Source for NvmlSource {
    fn name(&self) -> &str {
        self.name
    }

    fn cadence(&self) -> SourceCadence {
        self.cadence
    }

    fn channels(&self) -> &[Channel] {
        &self.channels
    }

    fn sample(&mut self, values: &mut [Option<f64>]) -> Result<(), SourceError> {
        let mut any = false;
        for (reading, slot) in self.readings.iter().zip(values.iter_mut()) {
            *slot = self.nvml.read(reading.device, reading.metric);
            any |= slot.is_some();
        }
        if any {
            Ok(())
        } else {
            Err(SourceError::new(
                "no GPU answered NVML; the driver may have reset or stopped".to_owned(),
            ))
        }
    }
}

/// An initialized NVML and the functions this source calls. Dropping it shuts NVML down,
/// then frees the library.
#[derive(Debug)]
struct Nvml {
    api: Api,
    _library: Library,
}

#[derive(Debug, Clone, Copy)]
struct Api {
    shutdown: InitFn,
    count: CountFn,
    handle: HandleFn,
    name: NameFn,
    temperature: IndexedU32Fn,
    power: U32Fn,
    clock: IndexedU32Fn,
    utilization: UtilizationFn,
    performance_state: I32Fn,
    clock_reasons: Option<U64Fn>,
    fan: Option<U32Fn>,
    pcie_generation: Option<U32Fn>,
    pcie_width: Option<U32Fn>,
}

/// Why NVML can't be used.
enum NvmlUnavailable {
    Absent(String),
    Failed(String),
}

impl Nvml {
    #[expect(
        unsafe_code,
        reason = "NVML's functions are resolved and called through FFI"
    )]
    fn load() -> Result<Self, NvmlUnavailable> {
        let library = Library::load_system32("nvml.dll").ok_or_else(|| {
            NvmlUnavailable::Absent(
                "nvml.dll isn't in System32, so there is no NVIDIA driver".to_owned(),
            )
        })?;
        let required = |name: &CStr| {
            NvmlUnavailable::Failed(format!("nvml.dll has no {}", name.to_string_lossy()))
        };
        // SAFETY: Each function type below is the C signature `nvml.h` declares for the symbol
        // it is resolved from.
        let init: Option<InitFn> = unsafe { library.function(c"nvmlInit_v2") };
        // SAFETY: As above.
        let shutdown: Option<InitFn> = unsafe { library.function(c"nvmlShutdown") };
        // SAFETY: As above.
        let count: Option<CountFn> = unsafe { library.function(c"nvmlDeviceGetCount_v2") };
        let handle: Option<HandleFn> =
            // SAFETY: As above.
            unsafe { library.function(c"nvmlDeviceGetHandleByIndex_v2") };
        // SAFETY: As above.
        let name: Option<NameFn> = unsafe { library.function(c"nvmlDeviceGetName") };
        let temperature: Option<IndexedU32Fn> =
            // SAFETY: As above.
            unsafe { library.function(c"nvmlDeviceGetTemperature") };
        // SAFETY: As above.
        let power: Option<U32Fn> = unsafe { library.function(c"nvmlDeviceGetPowerUsage") };
        // SAFETY: As above.
        let clock: Option<IndexedU32Fn> = unsafe { library.function(c"nvmlDeviceGetClockInfo") };
        let utilization: Option<UtilizationFn> =
            // SAFETY: As above.
            unsafe { library.function(c"nvmlDeviceGetUtilizationRates") };
        let performance_state: Option<I32Fn> =
            // SAFETY: As above.
            unsafe { library.function(c"nvmlDeviceGetPerformanceState") };
        let event_reasons: Option<U64Fn> =
            // SAFETY: As above. The event reasons replaced the throttle reasons under a new
            // name with the same signature.
            unsafe { library.function(c"nvmlDeviceGetCurrentClocksEventReasons") };
        let throttle_reasons: Option<U64Fn> =
            // SAFETY: As above.
            unsafe { library.function(c"nvmlDeviceGetCurrentClocksThrottleReasons") };
        // SAFETY: As above.
        let fan: Option<U32Fn> = unsafe { library.function(c"nvmlDeviceGetFanSpeed") };
        let pcie_generation: Option<U32Fn> =
            // SAFETY: As above.
            unsafe { library.function(c"nvmlDeviceGetCurrPcieLinkGeneration") };
        let pcie_width: Option<U32Fn> =
            // SAFETY: As above.
            unsafe { library.function(c"nvmlDeviceGetCurrPcieLinkWidth") };
        let api = Api {
            shutdown: shutdown.ok_or_else(|| required(c"nvmlShutdown"))?,
            count: count.ok_or_else(|| required(c"nvmlDeviceGetCount_v2"))?,
            handle: handle.ok_or_else(|| required(c"nvmlDeviceGetHandleByIndex_v2"))?,
            name: name.ok_or_else(|| required(c"nvmlDeviceGetName"))?,
            temperature: temperature.ok_or_else(|| required(c"nvmlDeviceGetTemperature"))?,
            power: power.ok_or_else(|| required(c"nvmlDeviceGetPowerUsage"))?,
            clock: clock.ok_or_else(|| required(c"nvmlDeviceGetClockInfo"))?,
            utilization: utilization.ok_or_else(|| required(c"nvmlDeviceGetUtilizationRates"))?,
            performance_state: performance_state
                .ok_or_else(|| required(c"nvmlDeviceGetPerformanceState"))?,
            clock_reasons: event_reasons.or(throttle_reasons),
            fan,
            pcie_generation,
            pcie_width,
        };
        let init = init.ok_or_else(|| required(c"nvmlInit_v2"))?;
        // SAFETY: nvmlInit_v2 takes no arguments. On failure NVML stays uninitialized, and the
        // library is freed without nvmlShutdown, since no Nvml was built.
        let status = unsafe { init() };
        if status != 0 {
            let message = format!("nvmlInit_v2 returned {status}");
            return Err(if status == DRIVER_NOT_LOADED {
                NvmlUnavailable::Absent(message)
            } else {
                NvmlUnavailable::Failed(message)
            });
        }
        Ok(Self {
            api,
            _library: library,
        })
    }

    /// The handles of every GPU NVML lists.
    #[expect(unsafe_code, reason = "NVML is called through FFI")]
    fn devices(&self) -> Vec<OpaqueHandle> {
        let mut count = 0;
        // SAFETY: NVML is initialized and `count` is the output.
        if unsafe { (self.api.count)(&raw mut count) } != 0 {
            return Vec::new();
        }
        let mut devices = Vec::new();
        for index in 0..count {
            let mut device = ptr::null_mut();
            // SAFETY: NVML is initialized, `index` is below the count, and `device` is the
            // output.
            if unsafe { (self.api.handle)(index, &raw mut device) } == 0 {
                devices.push(OpaqueHandle::new(device));
            }
        }
        devices
    }

    /// The GPU's product name, such as `NVIDIA GeForce RTX 3060 Ti`.
    #[expect(unsafe_code, reason = "NVML is called through FFI")]
    fn device_name(&self, device: OpaqueHandle) -> String {
        let mut name: [c_char; 96] = [0; 96];
        let len = u32::try_from(name.len()).unwrap_or(0);
        // SAFETY: NVML is initialized, the handle came from it, and the buffer holds `len`
        // characters, the 96 `NVML_DEVICE_NAME_V2_BUFFER_SIZE` asks for.
        if unsafe { (self.api.name)(device.get(), name.as_mut_ptr(), len) } != 0 {
            return "unknown".to_owned();
        }
        let bytes: Vec<u8> = name
            .iter()
            .take_while(|&&character| character != 0)
            .map(|&character| character.to_ne_bytes()[0])
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// One metric of one GPU, in the channel's unit, or `None` when NVML doesn't answer it.
    fn read(&self, device: OpaqueHandle, metric: Metric) -> Option<f64> {
        let api = &self.api;
        let device = device.get();
        let number = match metric {
            Metric::Temperature => indexed(api.temperature, device, TEMPERATURE_GPU)?,
            Metric::Power => return Some(f64::from(plain(api.power, device)?) / 1000.0),
            Metric::GraphicsClock => indexed(api.clock, device, CLOCK_GRAPHICS)?,
            Metric::SmClock => indexed(api.clock, device, CLOCK_SM)?,
            Metric::MemoryClock => indexed(api.clock, device, CLOCK_MEMORY)?,
            Metric::GpuUtilization => utilization(api.utilization, device)?.gpu,
            Metric::MemoryUtilization => utilization(api.utilization, device)?.memory,
            Metric::PerformanceState => {
                u32::try_from(signed(api.performance_state, device)?).ok()?
            }
            Metric::ClockReasons => return wide_flags(api.clock_reasons?, device),
            Metric::Fan => plain(api.fan?, device)?,
            Metric::PcieGeneration => plain(api.pcie_generation?, device)?,
            Metric::PcieWidth => plain(api.pcie_width?, device)?,
        };
        Some(f64::from(number))
    }
}

/// Calls a getter of one `u32`.
#[expect(unsafe_code, reason = "NVML is called through FFI")]
fn plain(function: U32Fn, device: DeviceHandle) -> Option<u32> {
    let mut number = 0;
    // SAFETY: NVML is initialized while any device handle exists, and the output is a `u32`.
    (unsafe { function(device, &raw mut number) } == 0).then_some(number)
}

/// Calls a getter of one `u32` that takes a sensor or clock index.
#[expect(unsafe_code, reason = "NVML is called through FFI")]
fn indexed(function: IndexedU32Fn, device: DeviceHandle, index: u32) -> Option<u32> {
    let mut number = 0;
    // SAFETY: As in `plain`; the index is one `nvml.h` defines.
    (unsafe { function(device, index, &raw mut number) } == 0).then_some(number)
}

/// Calls a getter of one `i32`.
#[expect(unsafe_code, reason = "NVML is called through FFI")]
fn signed(function: I32Fn, device: DeviceHandle) -> Option<i32> {
    let mut number = 0;
    // SAFETY: As in `plain`, with an `i32` output.
    (unsafe { function(device, &raw mut number) } == 0).then_some(number)
}

/// Calls a getter of a 64-bit bit field, kept when it fits 32 bits, which every reason NVML
/// defines does.
#[expect(unsafe_code, reason = "NVML is called through FFI")]
fn wide_flags(function: U64Fn, device: DeviceHandle) -> Option<f64> {
    let mut bits: u64 = 0;
    // SAFETY: As in `plain`, with a `u64` output.
    if unsafe { function(device, &raw mut bits) } != 0 {
        return None;
    }
    u32::try_from(bits).ok().map(f64::from)
}

/// Calls the utilization getter.
#[expect(unsafe_code, reason = "NVML is called through FFI")]
fn utilization(function: UtilizationFn, device: DeviceHandle) -> Option<Utilization> {
    let mut rates = Utilization::default();
    // SAFETY: As in `plain`, with an `nvmlUtilization_t` output.
    (unsafe { function(device, &raw mut rates) } == 0).then_some(rates)
}

impl Drop for Nvml {
    #[expect(unsafe_code, reason = "nvmlShutdown is called through FFI")]
    fn drop(&mut self) {
        // SAFETY: NVML was initialized by `load`, and nothing uses this instance after this.
        unsafe { (self.api.shutdown)() };
    }
}

/// A DLL, freed when dropped.
#[derive(Debug)]
struct Library {
    module: OpaqueHandle,
}

impl Library {
    /// Loads `name` from System32 only.
    #[expect(unsafe_code, reason = "LoadLibraryExW is a Win32 call")]
    fn load_system32(name: &str) -> Option<Self> {
        let file = wide::wide(name.as_ref());
        let module =
            // SAFETY: The name is NUL-terminated, and the flag limits the search to System32.
            unsafe { LoadLibraryExW(file.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        (!module.is_null()).then(|| Self {
            module: OpaqueHandle::new(module),
        })
    }

    /// The function `name` exports, as `F`.
    ///
    /// # Safety
    ///
    /// `F` must be an `unsafe extern "C" fn` pointer type matching the C signature of `name`.
    #[expect(
        unsafe_code,
        reason = "a resolved symbol becomes a typed function pointer"
    )]
    unsafe fn function<F: Copy>(&self, name: &CStr) -> Option<F> {
        // SAFETY: The module is loaded and the name is a NUL-terminated C string.
        let symbol = unsafe { GetProcAddress(self.module.get(), name.as_ptr().cast()) }?;
        assert_eq!(
            size_of::<F>(),
            size_of_val(&symbol),
            "F must be a function pointer type"
        );
        // SAFETY: The caller promises `F` is the function pointer type of this symbol, and the
        // sizes match.
        Some(unsafe { mem::transmute_copy::<_, F>(&symbol) })
    }
}

impl Drop for Library {
    #[expect(unsafe_code, reason = "FreeLibrary is a Win32 call")]
    fn drop(&mut self) {
        // SAFETY: The module was loaded by `load_system32` and nothing uses it after this.
        unsafe { FreeLibrary(self.module.get()) };
    }
}
