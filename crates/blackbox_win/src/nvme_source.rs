use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::mem::offset_of;
use std::num::NonZeroU32;
use std::ptr;

use blackbox_core::{
    Channel, NVME_HEALTH_LOG_LEN, NvmeHealth, Source, SourceCadence, SourceError, SourceReport,
    SourceState,
};
use windows_sys::Win32::Storage::FileSystem::{
    BusTypeFileBackedVirtual, BusTypeUsb, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use windows_sys::Win32::Storage::Nvme::NVME_LOG_PAGE_HEALTH_INFO;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    IOCTL_STORAGE_QUERY_PROPERTY, NVMeDataTypeLogPage, PropertyStandardQuery, ProtocolTypeNvme,
    STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY, STORAGE_PROTOCOL_DATA_DESCRIPTOR,
    STORAGE_PROTOCOL_SPECIFIC_DATA, StorageDeviceProperty, StorageDeviceProtocolSpecificProperty,
};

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

/// The `IOCTL_STORAGE_QUERY_PROPERTY` buffer for the health log: the query going in, the
/// descriptor coming back, each followed by the protocol data, then the log page.
#[repr(C)]
struct HealthLogBuffer {
    head: HealthLogHead,
    log: [u8; NVME_HEALTH_LOG_LEN],
}

/// The start of a [`HealthLogBuffer`]: the query the driver reads, and the reply it writes in
/// the same place. Both start with two `u32`s, then the protocol data.
#[repr(C)]
union HealthLogHead {
    query: STORAGE_PROPERTY_QUERY,
    reply: STORAGE_PROTOCOL_DATA_DESCRIPTOR,
}

const _: () = assert!(
    offset_of!(STORAGE_PROPERTY_QUERY, AdditionalParameters)
        == offset_of!(STORAGE_PROTOCOL_DATA_DESCRIPTOR, ProtocolSpecificData),
    "the protocol data sits in the same place in the query and the reply"
);

/// The size of the buffer for the device descriptor and the strings after it.
const DESCRIPTOR_BUFFER_LEN: usize = 1024;

/// The drive's health log, or `None` when it doesn't answer, as a SATA or USB drive.
fn read_health(file: &File) -> Option<NvmeHealth> {
    let descriptor_len = u32::try_from(size_of::<STORAGE_PROTOCOL_DATA_DESCRIPTOR>()).ok()?;
    let protocol_len = u32::try_from(size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>()).ok()?;
    let log_len = u32::try_from(NVME_HEALTH_LOG_LEN).ok()?;
    let mut buffer = HealthLogBuffer {
        head: HealthLogHead {
            query: STORAGE_PROPERTY_QUERY {
                PropertyId: StorageDeviceProtocolSpecificProperty,
                QueryType: PropertyStandardQuery,
                AdditionalParameters: [0],
            },
        },
        log: [0; NVME_HEALTH_LOG_LEN],
    };
    buffer.head.reply.ProtocolSpecificData = STORAGE_PROTOCOL_SPECIFIC_DATA {
        ProtocolType: ProtocolTypeNvme,
        DataType: NVMeDataTypeLogPage.cast_unsigned(),
        ProtocolDataRequestValue: NVME_LOG_PAGE_HEALTH_INFO.cast_unsigned(),
        ProtocolDataOffset: protocol_len,
        ProtocolDataLength: log_len,
        ..STORAGE_PROTOCOL_SPECIFIC_DATA::default()
    };
    let returned = query(
        file,
        ptr::from_mut(&mut buffer).cast(),
        size_of_val(&buffer),
    )?;
    let reply = health_reply(&buffer);
    let data = reply.ProtocolSpecificData;
    let whole = returned >= size_of::<HealthLogBuffer>();
    (whole
        && reply.Version == descriptor_len
        && reply.Size == descriptor_len
        && data.ProtocolDataOffset == protocol_len
        && data.ProtocolDataLength >= log_len)
        .then(|| NvmeHealth::parse(&buffer.log).ok())
        .flatten()
}

