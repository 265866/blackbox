use std::fmt::{self, Display, Formatter};

/// An AMD Scalable MCA bank's `MCA_IPID` register, which says which kind of unit the bank
/// belongs to, so no per-model table of banks is needed.
///
/// The fields are those AMD's processor programming references and Linux's `MCI_IPID_*`
/// masks define. `HardwareID` and `McaType` name the kind of unit and are the same on every
/// part of a family; `InstanceId` says which copy of the unit, such as which core or chiplet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SmcaIpid(u64);

impl SmcaIpid {
    /// The register holding `raw`.
    #[must_use]
    pub fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The register's value.
    #[must_use]
    pub fn raw(self) -> u64 {
        self.0
    }

    /// `HardwareID`, bits 43:32.
    #[must_use]
    pub fn hardware_id(self) -> u16 {
        u16::try_from(self.0 >> 32 & 0xfff).unwrap_or(u16::MAX)
    }

    /// `McaType`, bits 63:48.
    #[must_use]
    pub fn mca_type(self) -> u16 {
        u16::try_from(self.0 >> 48).unwrap_or(u16::MAX)
    }

    /// `InstanceId`, bits 31:0.
    #[must_use]
    pub fn instance_id(self) -> u32 {
        u32::try_from(self.0 & 0xffff_ffff).unwrap_or(u32::MAX)
    }
}

impl Display for SmcaIpid {
    /// The kind of unit, such as `HWID 0xB0 McaType 0x2`, without the instance.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "HWID {:#X} McaType {:#X}",
            self.hardware_id(),
            self.mca_type()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::SmcaIpid;

    #[test]
    fn the_fields_come_from_their_bits() {
        let ipid = SmcaIpid::new(0x0002_00b0_0010_0f00);
        assert_eq!(ipid.hardware_id(), 0xb0, "HWID");
        assert_eq!(ipid.mca_type(), 0x2, "McaType");
        assert_eq!(ipid.instance_id(), 0x0010_0f00, "instance");
        assert_eq!(ipid.to_string(), "HWID 0xB0 McaType 0x2", "display");
    }
}
