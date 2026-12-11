use std::fmt::{self, Display, Formatter};

/// A GUID as Windows and UEFI store it: a `u32`, two `u16`s and eight bytes, the first three
/// little-endian.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

impl Guid {
    /// The GUID with these fields, in the order `DEFINE_GUID` lists them.
    #[must_use]
    pub const fn from_fields(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4,
        }
    }

    /// The GUID stored in `bytes`.
    #[must_use]
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        let [d1a, d1b, d1c, d1d, d2a, d2b, d3a, d3b, data4 @ ..] = bytes;
        Self {
            data1: u32::from_le_bytes([d1a, d1b, d1c, d1d]),
            data2: u16::from_le_bytes([d2a, d2b]),
            data3: u16::from_le_bytes([d3a, d3b]),
            data4,
        }
    }

    /// Whether every byte is zero, which CPER uses for a GUID that isn't given.
    #[must_use]
    pub fn is_nil(&self) -> bool {
        *self == Self::from_bytes([0; 16])
    }
}

impl Display for Guid {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let [clock_high, clock_low, node @ ..] = self.data4;
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{clock_high:02x}{clock_low:02x}-",
            self.data1, self.data2, self.data3
        )?;
        for byte in node {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Guid;

    #[test]
    fn the_first_three_fields_are_little_endian() {
        let bytes = [
            0x01, 0x1d, 0x1e, 0x8a, 0xf9, 0x42, 0x57, 0x45, 0x9c, 0x33, 0x56, 0x5e, 0x5c, 0xc3,
            0xf7, 0xe8,
        ];
        let guid = Guid::from_bytes(bytes);
        assert_eq!(
            guid.to_string(),
            "8a1e1d01-42f9-4557-9c33-565e5cc3f7e8",
            "XPF_MCA_SECTION_GUID as cperguid.h writes it"
        );
        assert_eq!(
            guid,
            Guid::from_fields(
                0x8a1e_1d01,
                0x42f9,
                0x4557,
                [0x9c, 0x33, 0x56, 0x5e, 0x5c, 0xc3, 0xf7, 0xe8]
            ),
            "the same GUID from its fields"
        );
        assert!(!guid.is_nil(), "not nil");
        assert!(Guid::from_bytes([0; 16]).is_nil(), "nil");
    }
}