/// The reply the driver wrote over the query in `buffer`.
#[expect(unsafe_code, reason = "the reply is read from a union")]
fn health_reply(buffer: &HealthLogBuffer) -> STORAGE_PROTOCOL_DATA_DESCRIPTOR {
    // SAFETY: Every field of the descriptor is an integer, so whatever bytes the query or the
    // driver left are a valid value.
    unsafe { buffer.head.reply }
}

/// The `IOCTL_STORAGE_QUERY_PROPERTY` buffer for the device descriptor: the query going in,
/// and the descriptor and the strings after it coming back.
#[repr(C)]
union DescriptorBuffer {
    query: STORAGE_PROPERTY_QUERY,
    reply: [u8; DESCRIPTOR_BUFFER_LEN],
}

/// The drive's product name.
fn product(file: &File) -> Option<String> {
    identity(file)?.product
}

/// A drive's model and firmware revision, from its device descriptor. The serial number,
/// which identifies the part, is left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DriveIdentity {
    /// The product name, such as `WD_BLACK SN770 2TB`.
    pub(crate) product: Option<String>,
    /// The firmware revision.
    pub(crate) revision: Option<String>,
    /// Whether it is on USB or is a virtual disk backed by a file, such as a mounted VHD.
    pub(crate) external: bool,
}

/// The model and firmware revision of the drive open as `file`, which needs no access rights.
pub(crate) fn identity(file: &File) -> Option<DriveIdentity> {
    let mut buffer = DescriptorBuffer {
        reply: [0; DESCRIPTOR_BUFFER_LEN],
    };
    buffer.query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let returned = query(
        file,
        ptr::from_mut(&mut buffer).cast(),
        size_of_val(&buffer),
    )?;
    let reply = descriptor_reply(&buffer).get(..returned)?;
    let text_at = |field: usize| -> Option<String> {
        let offset = u32::from_le_bytes(reply.get(field..field + 4)?.try_into().ok()?);
        let offset = usize::try_from(offset).ok().filter(|&offset| offset != 0)?;
        let text = reply.get(offset..)?;
        let end = text
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(text.len());
        let value = String::from_utf8_lossy(&text[..end]).trim().to_owned();
        (!value.is_empty()).then_some(value)
    };
    let bus = offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType);
    let bus = i32::from_le_bytes(reply.get(bus..bus + 4)?.try_into().ok()?);
    Some(DriveIdentity {
        product: text_at(offset_of!(STORAGE_DEVICE_DESCRIPTOR, ProductIdOffset)),
        revision: text_at(offset_of!(STORAGE_DEVICE_DESCRIPTOR, ProductRevisionOffset)),
        external: [BusTypeUsb, BusTypeFileBackedVirtual].contains(&bus),
    })
}

/// The bytes the driver wrote over the query in `buffer`. They are read as bytes, not as a
/// `STORAGE_DEVICE_DESCRIPTOR`, whose `bool` fields not every byte is a valid value of.
#[expect(unsafe_code, reason = "the reply is read from a union")]
fn descriptor_reply(buffer: &DescriptorBuffer) -> &[u8; DESCRIPTOR_BUFFER_LEN] {
    // SAFETY: Every byte pattern is a valid byte array.
    unsafe { &buffer.reply }
}

/// Sends `IOCTL_STORAGE_QUERY_PROPERTY` with the `len` bytes at `buffer` as input and output,
/// and returns the number of bytes the reply holds.
#[expect(unsafe_code, reason = "DeviceIoControl is a Win32 call")]
fn query(file: &File, buffer: *mut c_void, len: usize) -> Option<usize> {
    use std::os::windows::io::AsRawHandle as _;

    let len = u32::try_from(len).ok()?;
    let mut returned = 0;
    // SAFETY: The handle is the open drive, `buffer` is `len` writable bytes for both the
    // request and the reply, the call is synchronous, and `returned` is its output.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            buffer,
            len,
            buffer,
            len,
            &raw mut returned,
            ptr::null_mut(),
        )
    };
    (ok != 0).then(|| usize::try_from(returned).unwrap_or(0))
}
