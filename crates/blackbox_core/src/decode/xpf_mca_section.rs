use crate::decode::cper_error::CperError;
use crate::decode::cpu_vendor::CpuVendor;
use crate::decode::fixed_layout::FixedLayout;
use crate::decode::json::{Json, JsonObject};
use crate::decode::mci_status::MciStatus;
use crate::decode::smca_ipid::SmcaIpid;

/// The part of `WHEA_XPF_MCA_SECTION` every version has, through `GlobalCapability`.
const VERSION_2_LEN: usize = 272;

/// The size through version 3's `RecoveryInfo`.
const VERSION_3_LEN: usize = 292;

/// The size through version 4's extra banks.
const VERSION_4_LEN: usize = 1192;

/// `WHEA_XPF_MCA_EXTREG_MAX_COUNT`.
const EXTENDED_REGISTERS: usize = 24;

/// `WHEA_XPF_MCA_EXBANK_COUNT`.
const EXTRA_BANKS: usize = 32;

/// Microsoft's machine check section, `WHEA_XPF_MCA_SECTION` in `cper.h`, which Windows
/// writes for every machine check on x86. Its layout comes from `cper.h`, which packs it to
/// 1-byte alignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XpfMcaSection {
    /// `VersionNumber`: 2, 3 or 4.
    pub version_number: u32,
    /// `CpuVendor`.
    pub cpu_vendor: CpuVendor,
    /// `Timestamp`, as Windows recorded it.
    pub timestamp: u64,
    /// `ProcessorNumber`: the logical processor that reported the error.
    pub processor_number: u32,
    /// `GlobalStatus`, the `IA32_MCG_STATUS` register.
    pub global_status: u64,
    /// `InstructionPointer`.
    pub instruction_pointer: u64,
    /// `BankNumber`.
    pub bank_number: u32,
    /// `Status`, the bank's `MCi_STATUS`.
    pub status: MciStatus,
    /// `Address`, the bank's `MCi_ADDR`.
    pub address: u64,
    /// `Misc`, the bank's `MCi_MISC`.
    pub misc: u64,
    /// `ExtendedRegisterCount`.
    pub extended_register_count: u32,
    /// `ApicId`.
    pub apic_id: u32,
    /// `ExtendedRegisters`, all 24; on AMD the first ten are `IPID`, `SYND`, `CONFIG`,
    /// `DESTAT`, `DEADDR`, `MISC1` to `MISC4` and `RasCap`.
    pub extended_registers: [u64; EXTENDED_REGISTERS],
    /// `GlobalCapability`, the `IA32_MCG_CAP` register.
    pub global_capability: u64,
    /// Version 3's `RecoveryInfo`.
    pub recovery_info: Option<XpfRecoveryInfo>,
    /// Version 4's extra banks, `ExBankCount` of them.
    pub extra_banks: Vec<McaBank>,
}

/// `XPF_RECOVERY_INFO` in `cper.h`: what Windows tried after an uncorrected error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XpfRecoveryInfo {
    /// `FailureReason`, a set of bits.
    pub failure_reason: u32,
    /// `Action`, a set of bits.
    pub action: u32,
    /// `ActionRequired`.
    pub action_required: bool,
    /// `RecoverySucceeded`.
    pub recovery_succeeded: bool,
    /// `RecoveryKernel`.
    pub recovery_kernel: bool,
}

/// One of version 4's extra banks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McaBank {
    /// `BankNumberEx`.
    pub bank_number: u32,
    /// `StatusEx`.
    pub status: MciStatus,
    /// `AddressEx`.
    pub address: u64,
    /// `MiscEx`.
    pub misc: u64,
}

