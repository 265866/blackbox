use std::fmt::{self, Display, Formatter};

/// The architectural MCA error code in bits 15:0 of `MCi_STATUS`, decoded by the encoding in
/// the Intel SDM, Volume 3B, "Interpreting the MCA Error Codes". AMD's APM, Volume 2, uses the
/// same encoding for these bits.
///
/// The simple codes are exact values. A compound code names a class (TLB, memory controller,
/// cache hierarchy, extended memory, bus and interconnect) and sub-fields, each named by the
/// SDM's own mnemonic. Bit 12 of a compound code is the correction report filtering bit, which
/// leaves the class unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McaErrorCode {
    /// `0000 0000 0000 0000`: no error has been reported to this bank.
    NoError,
    /// `0000 0000 0000 0001`: an error the processor didn't classify.
    Unclassified,
    /// `0000 0000 0000 0010`: a parity error in the microcode ROM.
    MicrocodeRomParity,
    /// `0000 0000 0000 0011`: the `BINIT#` of another processor caused this one to enter
    /// machine check.
    External,
    /// `0000 0000 0000 0100`: a functional redundancy check master/slave error.
    FunctionalRedundancyCheck,
    /// `0000 0000 0000 0101`: a parity error in an internal structure.
    InternalParity,
    /// `0000 0000 0000 0110`: an SMM handler code access violation.
    SmmHandlerCodeAccessViolation,
    /// `0000 0100 0000 0000`: an internal timer error.
    InternalTimer,
    /// `0000 1110 0000 1011`: an I/O error.
    Io,
    /// `0000 01xx xxxx xxxx` with an `x` set: an internal error the processor didn't classify.
    InternalUnclassified,
    /// `000F 0000 0000 11LL`: a cache hierarchy error with no other detail.
    GenericCacheHierarchy {
        /// `LL`, the level.
        level: u8,
    },
    /// `000F 0000 0001 TTLL`: a TLB error.
    Tlb {
        /// `TT`, the transaction type.
        transaction: u8,
        /// `LL`, the level.
        level: u8,
    },
    /// `000F 0000 1MMM CCCC`: a memory controller error.
    MemoryController {
        /// `MMM`, the memory transaction.
        operation: u8,
        /// `CCCC`, the channel; 15 means not specified.
        channel: u8,
    },
    /// `000F 0010 1MMM CCCC`: an extended memory error, such as one in memory used as a cache.
    ExtendedMemory {
        /// `MMM`, the memory transaction.
        operation: u8,
        /// `CCCC`, the channel; 15 means not specified.
        channel: u8,
    },
    /// `000F 0001 RRRR TTLL`: a cache hierarchy error.
    CacheHierarchy {
        /// `RRRR`, the request.
        request: u8,
        /// `TT`, the transaction type.
        transaction: u8,
        /// `LL`, the level.
        level: u8,
    },
    /// `000F 1PPT RRRR IILL`: a bus or interconnect error.
    BusInterconnect {
        /// `PP`, how the processor participated.
        participation: u8,
        /// `T`, whether the request timed out.
        timeout: bool,
        /// `RRRR`, the request.
        request: u8,
        /// `II`, the address space.
        address_space: u8,
        /// `LL`, the level.
        level: u8,
    },
    /// A code that matches no encoding the SDM defines.
    Other(u16),
}

impl McaErrorCode {
    /// The decoding of `code`, the low 16 bits of `MCi_STATUS`.
    #[must_use]
    pub fn decode(code: u16) -> Self {
        let simple = match code {
            0x0000 => Some(Self::NoError),
            0x0001 => Some(Self::Unclassified),
            0x0002 => Some(Self::MicrocodeRomParity),
            0x0003 => Some(Self::External),
            0x0004 => Some(Self::FunctionalRedundancyCheck),
            0x0005 => Some(Self::InternalParity),
            0x0006 => Some(Self::SmmHandlerCodeAccessViolation),
            0x0400 => Some(Self::InternalTimer),
            0x0e0b => Some(Self::Io),
            _ if code & 0xfc00 == 0x0400 => Some(Self::InternalUnclassified),
            _ => None,
        };
        if let Some(simple) = simple {
            return simple;
        }
        let compound = code & !0x1000;
        let level = low_bits(compound, 0, 2);
        let transaction = low_bits(compound, 2, 2);
        let request = low_bits(compound, 4, 4);
        if compound & 0xf800 == 0x0800 {
            Self::BusInterconnect {
                participation: low_bits(compound, 9, 2),
                timeout: compound & 0x0100 != 0,
                request,
                address_space: transaction,
                level,
            }
        } else if compound & 0xff00 == 0x0100 {
            Self::CacheHierarchy {
                request,
                transaction,
                level,
            }
        } else if compound & 0xff80 == 0x0080 {
            Self::MemoryController {
                operation: low_bits(compound, 4, 3),
                channel: low_bits(compound, 0, 4),
            }
        } else if compound & 0xff80 == 0x0280 {
            Self::ExtendedMemory {
                operation: low_bits(compound, 4, 3),
                channel: low_bits(compound, 0, 4),
            }
        } else if compound & 0xfff0 == 0x0010 {
            Self::Tlb { transaction, level }
        } else if compound & 0xfffc == 0x000c {
            Self::GenericCacheHierarchy { level }
        } else {
            Self::Other(code)
        }
    }

