use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
};

use crate::win_error::WinError;

/// Puts the calling thread in background mode: Windows lowers its processor, disk and memory
/// priority, so the work it does, such as reading an event storm into the incident database,
/// yields to the recorder's sampling and ring writes, and to everything else on the machine.
///
/// # Errors
///
/// Returns the error of `SetThreadPriority`.
#[expect(unsafe_code, reason = "SetThreadPriority is a Win32 call")]
pub fn enter_background_mode() -> Result<(), WinError> {
    // SAFETY: The call takes nothing and returns the pseudo-handle of the calling thread, which
    // needs no closing.
    let thread = unsafe { GetCurrentThread() };
    // SAFETY: Background mode applies only to the calling thread, whose pseudo-handle this is.
    if unsafe { SetThreadPriority(thread, THREAD_MODE_BACKGROUND_BEGIN) } == 0 {
        return Err(WinError::last("SetThreadPriority"));
    }
    Ok(())
}
