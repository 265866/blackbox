use std::os::windows::io::{AsRawHandle as _, OwnedHandle};
use std::ptr;
use std::time::Duration;

use blackbox_core::decode::EventMessage;
use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_OPERATION, ERROR_NO_MORE_ITEMS, ERROR_TIMEOUT, HANDLE,
    WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::EventLog::{
    EvtCreateBookmark, EvtNext, EvtRender, EvtRenderBookmark, EvtSubscribe,
    EvtSubscribeStartAfterBookmark, EvtSubscribeStartAtOldestRecord, EvtUpdateBookmark,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects,
};

use crate::event_reader::{self, EvtHandle, Publishers};
use crate::stop_event::StopEvent;
use crate::wide;
use crate::win_error::WinError;

/// A subscription to the events of one channel that an `XPath` filter selects, read in order
/// from a bookmark, with the bookmark moved past each event read.
///
/// It is a pull subscription: Windows signals an event object when events are waiting, and
/// [`EventSubscription::next_batch`] takes them. Without a bookmark it starts at the oldest
/// event in the channel, so the first start reads the whole log. With one, it starts after the
/// bookmarked event, so events logged while the recorder was stopped are read when it starts.
/// When the bookmarked event is gone, as after the log was cleared, Windows starts at the event
/// closest after it.
#[derive(Debug)]
pub struct EventSubscription {
    channel: String,
    subscription: EvtHandle,
    signal: OwnedHandle,
    bookmark: EvtHandle,
    publishers: Publishers,
}

/// One event a subscription handed over: its handle, for its message and the bookmark, and its
/// XML or why it couldn't be rendered.
#[derive(Debug)]
pub struct SubscribedEvent {
    handle: EvtHandle,
    /// The event's XML, as `EvtRender` writes it, or the render's error.
    pub xml: Result<String, WinError>,
}

/// Why [`EventSubscription::wait`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionWake {
    /// The stop event was signaled.
    Stop,
    /// A subscription has events waiting.
    Events,
    /// The timeout passed.
    Timeout,
}

impl EventSubscription {
    /// Subscribes to the events in `channel` that `xpath` selects, after the event `bookmark`
    /// marks, or from the oldest one.
    ///
    /// # Errors
    ///
    /// Returns the error of `EvtSubscribe`, such as access denied for a channel the account
    /// can't read or a channel that doesn't exist, or of making the bookmark or the signal.
    #[expect(unsafe_code, reason = "CreateEventW and EvtSubscribe are Win32 calls")]
    pub fn open(channel: &str, xpath: &str, bookmark: Option<&str>) -> Result<Self, WinError> {
        use std::os::windows::io::FromRawHandle as _;

        let bookmark_handle = create_bookmark(bookmark)?;
        // SAFETY: A manual-reset event, signaled at first so the first wait reads at once, with
        // no name and default security.
        let signal = unsafe { CreateEventW(ptr::null(), 1, 1, ptr::null()) };
        if signal.is_null() {
            return Err(WinError::last("CreateEventW"));
        }
        // SAFETY: CreateEventW returned a new handle that nothing else owns.
        let signal = unsafe { OwnedHandle::from_raw_handle(signal) };
        let path = wide::wide(channel.as_ref());
        let query = wide::wide(xpath.as_ref());
        let flags = if bookmark.is_some() {
            EvtSubscribeStartAfterBookmark
        } else {
            EvtSubscribeStartAtOldestRecord
        };
        // SAFETY: A null session is the local machine; the signal and bookmark handles are live,
        // both strings are NUL-terminated, and a pull subscription takes no callback or context.
        let subscription = unsafe {
            EvtSubscribe(
                0,
                signal.as_raw_handle(),
                path.as_ptr(),
                query.as_ptr(),
                if bookmark.is_some() {
                    bookmark_handle.0
                } else {
                    0
                },
                ptr::null(),
                None,
                flags,
            )
        };
        if subscription == 0 {
            return Err(WinError::last("EvtSubscribe"));
        }
        Ok(Self {
            channel: channel.to_owned(),
            subscription: EvtHandle(subscription),
            signal,
            bookmark: bookmark_handle,
            publishers: Publishers::default(),
        })
    }

    /// The channel it reads.
    #[must_use]
    pub fn channel(&self) -> &str {
        &self.channel
    }

