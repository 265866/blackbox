use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::Duration;
use std::{ptr, thread};

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::Threading::SetEvent;
use windows_sys::core::BOOL;

use crate::stop_event::StopEvent;
use crate::win_error::WinError;

/// The event the console handler signals: a handle duplicated from a [`StopEvent`] and kept for
/// the life of the process, since the handler can run at any time until it exits.
static CONSOLE_STOP: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

/// How long the handler holds off the end of the process after the console closes, the user
/// logs off or Windows shuts down, so the recorder can write its last samples and the
/// clean-shutdown marker. Windows ends the process when the handler returns.
const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// Signals `stop` on Ctrl+C, Ctrl+Break, closing the console, logging off and shutting down.
///
/// # Errors
///
/// Returns the error of duplicating the event or of `SetConsoleCtrlHandler`.
#[expect(unsafe_code, reason = "SetConsoleCtrlHandler is a Win32 call")]
pub fn stop_on_console_events(stop: &StopEvent) -> Result<(), WinError> {
    use std::os::windows::io::IntoRawHandle as _;

    let handle = stop.try_clone()?.into_handle().into_raw_handle();
    CONSOLE_STOP.store(handle, Ordering::Release);
    // SAFETY: `on_console_event` has the signature the console expects and only reads the
    // static.
    if unsafe { SetConsoleCtrlHandler(Some(on_console_event), 1) } == 0 {
        return Err(WinError::last("SetConsoleCtrlHandler"));
    }
    Ok(())
}

#[expect(unsafe_code, reason = "SetEvent is a Win32 call")]
extern "system" fn on_console_event(event: u32) -> BOOL {
    let handle: HANDLE = CONSOLE_STOP.load(Ordering::Acquire);
    if handle.is_null() {
        return 0;
    }
    match event {
        CTRL_C_EVENT | CTRL_BREAK_EVENT => {
            // SAFETY: The handle was duplicated for this handler and is never closed.
            unsafe { SetEvent(handle) };
            1
        }
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => {
            // SAFETY: As above.
            unsafe { SetEvent(handle) };
            thread::sleep(CLOSE_GRACE);
            1
        }
        _ => 0,
    }
}
