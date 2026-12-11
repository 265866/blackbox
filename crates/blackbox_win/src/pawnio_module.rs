use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::{io, ptr};

use blackbox_core::pawnio::{ModuleFunction, PawnioIoctl, PawnioVersion};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

use crate::lpc_monitor::{ConfigurationPort, LpcRequest};
use crate::win_error::WinError;

/// The `PawnIO` device, through the global root, as `LibreHardwareMonitor's` `PawnIo.cs` opens it.
/// Its access list, set by the driver's INF, lets only SYSTEM and Administrators open it.
const DEVICE_PATH: &str = r"\\?\GLOBALROOT\Device\PawnIO";

/// `PawnIO.Modules` 0.2.12's signed `IntelMSR.bin`, unmodified (SHA-256
/// `30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12`), LGPL-2.1-or-later:
/// <https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12>, whose source is in
/// `pawnio/source`. It is carried inside the program, so the module the service loads can only
/// change with the program, which only an administrator can replace. The driver checks its
/// signature before it runs it.
pub(crate) const INTEL_MSR: &[u8] = include_bytes!("../pawnio/IntelMSR.bin");

/// `PawnIO.Modules` 0.2.12's signed `AMDFamily17.bin`, unmodified (SHA-256
/// `dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91`), LGPL-2.1-or-later.
pub(crate) const AMD_FAMILY_17: &[u8] = include_bytes!("../pawnio/AMDFamily17.bin");

/// Signed `LpcIO.bin` from the same release. SHA-256
/// `b3896a1cab0d808fca31fe2ebcae045d59dac690da87b17c858bb8da357eb45e`.
pub(crate) const LPC_IO: &[u8] = include_bytes!("../pawnio/LpcIO.bin");

/// A handle to the `PawnIO` device with one module loaded into it. Each handle runs one module,
/// which goes when the handle closes.
#[derive(Debug)]
pub(crate) struct PawnioModule {
    device: File,
}

/// Whether the `PawnIO` device can be opened by this process.
#[derive(Debug)]
pub(crate) enum DeviceState {
    /// It opened.
    Usable,
    /// No device by that name: the driver isn't installed, or isn't running.
    NotInstalled,
    /// It exists but refused this process, which isn't elevated.
    NeedsElevation,
    /// It exists but failed to open for another reason.
    Unusable(WinError),
}

impl PawnioModule {
    /// Opens the device and closes it again, to say whether the driver is there for this
    /// process.
    pub(crate) fn probe() -> DeviceState {
        probe_path(DEVICE_PATH)
    }

    /// Opens the device and loads `blob`, a signed module, into the handle.
    ///
    /// # Errors
    ///
    /// Returns the error of opening the device or of `IOCTL_PIO_LOAD_BINARY`, such as when
    /// the module's `main` refuses this processor.
    pub(crate) fn load(blob: &[u8]) -> Result<Self, WinError> {
        let device = open_device().map_err(|error| WinError::from_io("CreateFileW", &error))?;
        let module = Self { device };
        let len = u32::try_from(blob.len())
            .map_err(|_| WinError::from_code("IOCTL_PIO_LOAD_BINARY", 0))?;
        module.control(
            PawnioIoctl::LoadBinary,
            blob.as_ptr().cast(),
            len,
            ptr::null_mut(),
            0,
            "IOCTL_PIO_LOAD_BINARY",
        )?;
        Ok(module)
    }

    /// Calls the module function `function` with `argument` and returns its one result.
    ///
    /// # Errors
    ///
    /// Returns the error of `IOCTL_PIO_EXECUTE_FN`, such as access denied for an MSR the
    /// module doesn't allow.
    pub(crate) fn call(&self, function: ModuleFunction, argument: u64) -> Result<u64, WinError> {
        let input = function.input(argument);
        self.execute(&input, function.name(), 8)
    }