    /// The class of error, such as `Internal parity error` or `Cache hierarchy error`, worded
    /// as the SDM names the code or its class.
    #[must_use]
    pub fn class(self) -> String {
        match self {
            Self::NoError => "No error".to_owned(),
            Self::Unclassified => "Unclassified error".to_owned(),
            Self::MicrocodeRomParity => "Microcode ROM parity error".to_owned(),
            Self::External => "External error".to_owned(),
            Self::FunctionalRedundancyCheck => "FRC error".to_owned(),
            Self::InternalParity => "Internal parity error".to_owned(),
            Self::SmmHandlerCodeAccessViolation => "SMM handler code access violation".to_owned(),
            Self::InternalTimer => "Internal timer error".to_owned(),
            Self::Io => "I/O error".to_owned(),
            Self::InternalUnclassified => "Internal unclassified error".to_owned(),
            Self::GenericCacheHierarchy { .. } => "Generic cache hierarchy error".to_owned(),
            Self::Tlb { .. } => "TLB error".to_owned(),
            Self::MemoryController { .. } => "Memory controller error".to_owned(),
            Self::ExtendedMemory { .. } => "Extended memory error".to_owned(),
            Self::CacheHierarchy { .. } => "Cache hierarchy error".to_owned(),
            Self::BusInterconnect { .. } => "Bus/interconnect error".to_owned(),
            Self::Other(code) => format!("MCA error code {code:#06x}"),
        }
    }
}

impl Display for McaErrorCode {
    /// The class, then a compound code's sub-fields by their SDM mnemonics, such as
    /// `Cache hierarchy error (L1 D DRD)`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.class())?;
        match *self {
            Self::GenericCacheHierarchy { level } => write!(f, " ({})", level_name(level)),
            Self::Tlb { transaction, level } => write!(
                f,
                " ({} {})",
                level_name(level),
                transaction_name(transaction)
            ),
            Self::MemoryController { operation, channel }
            | Self::ExtendedMemory { operation, channel } => {
                write!(f, " ({}, ", memory_operation_name(operation))?;
                if channel == 0xf {
                    f.write_str("channel not specified)")
                } else {
                    write!(f, "channel {channel})")
                }
            }
            Self::CacheHierarchy {
                request,
                transaction,
                level,
            } => write!(
                f,
                " ({} {} {})",
                level_name(level),
                transaction_name(transaction),
                request_name(request)
            ),
            Self::BusInterconnect {
                participation,
                timeout,
                request,
                address_space,
                level,
            } => write!(
                f,
                " ({} {} {} {} {})",
                level_name(level),
                participation_name(participation),
                request_name(request),
                address_space_name(address_space),
                if timeout { "TIMEOUT" } else { "NOTIMEOUT" }
            ),
            Self::NoError
            | Self::Unclassified
            | Self::MicrocodeRomParity
            | Self::External
            | Self::FunctionalRedundancyCheck
            | Self::InternalParity
            | Self::SmmHandlerCodeAccessViolation
            | Self::InternalTimer
            | Self::Io
            | Self::InternalUnclassified
            | Self::Other(_) => Ok(()),
        }
    }
}

/// `width` bits of `code` from bit `shift`, which fit in a byte for every field here.
fn low_bits(code: u16, shift: u32, width: u32) -> u8 {
    let mask = (1_u16 << width) - 1;
    u8::try_from((code >> shift) & mask).unwrap_or(u8::MAX)
}

/// The SDM mnemonic for `LL`.
fn level_name(level: u8) -> &'static str {
    match level {
        0 => "L0",
        1 => "L1",
        2 => "L2",
        _ => "LG",
    }
}

