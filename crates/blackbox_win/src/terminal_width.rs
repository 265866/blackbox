use std::io;
use std::os::windows::io::AsRawHandle as _;

use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode,
    GetConsoleScreenBufferInfo,
};

/// Visible columns on standard output, independent of the console's color mode.
#[must_use]
#[expect(unsafe_code, reason = "the visible window is a Win32 query")]
pub fn terminal_width() -> Option<usize> {
    let stdout = io::stdout();
    let handle = stdout.as_raw_handle();
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: stdout keeps the handle open while the function fills info.
    if unsafe { GetConsoleScreenBufferInfo(handle, &raw mut info) } == 0 {
        return None;
    }
    let window = info.srWindow;
    usize::try_from(i32::from(window.Right) - i32::from(window.Left) + 1).ok()
}

/// Whether standard output already accepts virtual terminal escape sequences.
#[must_use]
#[expect(unsafe_code, reason = "the console mode is a Win32 query")]
pub fn terminal_color() -> bool {
    let stdout = io::stdout();
    let mut mode = 0;
    // SAFETY: stdout keeps the handle alive and the mode is a writable local value.
    let result = unsafe { GetConsoleMode(stdout.as_raw_handle(), &raw mut mode) };
    result != 0 && mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0
}
