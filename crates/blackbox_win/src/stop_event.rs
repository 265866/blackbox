use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::ptr;
use std::time::Duration;

use blackbox_core::{Tick, Ticker};
use windows_sys::Win32::Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, INFINITE,
    SetEvent, SetWaitableTimer, TIMER_ALL_ACCESS, WaitForMultipleObjects, WaitForSingleObject,
};

use crate::win_error::WinError;

/// A manual-reset event that tells every recorder thread to stop. Ctrl+C, the service's stop
/// request and `--duration` all signal it.
#[derive(Debug)]
pub struct StopEvent {
    event: OwnedHandle,
}

/// A periodic high-resolution waitable timer paired with a handle to a [`StopEvent`].
#[derive(Debug)]
pub struct PeriodicTimer {
    timer: OwnedHandle,
    stop: StopEvent,
}

impl StopEvent {
    /// A new event, not signaled.
    ///
    /// # Errors
    ///
    /// Returns the error of `CreateEventW`.
    #[expect(unsafe_code, reason = "CreateEventW is a Win32 call")]
    pub fn try_new() -> Result<Self, WinError> {
        // SAFETY: Null security attributes and a null name are allowed; the call has no other
        // pointers.
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if event.is_null() {
            return Err(WinError::last("CreateEventW"));
        }
        // SAFETY: CreateEventW returned a new handle that nothing else owns.
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        Ok(Self { event })
    }

    /// Another handle to the same event, for a thread or callback that outlives this one.
    ///
    /// # Errors
    ///
    /// Returns the error of `DuplicateHandle`.
    pub fn try_clone(&self) -> Result<Self, WinError> {
        let event = self
            .event
            .try_clone()
            .map_err(|error| WinError::from_io("DuplicateHandle", &error))?;
        Ok(Self { event })
    }

    /// Tells every waiter to stop.
    ///
    /// # Errors
    ///
    /// Returns the error of `SetEvent`.
    #[expect(unsafe_code, reason = "SetEvent is a Win32 call")]
    pub fn signal(&self) -> Result<(), WinError> {
        // SAFETY: The handle is a valid event this value owns.
        if unsafe { SetEvent(self.raw()) } == 0 {
            return Err(WinError::last("SetEvent"));
        }
        Ok(())
    }

    /// Waits until the event is signaled or `timeout` passes, and returns whether it was
    /// signaled.
    #[expect(unsafe_code, reason = "WaitForSingleObject is a Win32 call")]
    #[must_use]
    pub fn wait_timeout(&self, timeout: Duration) -> bool {
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(INFINITE - 1);
        // SAFETY: The handle is a valid event this value owns.
        unsafe { WaitForSingleObject(self.raw(), millis) == WAIT_OBJECT_0 }
    }

    /// A timer that ticks every `period` until this event is signaled.
    ///
    /// # Errors
    ///
    /// Returns the error of creating or setting the timer, or of duplicating the event.
    #[expect(
        unsafe_code,
        reason = "the waitable timer is created and set by Win32 calls"
    )]
    pub fn ticker(&self, period: Duration) -> Result<PeriodicTimer, WinError> {
        // SAFETY: Null security attributes and a null name are allowed.
        let mut timer = unsafe {
            CreateWaitableTimerExW(
                ptr::null(),
                ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            )
        };
        if timer.is_null() {
            timer =
                // SAFETY: As above, without the high-resolution flag that Windows before 10
                // 1803 lacks.
                unsafe { CreateWaitableTimerExW(ptr::null(), ptr::null(), 0, TIMER_ALL_ACCESS) };
        }
        if timer.is_null() {
            return Err(WinError::last("CreateWaitableTimerExW"));
        }
        // SAFETY: CreateWaitableTimerExW returned a new handle that nothing else owns.
        let timer = unsafe { OwnedHandle::from_raw_handle(timer) };
        let hundred_nanos = i64::try_from(period.as_nanos() / 100).unwrap_or(i64::MAX);
        let due = -hundred_nanos;
        let period_millis = i32::try_from(period.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: The timer handle is valid, `due` lives across the call, and no completion
        // routine is passed.
        let set = unsafe {
            SetWaitableTimer(
                timer.as_raw_handle(),
                &raw const due,
                period_millis,
                None,
                ptr::null(),
                0,
            )
        };
        if set == 0 {
            return Err(WinError::last("SetWaitableTimer"));
        }
        Ok(PeriodicTimer {
            timer,
            stop: self.try_clone()?,
        })
    }

    /// The event handle, given up by this value.
    pub(crate) fn into_handle(self) -> OwnedHandle {
        self.event
    }

    pub(crate) fn raw(&self) -> HANDLE {
        self.event.as_raw_handle()
    }
}

impl Ticker for PeriodicTimer {
    #[expect(unsafe_code, reason = "WaitForMultipleObjects is a Win32 call")]
    fn wait(&mut self) -> Tick {
        let handles = [self.stop.raw(), self.timer.as_raw_handle()];
        // SAFETY: Both handles stay valid for the call, since `self` owns both.
        let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
        if result == WAIT_OBJECT_0 + 1 {
            Tick::Due
        } else {
            if result == WAIT_FAILED {
                tracing::error!(
                    error = %WinError::last("WaitForMultipleObjects"),
                    "a recorder timer failed; stopping"
                );
            }
            Tick::Stop
        }
    }
}
