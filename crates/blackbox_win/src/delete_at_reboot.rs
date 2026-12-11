use std::path::Path;
use std::ptr;

use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};

use crate::wide;
use crate::win_error::WinError;

/// Asks Windows to delete `path`, a file or an empty directory, when it next starts, as for a
/// running executable that can't be deleted now. Needs an elevated process.
///
/// # Errors
///
/// Returns the error of `MoveFileExW`, such as access denied when not elevated.
#[expect(unsafe_code, reason = "MoveFileExW is a Win32 call")]
pub fn delete_at_reboot(path: &Path) -> Result<(), WinError> {
    let wide_path = wide::wide(path.as_os_str());
    // SAFETY: The path is NUL-terminated, and a null new name with this flag asks for the
    // deletion at the next start.
    if unsafe { MoveFileExW(wide_path.as_ptr(), ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) } == 0 {
        return Err(WinError::last("MoveFileExW"));
    }
    Ok(())
}
