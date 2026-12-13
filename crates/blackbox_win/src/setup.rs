use std::fs::File;
use std::path::{Path, PathBuf};
use std::{io, ptr};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_READ,
};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::data_dir_error::DataDirError;
use crate::win_error::WinError;
use crate::{data_dir, wide};

/// An installer held open without write or delete sharing from the hash check through launch.
#[derive(Debug)]
pub struct Setup<'path> {
    path: &'path Path,
    file: File,
}

impl<'path> Setup<'path> {
    /// Opens the exact file the caller will verify.
    ///
    /// # Errors
    ///
    /// Returns the open error, including a sharing violation if another writer has it open.
    pub fn open(path: &'path Path) -> io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt as _;

        let file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)?;
        Ok(Self { path, file })
    }

    /// Reads the locked installer for verification.
    #[must_use]
    pub fn file(&self) -> &File {
        &self.file
    }

    /// Asks the Windows shell to elevate and launch the verified installer.
    ///
    /// # Errors
    ///
    /// Returns the shell error, including cancellation at the elevation prompt.
    #[expect(
        unsafe_code,
        reason = "ShellExecuteExW needs COM and NUL-terminated strings"
    )]
    pub fn launch(&self, arguments: &str, directory: &Path) -> Result<(), WinError> {
        let path = wide::wide(self.path.as_os_str());
        let directory = wide::wide(directory.as_os_str());
        let verb = wide::wide("runas".as_ref());
        let arguments = wide::wide(arguments.as_ref());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>()).unwrap_or(u32::MAX),
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: verb.as_ptr(),
            lpFile: path.as_ptr(),
            lpParameters: arguments.as_ptr(),
            lpDirectory: directory.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..SHELLEXECUTEINFOW::default()
        };
        let flags = COINIT_APARTMENTTHREADED.cast_unsigned();
        // SAFETY: The reserved parameter is null and this thread balances success below.
        let status = unsafe { CoInitializeEx(ptr::null(), flags) };
        if status < 0 {
            return Err(WinError::from_code(
                "CoInitializeEx",
                status.cast_unsigned(),
            ));
        }
        // SAFETY: The strings live through the synchronous shell call. All unused fields are zero.
        let result = if unsafe { ShellExecuteExW(&raw mut info) } == 0 {
            Err(WinError::last("ShellExecuteExW"))
        } else {
            Ok(())
        };
        // SAFETY: This thread just initialized COM successfully.
        unsafe { CoUninitialize() };
        result
    }

    /// The current user's local, non-roaming storage for update state.
    ///
    /// # Errors
    ///
    /// Returns the Windows error if the profile location is unavailable.
    pub fn directory() -> Result<PathBuf, DataDirError> {
        Ok(data_dir::known_folder(&FOLDERID_LocalAppData)?
            .join("blackbox")
            .join("updates"))
    }

    /// Creates a marker Windows removes on process termination, even after a crash.
    ///
    /// # Errors
    ///
    /// Returns the creation error, including an existing marker.
    pub fn marker(path: &Path) -> io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt as _;

        File::options()
            .create_new(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(path)
    }
}
