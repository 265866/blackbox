use std::ffi::OsString;
use std::os::windows::io::OwnedHandle;
use std::path::Path;
use std::{env, io, ptr};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_CLASS_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS,
    GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::Console::FreeConsole;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONDATAW_0, Shell_NotifyIconW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, HICON,
    HMENU, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    SW_SHOWNORMAL, SetForegroundWindow, SetTimer, SetWindowTextW, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenu, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_NULL, WM_TIMER, WM_USER, WNDCLASSW,
};
use windows_sys::core::{PCWSTR, w};

use crate::wide;
use crate::win_error::WinError;

const CLASS: PCWSTR = w!("Blackbox.Tray.41971e80-bf5d-4f65-9603-994cdd0e03bd");
const TITLE: PCWSTR = w!("Blackbox recorder");
const CALLBACK: u32 = WM_APP + 1;
const ACTIVATION: u32 = WM_APP + 2;
/// Shell notification icon v4 sends `WM_USER` for selection and sets bit 0 for keyboard input.
const ICON_SELECT: u32 = WM_USER;
const KEY_SELECT: u32 = ICON_SELECT | 1;
const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const ENTRY: PCWSTR = w!("BlackboxTray");

/// The notification icon, its hidden message window and the session's single-instance lease.
#[derive(Debug)]
pub struct Tray {
    window: HWND,
    icon: HICON,
    _lease: OwnedHandle,
}

/// A request from the Windows notification area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    /// A second passed while the tray was idle.
    Tick,
    /// Open the interactive dashboard.
    Dashboard,
    /// Show the recorder's diagnostic checks.
    Doctor,
    /// Show preferences.
    Settings,
    /// Stop the tray process.
    Quit,
}

impl Tray {
    /// Whether a tray registered its icon in the current desktop session.
    #[must_use]
    pub fn running() -> bool {
        !host().is_null()
    }