    /// Waits until one of `subscriptions` has events, `stop` is signaled, or `timeout` passes.
    #[expect(unsafe_code, reason = "WaitForMultipleObjects is a Win32 call")]
    #[must_use]
    pub fn wait(subscriptions: &[&Self], stop: &StopEvent, timeout: Duration) -> SubscriptionWake {
        let mut handles: Vec<HANDLE> = vec![stop.raw()];
        handles.extend(
            subscriptions
                .iter()
                .map(|subscription| subscription.signal.as_raw_handle()),
        );
        handles.truncate(64);
        let count = u32::try_from(handles.len()).unwrap_or(1);
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: Every handle is live for the call: the stop event's and the subscriptions'
        // signals are owned by values borrowed here.
        let result = unsafe { WaitForMultipleObjects(count, handles.as_ptr(), 0, millis) };
        match result {
            WAIT_OBJECT_0 => SubscriptionWake::Stop,
            WAIT_FAILED => {
                tracing::error!(
                    error = %WinError::last("WaitForMultipleObjects"),
                    "waiting for events failed; event capture stops"
                );
                SubscriptionWake::Stop
            }
            WAIT_TIMEOUT => SubscriptionWake::Timeout,
            _ => SubscriptionWake::Events,
        }
    }

    /// Takes up to `max` waiting events, oldest first, or none when none are waiting. The
    /// signal is reset before reading, so an event that arrives meanwhile signals it again.
    ///
    /// `EvtNext` reports no events waiting as `ERROR_NO_MORE_ITEMS` once, then as
    /// `ERROR_INVALID_OPERATION` until another event arrives, which it still delivers.
    ///
    /// # Errors
    ///
    /// Returns the error of `EvtNext`, other than that no events are waiting.
    #[expect(unsafe_code, reason = "ResetEvent and EvtNext are Win32 calls")]
    pub fn next_batch(&mut self, max: usize) -> Result<Vec<SubscribedEvent>, WinError> {
        // SAFETY: The signal is a live event this value owns.
        if unsafe { ResetEvent(self.signal.as_raw_handle()) } == 0 {
            return Err(WinError::last("ResetEvent"));
        }
        let mut handles = vec![0_isize; max.clamp(1, 1024)];
        let mut returned = 0_u32;
        let size = u32::try_from(handles.len()).unwrap_or(1);
        // SAFETY: `handles` holds `size` slots and `returned` receives how many were filled; a
        // zero timeout returns at once.
        let read = unsafe {
            EvtNext(
                self.subscription.0,
                size,
                handles.as_mut_ptr(),
                0,
                0,
                &raw mut returned,
            )
        };
        if read == 0 {
            let error = WinError::last("EvtNext");
            return if matches!(
                error.code(),
                ERROR_NO_MORE_ITEMS | ERROR_INVALID_OPERATION | ERROR_TIMEOUT
            ) {
                Ok(Vec::new())
            } else {
                Err(error)
            };
        }
        let count = usize::try_from(returned).unwrap_or(0).min(handles.len());
        // SAFETY: The signal is a live event this value owns.
        if count == handles.len() && unsafe { SetEvent(self.signal.as_raw_handle()) } == 0 {
            tracing::warn!(
                error = %WinError::last("SetEvent"),
                channel = self.channel,
                "a full batch couldn't signal that more events may wait; the next periodic \
                 wake reads them"
            );
        }
        Ok(handles[..count]
            .iter()
            .map(|&handle| {
                let handle = EvtHandle(handle);
                let xml = event_reader::render_xml(&handle);
                SubscribedEvent { handle, xml }
            })
            .collect())
    }

    /// The message of `event`, which `provider` logged, as Event Viewer shows it.
    pub fn message(&mut self, event: &SubscribedEvent, provider: &str) -> EventMessage {
        self.publishers.message(provider, &event.handle)
    }

    /// Moves the bookmark past `event`.
    ///
    /// # Errors
    ///
    /// Returns the error of `EvtUpdateBookmark`.
    #[expect(unsafe_code, reason = "EvtUpdateBookmark is a Win32 call")]
    pub fn mark_read(&mut self, event: &SubscribedEvent) -> Result<(), WinError> {
        // SAFETY: Both handles are live and owned by values borrowed here.
        if unsafe { EvtUpdateBookmark(self.bookmark.0, event.handle.0) } == 0 {
            return Err(WinError::last("EvtUpdateBookmark"));
        }
        Ok(())
    }

