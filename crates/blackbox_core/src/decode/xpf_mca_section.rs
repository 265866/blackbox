use crate::decode::cper_error::CperError;
use crate::decode::cpu_vendor::CpuVendor;
use crate::decode::fixed_layout::FixedLayout;
use crate::decode::mci_status::MciStatus;
use crate::decode::smca_ipid::SmcaIpid;

/// The part of `WHEA_XPF_MCA_SECTION` every version has, through `GlobalCapability`.
const VERSION_2_LEN: usize = 272;

/// The parts of Microsoft's machine check section, `WHEA_XPF_MCA_SECTION` in `cper.h`, that
/// decoding needs. Windows writes it for every machine check on x86. Its layout comes from
/// `cper.h`, which packs it to 1-byte alignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XpfMcaSection {
    /// `CpuVendor`.
    pub cpu_vendor: CpuVendor,
    /// `BankNumber`.
    pub bank_number: u32,
    /// `Status`, the bank's `MCi_STATUS`.
    pub status: MciStatus,
    /// `ApicId`.
    pub apic_id: u32,
    /// The first two of `ExtendedRegisters`, which on an AMD Scalable MCA processor are
    /// `MCA_IPID` and `MCA_SYND`.
    pub extended_registers: [u64; 2],
}

impl XpfMcaSection {
    /// The section in `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an error when `bytes` is shorter than the 272 bytes every version has.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, CperError> {
        let layout = FixedLayout::try_new(bytes, VERSION_2_LEN, "XPF_MCA_SECTION")?;
        Ok(Self {
            cpu_vendor: CpuVendor::from_whea(layout.u32(4)?),
            bank_number: layout.u32(36)?,
            status: MciStatus::new(layout.u64(40)?),
            apic_id: layout.u32(68)?,
            extended_registers: [layout.u64(72)?, layout.u64(80)?],
        })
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
}
