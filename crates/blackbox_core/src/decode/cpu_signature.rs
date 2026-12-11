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

    /// The family: the base family in bits 11:8, plus the extended family in bits 27:20 when
    /// the base family is 0xF, as the Intel SDM's `CPUID` leaf 1 and AMD's APM both define it.
    #[must_use]
    pub fn family(self) -> u32 {
        let base = (self.0 >> 8) & 0xf;
        if base == 0xf {
            base + ((self.0 >> 20) & 0xff)
        } else {
            base
        }
    }

    /// The model: the base model in bits 7:4, with the extended model in bits 19:16 above it
    /// when the base family is 6 or 0xF.
    #[must_use]
    pub fn model(self) -> u32 {
        let base_family = (self.0 >> 8) & 0xf;
        let model = (self.0 >> 4) & 0xf;
        if base_family == 6 || base_family == 0xf {
            model | (((self.0 >> 16) & 0xf) << 4)
        } else {
            model
        }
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
    fn the_signature_prints_as_forums_write_it() {
        assert_eq!(
            CpuSignature::new(0x0009_06ed).to_string(),
            "906ED",
            "Coffee Lake"
        );
        assert_eq!(
            CpuSignature::new(0x00a2_0f10).to_string(),
            "A20F10",
            "Zen 3"
        );
    }

    #[test]
    fn family_and_model_add_the_extended_fields() {
        let coffee_lake = CpuSignature::new(0x0009_06ed);
        assert_eq!(coffee_lake.family(), 6, "Intel family 6");
        assert_eq!(coffee_lake.model(), 0x9e, "extended model 9, model E");
        let zen3 = CpuSignature::new(0x00a2_0f10);
        assert_eq!(zen3.family(), 0x19, "0xF plus extended family 0xA");
        assert_eq!(zen3.model(), 0x21, "Vermeer");
        let zen5 = CpuSignature::new(0x00b4_0f40);
        assert_eq!(zen5.family(), 0x1a, "0xF plus extended family 0xB");
        assert_eq!(zen5.model(), 0x44, "Granite Ridge");
        let pentium = CpuSignature::new(0x0000_0543);
        assert_eq!(pentium.family(), 5, "no extended family below 0xF");
        assert_eq!(pentium.model(), 4, "no extended model below family 6");
    }
}
