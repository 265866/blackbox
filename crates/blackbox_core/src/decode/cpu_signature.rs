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
}
