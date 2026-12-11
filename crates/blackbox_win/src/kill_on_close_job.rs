use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::process::Child;
use std::ptr;

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

use crate::win_error::WinError;

/// A job object whose processes Windows ends when its last handle closes, which happens when
/// this process ends, however it ends. The `PawnIO` worker goes in one, so a recorder that is
/// killed or crashes doesn't leave a worker behind.
#[derive(Debug)]
pub(crate) struct KillOnCloseJob {
    job: OwnedHandle,
}

impl KillOnCloseJob {
    /// A new job with no processes in it.
    ///
    /// # Errors
    ///
    /// Returns the error of `CreateJobObjectW` or `SetInformationJobObject`.
    #[expect(
        unsafe_code,
        reason = "CreateJobObjectW and SetInformationJobObject are Win32 calls"
    )]
    pub(crate) fn try_new() -> Result<Self, WinError> {
        use std::os::windows::io::FromRawHandle as _;

        // SAFETY: Null attributes and a null name make an unnamed job with the default access.
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return Err(WinError::last("CreateJobObjectW"));
        }
        // SAFETY: The handle is new and nothing else owns it.
        let job = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: The structure is the one the information class names, with its size, and
        // lives through the call.
        let set = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                u32::try_from(size_of_val(&limits)).unwrap_or(u32::MAX),
            )
        };
        if set == 0 {
            return Err(WinError::last("SetInformationJobObject"));
        }
        Ok(Self { job })
    }

    /// Puts `child` in the job.
    ///
    /// # Errors
    ///
    /// Returns the error of `AssignProcessToJobObject`.
    #[expect(unsafe_code, reason = "AssignProcessToJobObject is a Win32 call")]
    pub(crate) fn assign(&self, child: &Child) -> Result<(), WinError> {
        let (job, process) = (self.job.as_raw_handle(), child.as_raw_handle());
        // SAFETY: Both handles are open: the job this value owns and the child's process.
        let assigned = unsafe { AssignProcessToJobObject(job, process) };
        if assigned == 0 {
            return Err(WinError::last("AssignProcessToJobObject"));
        }
        Ok(())
    }
}
