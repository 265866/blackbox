use std::fmt::{self, Display, Formatter};

use crate::decode::cper_error::CperError;
use crate::decode::fixed_layout::FixedLayout;

/// The size of the PCI Express error section, UEFI Appendix N.2.7.
const SECTION_LEN: usize = 208;

/// Where the device's Advanced Error Reporting extended capability starts in the section.
const ADVANCED_ERRORS_OFFSET: usize = 112;

/// The parts of the PCI Express error section, UEFI Appendix N.2.7,
/// `WHEA_PCIEXPRESS_ERROR_SECTION` in `cper.h`, that decoding needs. Each field is `None` when
/// its validation bit is clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcieErrorSection {
    /// `PortType`, `WHEA_PCIEXPRESS_DEVICE_TYPE`.
    pub port_type: Option<u32>,
    /// `DeviceId`.
    pub device_id: Option<PcieDeviceId>,
    /// The error status registers of the Advanced Error Reporting capability.
    pub advanced_errors: Option<PcieAdvancedErrors>,
}

/// The parts of `WHEA_PCIEXPRESS_DEVICE_ID` in `cper.h` that say which device it is and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcieDeviceId {
    /// `VendorID`.
    pub vendor_id: u16,
    /// `DeviceID`.
    pub device_id: u16,
    /// `FunctionNumber`.
    pub function_number: u8,
    /// `DeviceNumber`.
    pub device_number: u8,
    /// `Segment`.
    pub segment: u16,
    /// `PrimaryBusNumber`.
    pub primary_bus_number: u8,
}

/// The error status registers of the PCI Express Advanced Error Reporting extended capability,
/// at the offsets the PCI Express Base Specification gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcieAdvancedErrors {
    /// Uncorrectable Error Status, offset 04h.
    pub uncorrectable_error_status: u32,
    /// Correctable Error Status, offset 10h.
    pub correctable_error_status: u32,
}

impl PcieErrorSection {
    /// The section in `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` is shorter than the section's 208 bytes.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let layout = FixedLayout::try_new(bytes, SECTION_LEN, "PCIEXPRESS_ERROR_SECTION")?;
        let validation_bits = layout.u64(0)?;
        let valid = |bit: u32| validation_bits >> bit & 1 == 1;
        let device_id = if valid(3) {
            let device_segment_bus = layout.u32(32)?;
            Some(PcieDeviceId {
                vendor_id: layout.u16(24)?,
                device_id: layout.u16(26)?,
                function_number: layout.u8(31)?,
                device_number: layout.u8(32)?,
                segment: u16::try_from(device_segment_bus >> 8 & 0xffff).unwrap_or(u16::MAX),
                primary_bus_number: layout.u8(35)?,
            })
        } else {
            None
        };
        let advanced_errors = if valid(7) {
            Some(PcieAdvancedErrors {
                uncorrectable_error_status: layout.u32(ADVANCED_ERRORS_OFFSET + 0x04)?,
                correctable_error_status: layout.u32(ADVANCED_ERRORS_OFFSET + 0x10)?,
            })
        } else {
            None
        };
        Ok(Self {
            port_type: if valid(0) { Some(layout.u32(8)?) } else { None },
            device_id,
            advanced_errors,
        })
    }

    /// The name `cper.h` gives `PortType` in `WHEA_PCIEXPRESS_DEVICE_TYPE`, without its
    /// `WheaPciExpress` prefix, such as `RootPort`.
    #[must_use]
    pub fn port_type_name(&self) -> Option<String> {
        let name = match self.port_type? {
            0 => "Endpoint",
            1 => "LegacyEndpoint",
            4 => "RootPort",
            5 => "UpstreamSwitchPort",
            6 => "DownstreamSwitchPort",
            7 => "ToPciXBridge",
            8 => "PciXToExpressBridge",
            9 => "RootComplexIntegratedEndpoint",
            10 => "RootComplexEventCollector",
            other => return Some(format!("port type {other}")),
        };
        Some(name.to_owned())
    }
}

impl Display for PcieDeviceId {
    /// The vendor and device IDs, then the segment, bus, device and function, as
    /// `8086:1901 at 0000:00:01.0`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04x}:{:04x} at {:04x}:{:02x}:{:02x}.{}",
            self.vendor_id,
            self.device_id,
            self.segment,
            self.primary_bus_number,
            self.device_number,
            self.function_number
        )
    }
}