    fn execute(&self, input: &[u8], name: &'static str, expected: u32) -> Result<u64, WinError> {
        let mut output = [0_u8; 8];
        let returned = self.control(
            PawnioIoctl::ExecuteFunction,
            input.as_ptr().cast(),
            u32::try_from(input.len()).unwrap_or(u32::MAX),
            output.as_mut_ptr().cast(),
            expected,
            name,
        )?;
        if returned != expected {
            return Err(WinError::from_code(name, 13));
        }
        Ok(u64::from_le_bytes(output))
    }

    /// The driver's version.
    ///
    /// # Errors
    ///
    /// Returns the error of `IOCTL_PIO_VERSION`.
    pub(crate) fn version(&self) -> Result<PawnioVersion, WinError> {
        let mut output = [0_u8; 4];
        let returned = self.control(
            PawnioIoctl::Version,
            ptr::null(),
            0,
            output.as_mut_ptr().cast(),
            4,
            "IOCTL_PIO_VERSION",
        )?;
        if returned != 4 {
            return Err(WinError::from_code("IOCTL_PIO_VERSION", 0));
        }
        Ok(PawnioVersion(u32::from_le_bytes(output)))
    }

    /// Sends the buffered control `ioctl` with `input_len` bytes at `input` and room for
    /// `output_len` at `output`, and returns how many bytes the driver wrote.
    #[expect(unsafe_code, reason = "DeviceIoControl is a Win32 call")]
    fn control(
        &self,
        ioctl: PawnioIoctl,
        input: *const c_void,
        input_len: u32,
        output: *mut c_void,
        output_len: u32,
        call: &'static str,
    ) -> Result<u32, WinError> {
        use std::os::windows::io::AsRawHandle as _;

        let mut returned = 0;
        // SAFETY: The handle is the open device; `input` is `input_len` readable bytes and
        // `output` `output_len` writable ones, or null with a length of 0; the call is
        // synchronous, as the handle isn't overlapped, so both outlive it; `returned` is its
        // output.
        let ok = unsafe {
            DeviceIoControl(
                self.device.as_raw_handle(),
                ioctl.code(),
                input,
                input_len,
                output,
                output_len,
                &raw mut returned,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(WinError::last(call));
        }
        Ok(returned)
    }
}

impl ConfigurationPort for PawnioModule {
    fn lpc(&self, request: &LpcRequest) -> Result<u16, WinError> {
        let result = self.execute(request.bytes(), request.name(), request.output_bytes())?;
        u16::try_from(result).map_err(|_| WinError::from_code(request.name(), 13))
    }
}

fn open_device() -> io::Result<File> {
    open_path(DEVICE_PATH)
}

fn open_path(path: &str) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).open(path)
}

/// What opening the device at `path` says about it.
fn probe_path(path: &str) -> DeviceState {
    match open_path(path) {
        Ok(_) => DeviceState::Usable,
        Err(error) => match error
            .raw_os_error()
            .and_then(|code| u32::try_from(code).ok())
        {
            Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => DeviceState::NotInstalled,
            Some(ERROR_ACCESS_DENIED) => DeviceState::NeedsElevation,
            _ => DeviceState::Unusable(WinError::from_io("CreateFileW", &error)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::DeviceState;

    #[test]
    fn a_device_windows_doesnt_have_reads_as_not_installed() {
        let state = super::probe_path(r"\\?\GLOBALROOT\Device\BlackboxNoSuchPawnIO");
        assert!(
            matches!(state, DeviceState::NotInstalled),
            "a missing device name: {state:?}"
        );
    }

    #[test]
    fn the_bundled_modules_are_the_signed_release_files() {
        assert_eq!(
            super::INTEL_MSR.len(),
            5452,
            "IntelMSR.bin of PawnIO.Modules 0.2.12"
        );
        assert_eq!(
            super::AMD_FAMILY_17.len(),
            10_652,
            "AMDFamily17.bin of PawnIO.Modules 0.2.12"
        );
        assert_eq!(
            super::LPC_IO.len(),
            18_076,
            "LpcIO.bin of PawnIO.Modules 0.2.12"
        );
    }
}
