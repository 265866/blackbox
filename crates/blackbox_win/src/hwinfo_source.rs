use std::num::NonZeroU32;
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::time::SystemTime;

use blackbox_core::hwinfo::{HEADER_LEN, Hwinfo, HwinfoError, SOURCE};
use blackbox_core::{Channel, Source, SourceCadence, SourceError, SourceReport, SourceState};
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{
    FILE_MAP_READ, MEM_COMMIT, MEM_MAPPED, MEMORY_BASIC_INFORMATION, MapViewOfFile,
    OpenFileMappingW, UnmapViewOfFile, VirtualQuery,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, MUTEX_MODIFY_STATE, OpenMutexW, ReleaseMutex, WaitForSingleObject,
};

use crate::opened_source::OpenedSource;
use crate::wide;
use crate::win_error::WinError;

/// Reads the sensors an existing `HWiNFO` instance shares. Holding either named object open
/// between reads could keep it alive after that instance exits.
#[derive(Debug)]
pub(crate) struct HwinfoSource {
    sensors: Hwinfo,
    names: Names,
}

#[derive(Debug)]
struct Names {
    mapping: String,
    mutex: String,
}

impl HwinfoSource {
    /// Discovers the channels shared at recorder startup without starting the producer.
    pub(crate) fn open() -> OpenedSource<Self> {
        Self::open_named(Names {
            mapping: r"Global\HWiNFO_SENS_SM2".to_owned(),
            mutex: r"Global\HWiNFO_SM2_MUTEX".to_owned(),
        })
    }

    fn open_named(names: Names) -> OpenedSource<Self> {
        let discovered = names
            .snapshot()
            .and_then(|bytes| Hwinfo::discover(&bytes, SystemTime::now()).map_err(ReadError::from));
        let (source, state) = match discovered {
            Ok(sensors) if sensors.channels().is_empty() => (
                None,
                SourceState::Absent {
                    reason: "HWiNFO shared no board temperatures, voltages or fan speeds"
                        .to_owned(),
                },
            ),
            Ok(sensors) => {
                let channels = u16::try_from(sensors.channels().len()).unwrap_or(u16::MAX);
                (
                    Some(Self { sensors, names }),
                    SourceState::Available { channels },
                )
            }
            Err(ReadError::Win(error)) if error.code() == ERROR_FILE_NOT_FOUND => (
                None,
                SourceState::Absent {
                    reason: "start HWiNFO sensors with Shared Memory Support enabled before \
                             starting the recorder"
                        .to_owned(),
                },
            ),
            Err(error) => (
                None,
                SourceState::Failed {
                    reason: error.to_string(),
                },
            ),
        };
        OpenedSource {
            source,
            report: SourceReport {
                name: SOURCE.to_owned(),
                state,
                detail: String::new(),
            },
        }
    }
}

impl Source for HwinfoSource {
    fn name(&self) -> &'static str {
        SOURCE
    }

    fn cadence(&self) -> SourceCadence {
        SourceCadence::Slow {
            every: NonZeroU32::MIN,
        }
    }

    fn channels(&self) -> &[Channel] {
        self.sensors.channels()
    }

    fn sample(&mut self, values: &mut [Option<f64>]) -> Result<(), SourceError> {
        let bytes = self
            .names
            .snapshot()
            .map_err(|error| SourceError::new(error.to_string()))?;
        self.sensors
            .sample(&bytes, SystemTime::now(), values)
            .map_err(|error| SourceError::new(error.to_string()))
    }
}