/// The SDM mnemonic for `TT`.
fn transaction_name(transaction: u8) -> &'static str {
    match transaction {
        0 => "I",
        1 => "D",
        2 => "G",
        _ => "TT-reserved",
    }
}

/// The SDM mnemonic for `RRRR`.
fn request_name(request: u8) -> &'static str {
    match request {
        0 => "ERR",
        1 => "RD",
        2 => "WR",
        3 => "DRD",
        4 => "DWR",
        5 => "IRD",
        6 => "PREFETCH",
        7 => "EVICT",
        8 => "SNOOP",
        _ => "RRRR-reserved",
    }
}

/// The SDM mnemonic for `PP`.
fn participation_name(participation: u8) -> &'static str {
    match participation {
        0 => "SRC",
        1 => "RES",
        2 => "OBS",
        _ => "generic",
    }
}

/// The SDM mnemonic for `II`.
fn address_space_name(address_space: u8) -> &'static str {
    match address_space {
        0 => "M",
        2 => "IO",
        3 => "OTHER",
        _ => "II-reserved",
    }
}

/// The SDM mnemonic for `MMM`.
fn memory_operation_name(operation: u8) -> &'static str {
    match operation {
        0 => "GEN",
        1 => "RD",
        2 => "WR",
        3 => "AC",
        4 => "MS",
        _ => "MMM-reserved",
    }
}

#[cfg(test)]
mod tests {
    use super::McaErrorCode;

    #[test]
    fn simple_codes_are_exact_values() {
        assert_eq!(
            McaErrorCode::decode(0x0005),
            McaErrorCode::InternalParity,
            "the code on this machine's WHEA 19 records"
        );
        assert_eq!(
            McaErrorCode::decode(0x0005).to_string(),
            "Internal parity error",
            "as Windows' ErrorType text reads"
        );
        assert_eq!(McaErrorCode::decode(0x0000), McaErrorCode::NoError, "zero");
        assert_eq!(
            McaErrorCode::decode(0x0400),
            McaErrorCode::InternalTimer,
            "timer"
        );
        assert_eq!(
            McaErrorCode::decode(0x0e0b),
            McaErrorCode::Io,
            "I/O, before bus"
        );
        assert_eq!(
            McaErrorCode::decode(0x0401),
            McaErrorCode::InternalUnclassified,
            "0000 01xx xxxx xxxx"
        );
    }

    #[test]
    fn compound_codes_decode_their_fields() {
        assert_eq!(
            McaErrorCode::decode(0x0135).to_string(),
            "Cache hierarchy error (L1 D DRD)",
            "0000 0001 0011 0101"
        );
        assert_eq!(
            McaErrorCode::decode(0x1135),
            McaErrorCode::decode(0x0135),
            "the filtering bit leaves the class"
        );
        assert_eq!(
            McaErrorCode::decode(0x0015).to_string(),
            "TLB error (L1 D)",
            "0000 0000 0001 0101"
        );
        assert_eq!(
            McaErrorCode::decode(0x009f).to_string(),
            "Memory controller error (RD, channel not specified)",
            "0000 0000 1001 1111"
        );
        assert_eq!(
            McaErrorCode::decode(0x00a3).to_string(),
            "Memory controller error (WR, channel 3)",
            "0000 0000 1010 0011"
        );
        assert_eq!(
            McaErrorCode::decode(0x02a3).to_string(),
            "Extended memory error (WR, channel 3)",
            "0000 0010 1010 0011"
        );
        assert_eq!(
            McaErrorCode::decode(0x12cf),
            McaErrorCode::ExtendedMemory {
                operation: 4,
                channel: 0xf
            },
            "0001 0010 1100 1111, filtering bit set: MS, channel not specified"
        );
        assert_eq!(
            McaErrorCode::decode(0x0250),
            McaErrorCode::Other(0x0250),
            "0000 0010 0101 0000 lacks the 1 before MMM"
        );
        assert_eq!(
            McaErrorCode::decode(0x0911).to_string(),
            "Bus/interconnect error (L1 SRC RD M TIMEOUT)",
            "0000 1001 0001 0001"
        );
        assert_eq!(
            McaErrorCode::decode(0x000e).to_string(),
            "Generic cache hierarchy error (L2)",
            "0000 0000 0000 1110"
        );
    }

    #[test]
    fn an_undefined_code_keeps_its_value() {
        assert_eq!(McaErrorCode::decode(0x0007), McaErrorCode::Other(7), "7");
        assert_eq!(
            McaErrorCode::decode(0x0007).to_string(),
            "MCA error code 0x0007",
            "shown in hex"
        );
    }
}
