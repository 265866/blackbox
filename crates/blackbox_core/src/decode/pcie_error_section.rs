use crate::decode::cper_error::CperError;
use crate::decode::fixed_layout::FixedLayout;
use crate::decode::json::{Json, JsonObject};

/// The size of the PCI Express error section, UEFI Appendix N.2.7.
const SECTION_LEN: usize = 208;

/// Where the device's Advanced Error Reporting extended capability starts in the section.
const ADVANCED_ERRORS_OFFSET: usize = 112;

/// The PCI Express error section, UEFI Appendix N.2.7, `WHEA_PCIEXPRESS_ERROR_SECTION` in
/// `cper.h`. Each field is `None` when its validation bit is clear.
///
/// `DeviceSerialNumber` is read only to say whether it was given, since a serial number
/// identifies the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcieErrorSection {
    /// `ValidationBits`.
    pub validation_bits: u64,
    /// `PortType`, `WHEA_PCIEXPRESS_DEVICE_TYPE`.
    pub port_type: Option<u32>,
    /// `Version`: the minor version in the low byte, the major in the next.
    pub version: Option<u32>,
    /// `CommandStatus`: the command register in the low 16 bits, the status register above.
    pub command_status: Option<u32>,
    /// `DeviceId`.
    pub device_id: Option<PcieDeviceId>,
    /// Whether `DeviceSerialNumber` was given.
    pub device_serial_number_valid: bool,
    /// `BridgeControlStatus`.
    pub bridge_control_status: Option<u32>,
    /// The error registers of the Advanced Error Reporting capability.
    pub advanced_errors: Option<PcieAdvancedErrors>,
}

/// `WHEA_PCIEXPRESS_DEVICE_ID` in `cper.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcieDeviceId {
    /// `VendorID`.
    pub vendor_id: u16,
    /// `DeviceID`.
    pub device_id: u16,
    /// `ClassCode`, 24 bits.
    pub class_code: u32,
    /// `FunctionNumber`.
    pub function_number: u8,
    /// `DeviceNumber`.
    pub device_number: u8,
    /// `Segment`.
    pub segment: u16,
    /// `PrimaryBusNumber`.
    pub primary_bus_number: u8,
    /// `SecondaryBusNumber`.
    pub secondary_bus_number: u8,
    /// `SlotNumber`, 13 bits.
    pub slot_number: u16,
}