    /// Asks the current session's tray to exit, leaving the recorder alone.
    ///
    /// # Errors
    ///
    /// Returns the Windows error if the request couldn't be posted.
    #[expect(unsafe_code, reason = "PostMessageW is a Win32 call")]
    pub fn stop() -> io::Result<()> {
        let window = host();
        // SAFETY: The window is identified by its private class and title. WM_CLOSE takes no data.
        if !window.is_null() && unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Whether this account has a tray startup entry.
    ///
    /// # Errors
    ///
    /// Returns a registry error when Windows can't check the entry.
    #[expect(unsafe_code, reason = "RegGetValueW is a Win32 call")]
    pub fn at_sign_in() -> io::Result<bool> {
        let mut bytes = 0;
        // SAFETY: Both names are terminated. A null data pointer requests the size only.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN,
                ENTRY,
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                ptr::null_mut(),
                &raw mut bytes,
            )
        };
        match status {
            ERROR_SUCCESS => Ok(bytes > 2),
            ERROR_FILE_NOT_FOUND => Ok(false),
            _ => Err(WinError::from_code("RegGetValueW", status).into_io()),
        }
    }

    /// Starts the tray at sign-in for the current account, or clears the entry for `None`.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid startup path or when Windows denies the write.
    #[expect(unsafe_code, reason = "registry changes require Win32 calls")]
    pub fn set_at_sign_in(executable: Option<&Path>) -> io::Result<()> {
        let status = if let Some(executable) = executable {
            let command = startup_command(executable)?;
            let bytes = u32::try_from(size_of_val(command.as_slice())).map_err(io::Error::other)?;
            // SAFETY: The terminated UTF-16 command includes the NUL in its byte count.
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    RUN,
                    ENTRY,
                    REG_SZ,
                    command.as_ptr().cast(),
                    bytes,
                )
            }
        } else {
            // SAFETY: The key and value names are NUL-terminated.
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, ENTRY) }
        };
        if status == ERROR_SUCCESS || (executable.is_none() && status == ERROR_FILE_NOT_FOUND) {
            Ok(())
        } else {
            Err(WinError::from_code("changing tray startup", status).into_io())
        }
    }

    /// Detaches from any startup console and registers one icon per desktop session.
    /// Returns `None` if another tray owns the session.
    ///
    /// # Errors
    ///
    /// Returns an error if Windows can't create the window or Explorer rejects the icon.
    #[expect(unsafe_code, reason = "the tray window and timer need Win32 calls")]
    pub fn open(tooltip: &str) -> io::Result<Option<Self>> {
        // SAFETY: Only detaches the calling process. A detached child has no console to free.
        unsafe { FreeConsole() };
        let Some(lease) = claim_session()? else {
            return Ok(None);
        };
        let mut tray = Self {
            window: create_window()?,
            icon: ptr::null_mut(),
            _lease: lease,
        };
        tray.icon = waveform()?;
        // SAFETY: The window is owned by this thread. Destroying it releases the timer.
        if unsafe { SetTimer(tray.window, 1, 1_000, None) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Self::add(&tray.notification(tooltip))?;
        // SAFETY: The window is live and the title is a terminated string.
        if unsafe { SetWindowTextW(tray.window, TITLE) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(tray))
    }

    fn notification(&self, tooltip: &str) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: u32::try_from(size_of::<NOTIFYICONDATAW>()).expect("fixed Windows ABI"),
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_SHOWTIP | NIF_TIP,
            uCallbackMessage: CALLBACK,
            hIcon: self.icon,
            szTip: tip(tooltip),
            Anonymous: NOTIFYICONDATAW_0 {
                uVersion: NOTIFYICON_VERSION_4,
            },
            ..NOTIFYICONDATAW::default()
        }
    }

    #[expect(unsafe_code, reason = "Shell_NotifyIconW is a Win32 call")]
    fn add(data: &NOTIFYICONDATAW) -> io::Result<()> {
        // SAFETY: The data holds this tray's live window, icon and inline tooltip.
        if unsafe { Shell_NotifyIconW(NIM_ADD, data) } == 0 {
            return Err(io::Error::other(
                "Windows Explorer couldn't add the blackbox tray icon",
            ));
        }
        // SAFETY: The shell has the icon and the version field is initialized.
        if unsafe { Shell_NotifyIconW(NIM_SETVERSION, data) } == 0 {
            return Err(io::Error::other(
                "Windows Explorer couldn't initialize the tray menu",
            ));
        }
        Ok(())
    }

    /// Updates the tooltip and restores the icon if Explorer has restarted.
    ///
    /// # Errors
    ///
    /// Returns an error while Explorer can't accept notifications.
    #[expect(unsafe_code, reason = "Shell_NotifyIconW is a Win32 call")]
    pub fn refresh(&self, tooltip: &str) -> io::Result<()> {
        let data = self.notification(tooltip);
        // SAFETY: The data holds this tray's live window and icon.
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const data) } == 0 {
            Self::add(&data)?;
        }
        Ok(())
    }

    /// Waits for a user action, a request to exit or the next update tick.
    ///
    /// # Errors
    ///
    /// Returns a message queue or menu error from Windows.
    #[expect(
        unsafe_code,
        reason = "only Win32 can read and dispatch the window's messages"
    )]
    pub fn wait(&self) -> io::Result<TrayEvent> {
        let mut message = MSG::default();
        loop {
            // SAFETY: The message is writable. No filter restricts this thread's queue.
            match unsafe { GetMessageW(&raw mut message, ptr::null_mut(), 0, 0) } {
                -1 => return Err(io::Error::last_os_error()),
                0 => return Ok(TrayEvent::Quit),
                _ => {}
            }
            if message.hwnd == self.window && message.message == WM_TIMER {
                return Ok(TrayEvent::Tick);
            }
            if message.hwnd == self.window && message.message == ACTIVATION {
                match u32::try_from(message.lParam & 0xffff).map_err(io::Error::other)? {
                    ICON_SELECT | KEY_SELECT => return Ok(TrayEvent::Dashboard),
                    WM_CONTEXTMENU => {
                        if let Some(event) = self.menu(message.wParam)? {
                            return Ok(event);
                        }
                    }
                    _ => {}
                }
            } else {
                // SAFETY: The message came from GetMessageW on this thread.
                unsafe { DispatchMessageW(&raw const message) };
            }
        }
    }

    #[expect(unsafe_code, reason = "the notification area menu uses Win32 calls")]
    fn menu(&self, anchor: WPARAM) -> io::Result<Option<TrayEvent>> {
        let [x0, x1, y0, y1, ..] = anchor.to_le_bytes();
        let mut position = POINT {
            x: i32::from(i16::from_le_bytes([x0, x1])),
            y: i32::from(i16::from_le_bytes([y0, y1])),
        };
        if position.x == -1 && position.y == -1 {
            // SAFETY: The point is writable for the duration of this call.
            if unsafe { GetCursorPos(&raw mut position) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        // SAFETY: The returned menu is owned by this call.
        let menu = Menu(unsafe { CreatePopupMenu() });
        if menu.0.is_null() {
            return Err(io::Error::last_os_error());
        }
        menu.add(1, "&Open blackbox")?;
        menu.add(2, "&Diagnostics")?;
        menu.add(3, "&Settings")?;
        menu.add(0, "")?;
        menu.add(4, "&Quit tray")?;
        // SAFETY: The owner is this thread's hidden window.
        unsafe { SetForegroundWindow(self.window) };
        // SAFETY: Both handles stay valid and the unused rectangle is null.
        let choice = unsafe {
            TrackPopupMenu(
                menu.0,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                position.x,
                position.y,
                0,
                self.window,
                ptr::null(),
            )
        };
        // SAFETY: The menu owner is still live. The empty message lets the popup lose focus.
        unsafe { PostMessageW(self.window, WM_NULL, 0, 0) };
        Ok(match choice {
            1 => Some(TrayEvent::Dashboard),
            2 => Some(TrayEvent::Doctor),
            3 => Some(TrayEvent::Settings),
            4 => Some(TrayEvent::Quit),
            _ => None,
        })
    }

    /// Runs another copy in a fresh console for an interactive tray command.
    ///
    /// # Errors
    ///
    /// Returns an error when the executable can't be located or opened.
    #[expect(
        unsafe_code,
        reason = "ShellExecuteW opens a new terminal from a detached process"
    )]
    pub fn launch(&self, arguments: &str) -> io::Result<()> {
        let path = wide::wide(env::current_exe()?.as_os_str());
        let args = wide::wide(arguments.as_ref());
        // SAFETY: The window is live, both strings are terminated and the shell uses its defaults.
        let result = unsafe {
            ShellExecuteW(
                self.window,
                ptr::null(),
                path.as_ptr(),
                args.as_ptr(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.addr() <= 32 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Tray {
    #[expect(
        unsafe_code,
        reason = "the host owns the notification, icon and window"
    )]
    fn drop(&mut self) {
        let data = self.notification("");
        // SAFETY: The window remains valid while the shell forgets the icon.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &raw const data) };
        if !self.icon.is_null() {
            // SAFETY: This icon came from CreateIcon and is not shared.
            unsafe { DestroyIcon(self.icon) };
        }
        // SAFETY: Only the creating thread can own this tray.
        unsafe { DestroyWindow(self.window) };
    }
}

struct Menu(HMENU);

impl Menu {
    #[expect(unsafe_code, reason = "AppendMenuW is a Win32 call")]
    fn add(&self, id: usize, label: &str) -> io::Result<()> {
        let label = wide::wide(label.as_ref());
        let flags = if id == 0 { MF_SEPARATOR } else { MF_STRING };
        // SAFETY: The menu is owned and Windows copies the terminated string before returning.
        if unsafe { AppendMenuW(self.0, flags, id, label.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Menu {
    #[expect(unsafe_code, reason = "DestroyMenu releases the popup menu's handle")]
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: The menu was never assigned to a window and is no longer in use.
            unsafe { DestroyMenu(self.0) };
        }
    }
}

fn startup_command(executable: &Path) -> io::Result<Vec<u16>> {
    let mut command = OsString::from("\"");
    command.push(executable);
    command.push("\" tray host");
    let units = wide::wide(&command);
    if !executable.is_absolute()
        || units.len() > 260
        || executable
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .any(|byte| matches!(byte, 0 | b'"'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid or too long tray startup path",
        ));
    }
    Ok(units)
}

fn tip(text: &str) -> [u16; 128] {
    let mut buffer = [0; 128];
    let mut length = 0;
    for ch in text.chars() {
        let end = length + ch.len_utf16();
        if end >= buffer.len() {
            break;
        }
        ch.encode_utf16(&mut buffer[length..end]);
        length = end;
    }
    buffer
}

#[expect(unsafe_code, reason = "FindWindowW locates this desktop's tray")]
fn host() -> HWND {
    // SAFETY: Both names are static, terminated wide strings.
    unsafe { FindWindowW(CLASS, TITLE) }
}

#[expect(unsafe_code, reason = "the kernel owns the session's named mutex")]
fn claim_session() -> io::Result<Option<OwnedHandle>> {
    use std::os::windows::io::FromRawHandle as _;

    // SAFETY: The mutex has default security, no owner and a terminated session-local name.
    let handle = unsafe { CreateMutexW(ptr::null(), 0, CLASS) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Read the result on this thread before any intervening Windows calls.
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    // SAFETY: CreateMutexW returned a new handle, even when the object already existed.
    let lease = unsafe { OwnedHandle::from_raw_handle(handle) };
    Ok((!existed).then_some(lease))
}

#[expect(unsafe_code, reason = "the tray needs a hidden Win32 message window")]
fn create_window() -> io::Result<HWND> {
    // SAFETY: A null name requests the current process module, which outlives the window.
    let module = unsafe { GetModuleHandleW(ptr::null()) };
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: module,
        lpszClassName: CLASS,
        ..WNDCLASSW::default()
    };
    // SAFETY: The procedure and class name remain available for the process lifetime.
    if unsafe { RegisterClassW(&raw const class) } == 0
        // SAFETY: The last error belongs to this thread's registration call.
        && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The class is registered in this module. No parent, menu or user data is needed.
    let window = unsafe {
        CreateWindowExW(
            0,
            CLASS,
            ptr::null(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            module,
            ptr::null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(window)
}

#[expect(
    unsafe_code,
    reason = "the window must forward unhandled messages to DefWindowProcW"
)]
extern "system" fn window_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == CALLBACK {
        // SAFETY: The callback carries only integers. Queue even synchronous shell requests so
        // the main loop handles activation without reentering the menu from a window callback.
        unsafe { PostMessageW(window, ACTIVATION, w, l) };
        return 0;
    }
    if message == WM_CLOSE {
        // SAFETY: Posts a quit request to this thread, leaving destruction to Tray::drop.
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    // SAFETY: Windows supplied these arguments to this registered window procedure.
    unsafe { DefWindowProcW(window, message, w, l) }
}

#[expect(
    unsafe_code,
    reason = "CreateIcon converts the waveform into a Windows icon"
)]
fn waveform() -> io::Result<HICON> {
    let mut pixels = [0_u32; 16 * 16];
    let mut mask = [0_u8; 32];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let x = i % 16;
        let y = i / 16;
        if x.min(15 - x) + y.min(15 - y) < 2 {
            mask[i / 8] |= 0x80 >> (i % 8);
            continue;
        }
        let height = [0, 0, 1, 1, 3, 3, 6, 6, 2, 2, 4, 4, 1, 1, 0, 0][x];
        *pixel = if x % 2 == 0 && y >= 8 - height && y < 8 + height {
            0xff5e_ead4
        } else {
            0xff10_2035
        };
    }
    // SAFETY: A 16 by 16 icon needs 16 two-byte mask rows and 256 BGRA pixels.
    let icon = unsafe {
        CreateIcon(
            ptr::null_mut(),
            16,
            16,
            1,
            32,
            mask.as_ptr(),
            pixels.as_ptr().cast(),
        )
    };
    if icon.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(icon)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, MSG, PM_REMOVE, PeekMessageW, SendMessageW,
    };

    use crate::wide;

    #[test]
    #[expect(
        unsafe_code,
        reason = "exercise a synchronous shell callback on a private window"
    )]
    fn synchronous_activation_reaches_the_main_loop() {
        let window = super::create_window().expect("create a hidden window");
        let key = isize::try_from(super::KEY_SELECT).expect("key selection message");
        // SAFETY: This thread owns the hidden window. The callback carries integers.
        unsafe { SendMessageW(window, super::CALLBACK, 0, key) };
        let mut event = MSG::default();
        // SAFETY: The output is writable and the window filter names the live test window.
        let received = unsafe {
            PeekMessageW(
                &raw mut event,
                window,
                super::ACTIVATION,
                super::ACTIVATION,
                PM_REMOVE,
            )
        };
        // SAFETY: No further messages go to this test window.
        unsafe { DestroyWindow(window) };
        assert_ne!(
            received, 0,
            "synchronous shell messages must reach the tray loop"
        );
        assert_eq!(event.lParam, key, "the keyboard selection was preserved");
    }

    #[test]
    fn startup_command_quotes_the_executable_and_keeps_unicode() {
        let path = Path::new(r"C:\Program Files\計測\blackbox.exe");
        let command = super::startup_command(path).expect("valid startup path");
        assert_eq!(
            wide::from_wide(&command),
            r#""C:\Program Files\計測\blackbox.exe" tray host"#,
            "one quoted executable followed by the host command"
        );
        assert!(
            super::startup_command(Path::new("blackbox.exe")).is_err(),
            "absolute paths only"
        );
        assert!(
            super::startup_command(Path::new(r#"C:\blackbox.exe" run"#)).is_err(),
            "no extra arguments in a startup path"
        );
        let long = format!(r"C:\{}\blackbox.exe", "x".repeat(255));
        assert!(
            super::startup_command(Path::new(&long)).is_err(),
            "Run limits the command length"
        );
    }

    #[test]
    fn tooltip_reserves_a_terminator_and_never_splits_a_surrogate_pair() {
        let prefix = "a".repeat(126);
        let tip = super::tip(&format!("{prefix}😃"));
        assert_eq!(wide::from_wide(&tip), prefix, "whole characters only");
        assert_eq!(super::tip(&"a".repeat(128))[127], 0, "always terminated");
    }
}
