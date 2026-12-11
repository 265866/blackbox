use std::fmt::{self, Display, Formatter};

/// The `PawnIO` driver's device I/O control codes, from `pawnio_um.h` in the `PawnIO` repository:
/// `CTL_CODE(41394, function, METHOD_BUFFERED, FILE_ANY_ACCESS)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PawnioIoctl {
    /// `IOCTL_PIO_LOAD_BINARY`, function 0x821: loads a signed module into the handle.
    LoadBinary,
    /// `IOCTL_PIO_EXECUTE_FN`, function 0x841: calls a module function.
    ExecuteFunction,
    /// `IOCTL_PIO_VERSION`, function 0x861: the driver's version.
    Version,
}

/// `PawnIO`'s device type, `k_device_type` in `pawnio_um.h`.
const DEVICE_TYPE: u32 = 41394;

/// The length of the function name at the start of an `IOCTL_PIO_EXECUTE_FN` input,
/// `FN_NAME_LENGTH` in `PawnIOLib`, NUL-padded.
const NAME_LEN: usize = 32;

impl PawnioIoctl {
    /// The control code: the device type in bits 31:16, the access (any, 0) in 15:14, the
    /// function in 13:2 and the method (buffered, 0) in 1:0.
    #[must_use]
    pub fn code(self) -> u32 {
        let function = match self {
            Self::LoadBinary => 0x821,
            Self::ExecuteFunction => 0x841,
            Self::Version => 0x861,
        };
        (DEVICE_TYPE << 16) | (function << 2)
    }
}

/// A module function blackbox calls. Only read functions are listed, so no write function of
/// a module can be called: `ioctl_write_msr`, which both modules have, isn't reachable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleFunction {
    /// `ioctl_read_msr` of `IntelMSR` and `AMDFamily17`: one MSR address in, its value out. The
    /// module refuses an address its allowlist doesn't hold.
    ReadMsr,
    /// `ioctl_read_smn` of `AMDFamily17`: one SMN address in, its 32-bit value out, through the
    /// root complex's index and data registers.
    ReadSmn,
}

impl ModuleFunction {
    /// The function's name in the module.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::ReadMsr => "ioctl_read_msr",
            Self::ReadSmn => "ioctl_read_smn",
        }
    }

    /// The `IOCTL_PIO_EXECUTE_FN` input for a call with the one argument `argument`: the name,
    /// NUL-padded to 32 bytes, then the argument as a little-endian 64-bit cell, as `PawnIOLib's`
    /// `pawnio_execute` lays it out. Both functions take one cell and return one.
    #[must_use]
    pub fn input(self, argument: u64) -> [u8; NAME_LEN + 8] {
        let mut input = [0; NAME_LEN + 8];
        let name = self.name().as_bytes();
        input[..name.len()].copy_from_slice(name);
        input[NAME_LEN..].copy_from_slice(&argument.to_le_bytes());
        input
    }
}

/// The driver's version, as `IOCTL_PIO_VERSION` returns it: major in bits 23:16, minor in 15:8
/// and patch in 7:0 (`pawnio_version` in the driver's `driver.cpp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PawnioVersion(pub u32);

impl Display for PawnioVersion {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}.{}.{}",
            (self.0 >> 16) & 0xff,
            (self.0 >> 8) & 0xff,
            self.0 & 0xff
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{ModuleFunction, PawnioIoctl, PawnioVersion};

    #[test]
    fn the_codes_are_ctl_code_of_pawnio_um_h() {
        assert_eq!(
            PawnioIoctl::LoadBinary.code(),
            0xa1b2_2084,
            "IOCTL_PIO_LOAD_BINARY"
        );
        assert_eq!(
            PawnioIoctl::ExecuteFunction.code(),
            0xa1b2_2104,
            "IOCTL_PIO_EXECUTE_FN"
        );
        assert_eq!(
            PawnioIoctl::Version.code(),
            0xa1b2_2184,
            "IOCTL_PIO_VERSION"
        );
    }

    #[test]
    fn a_call_is_the_padded_name_then_the_argument() {
        let input = ModuleFunction::ReadMsr.input(0x19c);
        assert_eq!(&input[..14], b"ioctl_read_msr", "the name");
        assert!(input[14..32].iter().all(|&byte| byte == 0), "NUL padding");
        assert_eq!(
            input[32..],
            0x19c_u64.to_le_bytes(),
            "the address as a little-endian cell"
        );
        assert_eq!(
            &ModuleFunction::ReadSmn.input(0x5_9800)[..14],
            b"ioctl_read_smn",
            "the SMN read"
        );
    }

    #[test]
    fn every_function_reads() {
        for function in [ModuleFunction::ReadMsr, ModuleFunction::ReadSmn] {
            assert!(
                function.name().starts_with("ioctl_read_"),
                "{} is a read",
                function.name()
            );
            assert!(function.name().len() < 32, "the name fits with its NUL");
        }
    }

    #[test]
    fn the_version_prints_its_three_parts() {
        assert_eq!(PawnioVersion(0x0002_0100).to_string(), "2.1.0", "2.1.0");
        assert_eq!(PawnioVersion(0x0002_0003).to_string(), "2.0.3", "2.0.3");
    }
}