#[must_use]
#[derive(Debug, Clone, Copy, thiserror::Error)]
enum ReadError {
    #[error(transparent)]
    Win(#[from] WinError),
    #[error(transparent)]
    Snapshot(#[from] HwinfoError),
    #[error("the HWiNFO shared memory mutex timed out")]
    Timeout,
    #[error("the HWiNFO shared memory mutex was abandoned")]
    Abandoned,
    #[error("the HWiNFO shared memory view is incomplete or changed during the copy")]
    Incomplete,
}

impl Names {
    /// Open and close the mapping under the publisher's mutex. Decode the copy after release.
    #[expect(
        unsafe_code,
        reason = "opening and taking the producer's named mutex requires Win32"
    )]
    fn snapshot(&self) -> Result<Vec<u8>, ReadError> {
        use std::os::windows::io::FromRawHandle as _;

        let name = wide::wide(self.mutex.as_ref());
        // SAFETY: The name is NUL-terminated for the duration of the call.
        let handle = unsafe { OpenMutexW(SYNCHRONIZE | MUTEX_MODIFY_STATE, 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(WinError::last("OpenMutexW").into());
        }
        // SAFETY: OpenMutexW returned a new handle owned only here.
        let mutex = unsafe { OwnedHandle::from_raw_handle(handle) };
        // SAFETY: The mutex handle stays open throughout the wait.
        let waited = unsafe { WaitForSingleObject(mutex.as_raw_handle(), 50) };
        let result = match waited {
            WAIT_OBJECT_0 => copy_snapshot(&self.mapping),
            WAIT_ABANDONED => Err(ReadError::Abandoned),
            WAIT_TIMEOUT => return Err(ReadError::Timeout),
            _ => return Err(WinError::last("WaitForSingleObject").into()),
        };
        // SAFETY: Both successful and abandoned waits give this thread ownership.
        if unsafe { ReleaseMutex(mutex.as_raw_handle()) } == 0 {
            return Err(WinError::last("ReleaseMutex").into());
        }
        result
    }
}

#[expect(
    unsafe_code,
    reason = "OpenFileMappingW opens the existing read-only Win32 mapping"
)]
fn copy_snapshot(mapping: &str) -> Result<Vec<u8>, ReadError> {
    use std::os::windows::io::FromRawHandle as _;

    let name = wide::wide(mapping.as_ref());
    // SAFETY: The name is NUL-terminated and remains live for the call.
    let handle = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr()) };
    if handle.is_null() {
        return Err(WinError::last("OpenFileMappingW").into());
    }
    // SAFETY: OpenFileMappingW returned a new handle owned only here.
    let mapping = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut header = [0; HEADER_LEN];
    copy_prefix(&mapping, &mut header)?;
    let mut bytes = vec![0; Hwinfo::snapshot_len(&header)?];
    copy_prefix(&mapping, &mut bytes)?;
    if !bytes.starts_with(&header) {
        return Err(ReadError::Incomplete);
    }
    Ok(bytes)
}

/// Ask Windows to copy from this process's read-only view. Even a publisher that ignores
/// the mutex cannot invalidate a Rust reference or make Rust dereference a faulting page.
#[expect(
    unsafe_code,
    reason = "only Win32 can map, validate and copy the shared pages"
)]
fn copy_prefix(mapping: &OwnedHandle, bytes: &mut [u8]) -> Result<(), ReadError> {
    // SAFETY: The handle is open. Windows checks the requested range against the mapping.
    let view = unsafe { MapViewOfFile(mapping.as_raw_handle(), FILE_MAP_READ, 0, 0, bytes.len()) };
    if view.Value.is_null() {
        return Err(WinError::last("MapViewOfFile").into());
    }
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: The view is live and info can receive exactly the supplied length.
    let queried = unsafe { VirtualQuery(view.Value, &raw mut info, size_of_val(&info)) };
    let result = if queried == size_of_val(&info)
        && info.BaseAddress == view.Value
        && info.Type == MEM_MAPPED
        && info.State == MEM_COMMIT
        && info.RegionSize >= bytes.len()
    {
        // SAFETY: The current process pseudo-handle needs no arguments or cleanup.
        let process = unsafe { GetCurrentProcess() };
        let mut copied = 0;
        // SAFETY: The entire source is in the queried region and Windows checks readability.
        // The destination is an independent writable slice of exactly this length.
        let ok = unsafe {
            ReadProcessMemory(
                process,
                view.Value,
                bytes.as_mut_ptr().cast(),
                bytes.len(),
                &raw mut copied,
            )
        };
        if ok == 0 {
            Err(WinError::last("ReadProcessMemory").into())
        } else if copied != bytes.len() {
            Err(ReadError::Incomplete)
        } else {
            Ok(())
        }
    } else {
        Err(ReadError::Incomplete)
    };
    // SAFETY: This is the original view and nothing retains a reference to it.
    if unsafe { UnmapViewOfFile(view) } == 0 {
        return Err(WinError::last("UnmapViewOfFile").into());
    }
    result
}

#[cfg(test)]
mod tests;
