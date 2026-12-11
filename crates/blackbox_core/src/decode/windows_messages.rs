/// The names and texts Windows keeps in its own message tables, so codes are named by the
/// system that raised them rather than by a table in this program.
///
/// `blackbox_win` reads them from the message tables of `ntoskrnl.exe` and `ntdll.dll`.
pub trait WindowsMessages {
    /// The symbolic name of bug check `code`, such as `MEMORY_MANAGEMENT` for `0x1A`, or `None`
    /// when this Windows has none.
    fn bug_check_name(&self, code: u32) -> Option<String>;

    /// The text Windows gives NTSTATUS `status`, such as `{Access Violation} The instruction
    /// at ...` for `0xC0000005`, or `None` when it has none.
    fn ntstatus_text(&self, status: u32) -> Option<String>;
}

/// No message tables, for when Windows' can't be read: every code stays a number.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoMessages;

impl WindowsMessages for NoMessages {
    fn bug_check_name(&self, _code: u32) -> Option<String> {
        None
    }

    fn ntstatus_text(&self, _status: u32) -> Option<String> {
        None
    }
}
