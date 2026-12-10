use crate::nvme_health::NVME_HEALTH_LOG_LEN;

/// The buffers of the two `IOCTL_STORAGE_QUERY_PROPERTY` requests the `NVMe` source sends, laid
/// out as the Windows SDK's `ntddstor.h` defines them, and the parsing of their replies.
///
/// They work on a handle opened with no access rights, so they need no elevation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageQuery {
    /// `StorageDeviceProtocolSpecificProperty` for `NVMe` log page 02h, the SMART / Health
    /// Information log.
    NvmeHealthLog,
    /// `StorageDeviceProperty`, the `STORAGE_DEVICE_DESCRIPTOR` that names the drive's model.
    DeviceDescriptor,
}

/// The offset of `AdditionalParameters` in `STORAGE_PROPERTY_QUERY`, where the protocol data
/// starts.
const PROTOCOL_DATA_START: usize = 8;

/// `sizeof(STORAGE_PROTOCOL_SPECIFIC_DATA)`: ten `u32` fields.
const PROTOCOL_SPECIFIC_DATA_LEN: usize = 40;

/// `sizeof(STORAGE_PROTOCOL_DATA_DESCRIPTOR)`: `Version`, `Size` and the protocol data.
const PROTOCOL_DATA_DESCRIPTOR_LEN: usize = PROTOCOL_DATA_START + PROTOCOL_SPECIFIC_DATA_LEN;

/// The size of the buffer for the device descriptor and the strings after it.
const DESCRIPTOR_BUFFER_LEN: usize = 1024;

/// `StorageDeviceProperty`, `StorageDeviceProtocolSpecificProperty`, `PropertyStandardQuery`,
/// `ProtocolTypeNvme`, `NVMeDataTypeLogPage` and `NVME_LOG_PAGE_HEALTH_INFO`.
const STORAGE_DEVICE_PROPERTY: u32 = 0;
const STORAGE_DEVICE_PROTOCOL_SPECIFIC_PROPERTY: u32 = 50;
const PROPERTY_STANDARD_QUERY: u32 = 0;
const PROTOCOL_TYPE_NVME: u32 = 3;
const NVME_DATA_TYPE_LOG_PAGE: u32 = 2;
const NVME_LOG_PAGE_HEALTH_INFO: u32 = 2;

impl StorageQuery {
    /// The request, in a buffer large enough for the reply too, as the IOCTL reads its input
    /// and writes its output in the same buffer.
    #[must_use]
    pub fn request(self) -> Vec<u8> {
        match self {
            Self::NvmeHealthLog => {
                let mut buffer = vec![0; PROTOCOL_DATA_DESCRIPTOR_LEN + NVME_HEALTH_LOG_LEN];
                let fields = [
                    STORAGE_DEVICE_PROTOCOL_SPECIFIC_PROPERTY,
                    PROPERTY_STANDARD_QUERY,
                    PROTOCOL_TYPE_NVME,
                    NVME_DATA_TYPE_LOG_PAGE,
                    NVME_LOG_PAGE_HEALTH_INFO,
                    0,
                    u32::try_from(PROTOCOL_SPECIFIC_DATA_LEN).unwrap_or(u32::MAX),
                    u32::try_from(NVME_HEALTH_LOG_LEN).unwrap_or(u32::MAX),
                ];
                for (field, bytes) in fields.iter().zip(buffer.chunks_mut(4)) {
                    bytes.copy_from_slice(&field.to_le_bytes());
                }
                buffer
            }
            Self::DeviceDescriptor => {
                let mut buffer = vec![0; DESCRIPTOR_BUFFER_LEN];
                buffer[0..4].copy_from_slice(&STORAGE_DEVICE_PROPERTY.to_le_bytes());
                buffer[4..8].copy_from_slice(&PROPERTY_STANDARD_QUERY.to_le_bytes());
                buffer
            }
        }
    }

    /// The health log page in a reply of `returned` bytes, or `None` when the reply isn't one.
    #[must_use]
    pub fn health_log(reply: &[u8], returned: usize) -> Option<&[u8]> {
        let reply = reply.get(..returned)?;
        let field = |offset: usize| {
            let bytes = reply.get(offset..offset + 4)?;
            Some(u32::from_le_bytes(bytes.try_into().ok()?))
        };
        let descriptor_len = u32::try_from(PROTOCOL_DATA_DESCRIPTOR_LEN).ok()?;
        if field(0)? != descriptor_len || field(4)? != descriptor_len {
            return None;
        }
        let offset = usize::try_from(field(PROTOCOL_DATA_START + 16)?).ok()?;
        let len = usize::try_from(field(PROTOCOL_DATA_START + 20)?).ok()?;
        if len < NVME_HEALTH_LOG_LEN {
            return None;
        }
        let start = PROTOCOL_DATA_START.checked_add(offset)?;
        reply.get(start..start.checked_add(NVME_HEALTH_LOG_LEN)?)
    }

    /// The drive's product name in a device descriptor reply of `returned` bytes.
    #[must_use]
    pub fn product(reply: &[u8], returned: usize) -> Option<String> {
        let reply = reply.get(..returned)?;
        let offset =
            usize::try_from(u32::from_le_bytes(reply.get(16..20)?.try_into().ok()?)).ok()?;
        if offset == 0 {
            return None;
        }
        let text = reply.get(offset..)?;
        let end = text
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(text.len());
        let product = String::from_utf8_lossy(&text[..end]).trim().to_owned();
        (!product.is_empty()).then_some(product)
    }
}

#[cfg(test)]
mod tests {
    use super::StorageQuery;

    #[test]
    fn the_health_request_follows_the_sdk_layout() {
        let request = StorageQuery::NvmeHealthLog.request();
        assert_eq!(request.len(), 560, "descriptor and log page");
        let words: Vec<u32> = request[..32]
            .chunks(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("four bytes")))
            .collect();
        assert_eq!(
            words,
            [50, 0, 3, 2, 2, 0, 40, 512],
            "property, query type, protocol, data type, log page, sub-value, offset, length"
        );
    }

    #[test]
    fn the_health_log_is_found_after_the_descriptor() {
        let mut reply = StorageQuery::NvmeHealthLog.request();
        reply[0..4].copy_from_slice(&48_u32.to_le_bytes());
        reply[4..8].copy_from_slice(&48_u32.to_le_bytes());
        reply[48] = 0xaa;
        let log = StorageQuery::health_log(&reply, reply.len()).expect("a log");
        assert_eq!(log.len(), 512, "one page");
        assert_eq!(log[0], 0xaa, "starts after the descriptor");
        assert_eq!(StorageQuery::health_log(&reply, 100), None, "a short reply");
        reply[0] = 47;
        assert_eq!(
            StorageQuery::health_log(&reply, reply.len()),
            None,
            "another descriptor version"
        );
    }

    #[test]
    fn the_product_is_read_at_its_offset() {
        let mut reply = StorageQuery::DeviceDescriptor.request();
        reply[16..20].copy_from_slice(&64_u32.to_le_bytes());
        reply[64..80].copy_from_slice(b"Example SSD 1TB ");
        assert_eq!(
            StorageQuery::product(&reply, reply.len()).as_deref(),
            Some("Example SSD 1TB"),
            "trimmed at the first zero"
        );
        reply[16..20].fill(0);
        assert_eq!(
            StorageQuery::product(&reply, reply.len()),
            None,
            "no product"
        );
    }
}