impl XpfMcaSection {
    /// The section in `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` is shorter than the layout its version has, or a count
    /// is past what the layout holds.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let part = "XPF_MCA_SECTION";
        let base = FixedLayout::try_new(bytes, VERSION_2_LEN, part)?;
        let version_number = base.u32(0)?;
        let needed = match version_number {
            0..=2 => VERSION_2_LEN,
            3 => VERSION_3_LEN,
            _ => VERSION_4_LEN,
        };
        let layout = FixedLayout::try_new(bytes, needed, part)?;
        let extended_register_count = layout.u32(64)?;
        if usize::try_from(extended_register_count).map_or(true, |count| count > EXTENDED_REGISTERS)
        {
            return Err(CperError::Count {
                part,
                field: "ExtendedRegisterCount",
                count: u64::from(extended_register_count),
                max: EXTENDED_REGISTERS as u64,
            });
        }
        let mut extended_registers = [0; EXTENDED_REGISTERS];
        for (index, register) in extended_registers.iter_mut().enumerate() {
            *register = layout.u64(72 + 8 * index)?;
        }
        let recovery_info = if version_number >= 3 {
            Some(XpfRecoveryInfo {
                failure_reason: layout.u32(272)?,
                action: layout.u32(276)?,
                action_required: layout.u8(280)? != 0,
                recovery_succeeded: layout.u8(281)? != 0,
                recovery_kernel: layout.u8(282)? != 0,
            })
        } else {
            None
        };
        let extra_banks = if version_number >= 4 {
            Self::extra_banks(&layout)?
        } else {
            Vec::new()
        };
        Ok(Self {
            version_number,
            cpu_vendor: CpuVendor::from_whea(layout.u32(4)?),
            timestamp: layout.u64(8)?,
            processor_number: layout.u32(16)?,
            global_status: layout.u64(20)?,
            instruction_pointer: layout.u64(28)?,
            bank_number: layout.u32(36)?,
            status: MciStatus::new(layout.u64(40)?),
            address: layout.u64(48)?,
            misc: layout.u64(56)?,
            extended_register_count,
            apic_id: layout.u32(68)?,
            extended_registers,
            global_capability: layout.u64(264)?,
            recovery_info,
            extra_banks,
        })
    }

    /// Version 4's `ExBankCount` banks, from their four parallel arrays.
    fn extra_banks(layout: &FixedLayout<'_>) -> Result<Vec<McaBank>, CperError> {
        let count = layout.u32(292)?;
        let len = usize::try_from(count).unwrap_or(usize::MAX);
        if len > EXTRA_BANKS {
            return Err(CperError::Count {
                part: "XPF_MCA_SECTION",
                field: "ExBankCount",
                count: u64::from(count),
                max: EXTRA_BANKS as u64,
            });
        }
        let mut banks = Vec::with_capacity(len);
        for index in 0..len {
            banks.push(McaBank {
                bank_number: layout.u32(296 + 4 * index)?,
                status: MciStatus::new(layout.u64(424 + 8 * index)?),
                address: layout.u64(680 + 8 * index)?,
                misc: layout.u64(936 + 8 * index)?,
            });
        }
        Ok(banks)
    }

    /// AMD's `MCA_IPID`, the first extended register, on an AMD processor that recorded one.
    /// Only Scalable MCA processors have it, so a zero means there is none.
    #[must_use]
    pub fn smca_ipid(&self) -> Option<SmcaIpid> {
        let ipid = self.extended_registers[0];
        (self.cpu_vendor == CpuVendor::Amd && ipid != 0).then_some(SmcaIpid::new(ipid))
    }

    /// AMD's `MCA_SYND`, the second extended register, when there is an IPID.
    #[must_use]
    pub fn smca_synd(&self) -> Option<u64> {
        self.smca_ipid().map(|_| self.extended_registers[1])
    }

    /// The section as JSON, with the status decoded.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let vendor = self.cpu_vendor;
        let used = usize::try_from(self.extended_register_count).unwrap_or(0);
        JsonObject::new()
            .with(
                "VersionNumber",
                Json::number(u64::from(self.version_number)),
            )
            .with("CpuVendor", Json::text(&vendor.to_string()))
            .with("Timestamp", Json::hex(self.timestamp))
            .with(
                "ProcessorNumber",
                Json::number(u64::from(self.processor_number)),
            )
            .with("GlobalStatus", Json::hex(self.global_status))
            .with("InstructionPointer", Json::hex(self.instruction_pointer))
            .with("BankNumber", Json::number(u64::from(self.bank_number)))
            .with("Status", status_json(self.status, vendor))
            .with("Address", Json::hex(self.address))
            .with("Misc", Json::hex(self.misc))
            .with(
                "ExtendedRegisterCount",
                Json::number(u64::from(self.extended_register_count)),
            )
            .with("ApicId", Json::number(u64::from(self.apic_id)))
            .with(
                "ExtendedRegisters",
                Json::array(
                    self.extended_registers.iter().take(used).copied(),
                    Json::hex,
                ),
            )
            .with(
                "SmcaIpid",
                Json::optional(self.smca_ipid(), |ipid| {
                    JsonObject::new()
                        .with("IPID", Json::hex(ipid.raw()))
                        .with("HardwareID", Json::hex(u64::from(ipid.hardware_id())))
                        .with("McaType", Json::hex(u64::from(ipid.mca_type())))
                        .with("InstanceId", Json::hex(u64::from(ipid.instance_id())))
                        .build()
                }),
            )
            .with("SmcaSynd", Json::optional(self.smca_synd(), Json::hex))
            .with("GlobalCapability", Json::hex(self.global_capability))
            .with(
                "RecoveryInfo",
                Json::optional(self.recovery_info, |info| {
                    JsonObject::new()
                        .with("FailureReason", Json::hex(u64::from(info.failure_reason)))
                        .with("Action", Json::hex(u64::from(info.action)))
                        .with("ActionRequired", Json::Bool(info.action_required))
                        .with("RecoverySucceeded", Json::Bool(info.recovery_succeeded))
                        .with("RecoveryKernel", Json::Bool(info.recovery_kernel))
                        .build()
                }),
            )
            .with(
                "ExtraBanks",
                Json::array(&self.extra_banks, |bank| {
                    JsonObject::new()
                        .with("BankNumber", Json::number(u64::from(bank.bank_number)))
                        .with("Status", status_json(bank.status, vendor))
                        .with("Address", Json::hex(bank.address))
                        .with("Misc", Json::hex(bank.misc))
                        .build()
                }),
            )
            .build()
    }
}

/// `status` as JSON: the raw value and its decoded fields.
pub(crate) fn status_json(status: MciStatus, vendor: CpuVendor) -> Json {
    let mut object = JsonObject::new()
        .with("raw", Json::text(&status.to_string()))
        .with("severity", Json::text(&status.severity(vendor).to_string()))
        .with("flags", Json::array(status.flags(vendor), Json::text))
        .with("MCACOD", Json::hex(u64::from(status.mca_error_code())))
        .with(
            "MCACOD_decoded",
            Json::text(&status.error_code().to_string()),
        )
        .with(
            "MSCOD",
            Json::hex(u64::from(status.model_specific_error_code())),
        );
    object = match vendor {
        CpuVendor::Intel => object.with(
            "CorrectedErrorCount",
            Json::number(u64::from(status.corrected_error_count())),
        ),
        CpuVendor::Amd => object.with("XEC", Json::hex(u64::from(status.extended_error_code()))),
        CpuVendor::Other(_) => object,
    };
    object.build()
}
