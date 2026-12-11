use std::io;

use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode,
    GetConsoleScreenBufferInfo,
};

/// Visible columns on standard output when the console interprets terminal escape sequences.
/// A pipe or a legacy console gets plain text. Never change the caller's console mode.
#[must_use]
#[expect(
    unsafe_code,
    reason = "the console mode and the visible window are Win32 queries"
)]
pub fn terminal_width() -> Option<usize> {
    use std::os::windows::io::AsRawHandle as _;

    let stdout = io::stdout();
    let handle = stdout.as_raw_handle();
    let mut mode = 0;
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: stdout keeps the handle alive and the mode is a writable local value.
    if unsafe { GetConsoleMode(handle, &raw mut mode) } == 0
        || mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING == 0
    {
        return None;
    }
    // SAFETY: The same handle stays open while the function fills info.
    if unsafe { GetConsoleScreenBufferInfo(handle, &raw mut info) } == 0 {
        return None;
    }
    let window = info.srWindow;
    usize::try_from(i32::from(window.Right) - i32::from(window.Left) + 1).ok()
}
