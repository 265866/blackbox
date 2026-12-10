use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::num::NonZeroU32;
use std::ptr;

use blackbox_core::{
    Channel, NvmeHealth, Source, SourceCadence, SourceError, SourceReport, SourceState,
    StorageQuery,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::IOCTL_STORAGE_QUERY_PROPERTY;

use crate::opened_source::OpenedSource;

const SOURCE: &str = "nvme";

/// The physical drive numbers probed for `NVMe` drives.
const MAX_DRIVES: u32 = 32;

/// Seconds between reads. Each read is an admin command to the drive that takes about 2.5 ms.
const EVERY_SECONDS: NonZeroU32 = NonZeroU32::new(10).expect("10 is not zero");

/// The SMART / Health Information log of every `NVMe` drive, read through the storage driver
/// with no access rights and no elevation: temperatures, spare, wear, unsafe shutdowns and
/// media errors.
#[derive(Debug)]
pub struct NvmeSource {
    drives: Vec<Drive>,
    channels: Vec<Channel>,
}

/// One drive and the names of its channels, in channel order from `offset`.
#[derive(Debug)]
struct Drive {
    file: File,
    offset: usize,
    names: Vec<&'static str>,
}

impl NvmeSource {
    /// Finds every drive that answers the health log query.
    #[must_use]
    pub fn open() -> OpenedSource<Self> {
        use std::os::windows::fs::OpenOptionsExt as _;

        let mut drives = Vec::new();
        let mut channels = Vec::new();
        let mut models = Vec::new();
        for number in 0..MAX_DRIVES {
            let Ok(file) = OpenOptions::new()
                .access_mode(0)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(format!(r"\\.\PhysicalDrive{number}"))
            else {
                continue;
            };
            let Some(health) = read_health(&file) else {
                continue;
            };
            let values = health.values();
            let offset = channels.len();
            for value in &values {
                channels.push(Channel::new(
                    &format!("nvme{number}.{}", value.name),
                    value.unit,
                    SOURCE,
                    value.prominence,
                ));
            }
            let model = product(&file).unwrap_or_else(|| "unknown model".to_owned());
            models.push(format!("PhysicalDrive{number}: {model}"));
            drives.push(Drive {
                file,
                offset,
                names: values.iter().map(|value| value.name).collect(),
            });
        }
        let report = |state| SourceReport {
            name: SOURCE.to_owned(),
            state,
            detail: models.join("; "),
        };
        if drives.is_empty() {
            return OpenedSource {
                source: None,
                report: report(SourceState::Absent {
                    reason: "no drive answers the NVMe health log query".to_owned(),
                }),
            };
        }
        let state = SourceState::Available {
            channels: u16::try_from(channels.len()).unwrap_or(u16::MAX),
        };
        OpenedSource {
            report: report(state),
            source: Some(Self { drives, channels }),
        }
    }
}

impl Source for NvmeSource {
    fn name(&self) -> &'static str {
        SOURCE
    }

    fn cadence(&self) -> SourceCadence {
        SourceCadence::Slow {
            every: EVERY_SECONDS,
        }
    }

    fn channels(&self) -> &[Channel] {
        &self.channels
    }

    fn sample(&mut self, values: &mut [Option<f64>]) -> Result<(), SourceError> {
        let mut any = false;
        for drive in &self.drives {
            let Some(health) = read_health(&drive.file) else {
                continue;
            };
            any = true;
            for value in health.values() {
                if let Some(position) = drive.names.iter().position(|&name| name == value.name)
                    && let Some(slot) = values.get_mut(drive.offset + position)
                {
                    *slot = Some(value.value);
                }
            }
        }
        if any {
            Ok(())
        } else {
            Err(SourceError::new(
                "no NVMe drive answered the health log query".to_owned(),
            ))
        }
    }
}

/// The drive's health log, or `None` when it doesn't answer, as a SATA or USB drive.
fn read_health(file: &File) -> Option<NvmeHealth> {
    let mut buffer = StorageQuery::NvmeHealthLog.request();
    let returned = query(file, &mut buffer)?;
    NvmeHealth::parse(StorageQuery::health_log(&buffer, returned)?).ok()
}

/// The drive's product name.
fn product(file: &File) -> Option<String> {
    let mut buffer = StorageQuery::DeviceDescriptor.request();
    let returned = query(file, &mut buffer)?;
    StorageQuery::product(&buffer, returned)
}

/// Sends `IOCTL_STORAGE_QUERY_PROPERTY` with `buffer` as input and output, and returns the
/// number of bytes the reply holds.
#[expect(unsafe_code, reason = "DeviceIoControl is a Win32 call")]
fn query(file: &File, buffer: &mut [u8]) -> Option<usize> {
    use std::os::windows::io::AsRawHandle as _;

    let len = u32::try_from(buffer.len()).ok()?;
    let pointer = buffer.as_mut_ptr().cast::<c_void>();
    let mut returned = 0;
    // SAFETY: The handle is the open drive, the buffer is `len` bytes for both the request
    // and the reply, the call is synchronous, and `returned` is its output.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            pointer,
            len,
            pointer,
            len,
            &raw mut returned,
            ptr::null_mut(),
        )
    };
    (ok != 0).then(|| usize::try_from(returned).unwrap_or(0))
}