/// The error registers of the PCI Express Advanced Error Reporting extended capability, at
/// the offsets the PCI Express Base Specification gives them. The header log is left out,
/// since it holds the addresses of the failed request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcieAdvancedErrors {
    /// Uncorrectable Error Status, offset 04h.
    pub uncorrectable_error_status: u32,
    /// Uncorrectable Error Mask, offset 08h.
    pub uncorrectable_error_mask: u32,
    /// Uncorrectable Error Severity, offset 0Ch.
    pub uncorrectable_error_severity: u32,
    /// Correctable Error Status, offset 10h.
    pub correctable_error_status: u32,
    /// Correctable Error Mask, offset 14h.
    pub correctable_error_mask: u32,
    /// Advanced Error Capabilities and Control, offset 18h.
    pub capabilities_and_control: u32,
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
        let long = |bit: u32, offset: usize| -> Result<Option<u32>, CperError> {
            Ok(if valid(bit) {
                Some(layout.u32(offset)?)
            } else {
                None
            })
        };
        let device_id = if valid(3) {
            let class_function = layout.u32(28)?;
            let device_segment_bus = layout.u32(32)?;
            let secondary_slot = layout.u32(36)?;
            Some(PcieDeviceId {
                vendor_id: layout.u16(24)?,
                device_id: layout.u16(26)?,
                class_code: class_function & 0x00ff_ffff,
                function_number: layout.u8(31)?,
                device_number: layout.u8(32)?,
                segment: u16::try_from(device_segment_bus >> 8 & 0xffff).unwrap_or(u16::MAX),
                primary_bus_number: layout.u8(35)?,
                secondary_bus_number: layout.u8(36)?,
                slot_number: u16::try_from(secondary_slot >> 11 & 0x1fff).unwrap_or(u16::MAX),
            })
        } else {
            None
        };
        let advanced_errors = if valid(7) {
            Some(PcieAdvancedErrors {
                uncorrectable_error_status: layout.u32(ADVANCED_ERRORS_OFFSET + 0x04)?,
                uncorrectable_error_mask: layout.u32(ADVANCED_ERRORS_OFFSET + 0x08)?,
                uncorrectable_error_severity: layout.u32(ADVANCED_ERRORS_OFFSET + 0x0c)?,
                correctable_error_status: layout.u32(ADVANCED_ERRORS_OFFSET + 0x10)?,
                correctable_error_mask: layout.u32(ADVANCED_ERRORS_OFFSET + 0x14)?,
                capabilities_and_control: layout.u32(ADVANCED_ERRORS_OFFSET + 0x18)?,
            })
        } else {
            None
        };
        Ok(Self {
            validation_bits,
            port_type: long(0, 8)?,
            version: long(1, 12)?,
            command_status: long(2, 16)?,
            device_id,
            device_serial_number_valid: valid(4),
            bridge_control_status: long(5, 48)?,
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

    /// The section as JSON.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let long = |value: Option<u32>| Json::optional(value, |value| Json::hex(u64::from(value)));
        JsonObject::new()
            .with("ValidationBits", Json::hex(self.validation_bits))
            .with(
                "PortType",
                Json::optional(self.port_type, |value| Json::number(u64::from(value))),
            )
            .with(
                "PortTypeName",
                Json::optional(self.port_type_name().as_deref(), Json::text),
            )
            .with("Version", long(self.version))
            .with("CommandStatus", long(self.command_status))
            .with(
                "DeviceId",
                Json::optional(self.device_id, |id| {
                    JsonObject::new()
                        .with("VendorID", Json::hex(u64::from(id.vendor_id)))
                        .with("DeviceID", Json::hex(u64::from(id.device_id)))
                        .with("ClassCode", Json::hex(u64::from(id.class_code)))
                        .with("Segment", Json::number(u64::from(id.segment)))
                        .with(
                            "PrimaryBusNumber",
                            Json::number(u64::from(id.primary_bus_number)),
                        )
                        .with("DeviceNumber", Json::number(u64::from(id.device_number)))
                        .with(
                            "FunctionNumber",
                            Json::number(u64::from(id.function_number)),
                        )
                        .with(
                            "SecondaryBusNumber",
                            Json::number(u64::from(id.secondary_bus_number)),
                        )
                        .with("SlotNumber", Json::number(u64::from(id.slot_number)))
                        .build()
                }),
            )
            .with(
                "DeviceSerialNumberValid",
                Json::Bool(self.device_serial_number_valid),
            )
            .with("BridgeControlStatus", long(self.bridge_control_status))
            .with(
                "AdvancedErrorReporting",
                Json::optional(self.advanced_errors, |errors| {
                    JsonObject::new()
                        .with(
                            "UncorrectableErrorStatus",
                            Json::hex(u64::from(errors.uncorrectable_error_status)),
                        )
                        .with(
                            "UncorrectableErrorMask",
                            Json::hex(u64::from(errors.uncorrectable_error_mask)),
                        )
                        .with(
                            "UncorrectableErrorSeverity",
                            Json::hex(u64::from(errors.uncorrectable_error_severity)),
                        )
                        .with(
                            "CorrectableErrorStatus",
                            Json::hex(u64::from(errors.correctable_error_status)),
                        )
                        .with(
                            "CorrectableErrorMask",
                            Json::hex(u64::from(errors.correctable_error_mask)),
                        )
                        .with(
                            "CapabilitiesAndControl",
                            Json::hex(u64::from(errors.capabilities_and_control)),
                        )
                        .build()
                }),
            )
            .build()
    }
}