    /// The bookmark as XML, to save and pass to [`EventSubscription::open`] next time.
    ///
    /// # Errors
    ///
    /// Returns the error of `EvtRender`.
    #[expect(unsafe_code, reason = "EvtRender is a Win32 call")]
    pub fn bookmark(&self) -> Result<String, WinError> {
        let mut used = 0_u32;
        let mut properties = 0_u32;
        // SAFETY: A zero-size null buffer asks only for the size, which `used` receives in
        // bytes.
        let sized = unsafe {
            EvtRender(
                0,
                self.bookmark.0,
                EvtRenderBookmark,
                0,
                ptr::null_mut(),
                &raw mut used,
                &raw mut properties,
            )
        };
        if sized == 0 {
            let error = WinError::last("EvtRender");
            if error.code() != ERROR_INSUFFICIENT_BUFFER {
                return Err(error);
            }
        }
        let mut buffer = vec![0_u16; usize::try_from(used).unwrap_or(0).div_ceil(2)];
        let bytes = u32::try_from(buffer.len() * 2).unwrap_or(u32::MAX);
        // SAFETY: The buffer holds `bytes` bytes, the size the first call asked for.
        let rendered = unsafe {
            EvtRender(
                0,
                self.bookmark.0,
                EvtRenderBookmark,
                bytes,
                buffer.as_mut_ptr().cast(),
                &raw mut used,
                &raw mut properties,
            )
        };
        if rendered == 0 {
            return Err(WinError::last("EvtRender"));
        }
        Ok(wide::from_wide(&buffer))
    }
}

/// A bookmark from its saved XML, or an empty one.
#[expect(unsafe_code, reason = "EvtCreateBookmark is a Win32 call")]
fn create_bookmark(xml: Option<&str>) -> Result<EvtHandle, WinError> {
    let text = xml.map(|xml| wide::wide(xml.as_ref()));
    // SAFETY: The XML is NUL-terminated and outlives the call; null makes an empty bookmark.
    let handle = unsafe { EvtCreateBookmark(text.as_ref().map_or(ptr::null(), Vec::as_ptr)) };
    if handle == 0 {
        return Err(WinError::last("EvtCreateBookmark"));
    }
    Ok(EvtHandle(handle))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{EventSubscription, SubscriptionWake};
    use crate::stop_event::StopEvent;

    const QUERY: &str = "*[System[Provider[@Name='Microsoft-Windows-Kernel-General'] and \
                         (EventID=12 or EventID=13)]]";

    #[test]
    fn a_bookmark_resumes_after_the_last_event_read() {
        let stop = StopEvent::try_new().expect("an event");
        let mut subscription =
            EventSubscription::open("System", QUERY, None).expect("every user reads System");
        assert_eq!(
            EventSubscription::wait(&[&subscription], &stop, Duration::from_secs(5)),
            SubscriptionWake::Events,
            "the backlog is waiting"
        );
        let mut read = 0;
        loop {
            let batch = subscription.next_batch(16).expect("reads");
            if batch.is_empty() {
                break;
            }
            for event in &batch {
                assert!(event.xml.is_ok(), "{:?}", event.xml);
                subscription.mark_read(event).expect("the bookmark moves");
                read += 1;
            }
        }
        assert!(read > 0, "Windows logs Kernel-General 12 at every start");
        assert!(
            subscription.next_batch(16).expect("reads again").is_empty(),
            "a drained subscription stays empty"
        );
        let bookmark = subscription.bookmark().expect("renders");
        assert!(bookmark.contains("Channel='System'"), "{bookmark}");
        drop(subscription);
        let mut resumed =
            EventSubscription::open("System", QUERY, Some(&bookmark)).expect("resumes");
        assert!(
            resumed.next_batch(16).expect("reads").is_empty(),
            "nothing new since the bookmark"
        );
    }

    #[test]
    fn a_channel_that_doesnt_exist_is_an_error() {
        assert!(
            EventSubscription::open("No-Such-Channel/Operational", "*", None).is_err(),
            "no such channel"
        );
    }
}
