/// The CRC-32C (Castagnoli) of `bytes`, the checksum iSCSI, ext4 and Btrfs use.
pub(crate) fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &byte in bytes {
        let index = usize::from(crc.to_le_bytes()[0] ^ byte);
        crc = (crc >> 8) ^ TABLE[index];
    }
    !crc
}

/// The reflected polynomial 0x1EDC6F41.
const POLYNOMIAL: u32 = 0x82_f6_3b_78;

const TABLE: [u32; 256] = table();

const fn table() -> [u32; 256] {
    let mut table = [0_u32; 256];
    let mut index: u32 = 0;
    while index < 256 {
        let mut crc = index;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ POLYNOMIAL
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[index as usize] = crc;
        index += 1;
    }
    table
}

#[cfg(test)]
mod tests {
    use crate::ring::crc32c;

    #[test]
    fn matches_the_standard_check_value() {
        assert_eq!(
            crc32c::crc32c(b"123456789"),
            0xe3_06_92_83,
            "the CRC-32C check value"
        );
    }

    #[test]
    fn matches_the_rfc_3720_vectors() {
        assert_eq!(crc32c::crc32c(&[0; 32]), 0x8a_91_36_aa, "32 zero bytes");
        assert_eq!(
            crc32c::crc32c(&[0xff; 32]),
            0x62_a8_ab_43,
            "32 bytes of 0xff"
        );
    }
}
