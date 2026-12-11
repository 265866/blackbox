use std::fmt::{self, Display, Formatter};

/// A processor's signature, the `EAX` that `CPUID` leaf 1 returns: stepping, model, family and
/// their extended fields. It names the processor model and stepping, the same on every machine
/// with that part, so it is public model data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CpuSignature(u32);

impl CpuSignature {
    /// The signature in `eax`.
    #[must_use]
    pub fn new(eax: u32) -> Self {
        Self(eax)
    }

    /// The raw `EAX` value.
    #[must_use]
    pub fn raw(self) -> u32 {
        self.0
    }

    /// The family, with the extended family added when the base family is 15, as the Intel
    /// SDM and AMD APM both compute it.
    #[must_use]
    pub fn family(self) -> u32 {
        let base = (self.0 >> 8) & 0xf;
        if base == 0xf {
            base + ((self.0 >> 20) & 0xff)
        } else {
            base
        }
    }

    /// The model, with the extended model in its high nibble when the base family is 6 or 15.
    #[must_use]
    pub fn model(self) -> u32 {
        let base_family = (self.0 >> 8) & 0xf;
        let model = (self.0 >> 4) & 0xf;
        if base_family == 0x6 || base_family == 0xf {
            model | (((self.0 >> 16) & 0xf) << 4)
        } else {
            model
        }
    }

    /// The stepping.
    #[must_use]
    pub fn stepping(self) -> u32 {
        self.0 & 0xf
    }
}

impl Display for CpuSignature {
    /// The signature in uppercase hexadecimal without a prefix, such as `906ED`, as microcode
    /// file names and forum posts write it.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{:X}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::CpuSignature;

    #[test]
    fn family_model_and_stepping_follow_cpuid_rules() {
        let coffee_lake = CpuSignature::new(0x0009_06ed);
        assert_eq!(coffee_lake.to_string(), "906ED", "as forums write it");
        assert_eq!(coffee_lake.family(), 6, "family 6");
        assert_eq!(coffee_lake.model(), 0x9e, "extended model 9, model E");
        assert_eq!(coffee_lake.stepping(), 0xd, "stepping 13");
        let zen3 = CpuSignature::new(0x00a2_0f10);
        assert_eq!(zen3.family(), 0x19, "15 plus extended family 0xa");
        assert_eq!(zen3.model(), 0x21, "extended model 2, model 1");
        assert_eq!(zen3.stepping(), 0, "stepping 0");
        let old = CpuSignature::new(0x0000_0543);
        assert_eq!(old.family(), 5, "family 5");
        assert_eq!(old.model(), 4, "no extended model below family 6");
    }
}
