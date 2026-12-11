use std::collections::HashMap;
use std::ptr;

use blackbox_core::decode::{EventMessage, EventRecord, EventXmlError};
use windows_sys::Win32::Foundation::{
    ERROR_EVT_MAX_INSERTS_REACHED, ERROR_EVT_UNRESOLVED_PARAMETER_INSERT,
    ERROR_EVT_UNRESOLVED_VALUE_INSERT, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS,
};
use windows_sys::Win32::System::EventLog::{
    EVT_HANDLE, EvtClose, EvtFormatMessage, EvtFormatMessageEvent, EvtNext,
    EvtOpenPublisherMetadata, EvtQuery, EvtQueryChannelPath, EvtQueryForwardDirection, EvtRender,
    EvtRenderEventXml,
};

use crate::wide;
use crate::win_error::WinError;

/// How many events `EvtNext` hands back at a time.
const BATCH: usize = 32;

/// `INFINITE`: `EvtNext` on a query returns once events are read, so it never waits long.
const NO_TIMEOUT: u32 = u32::MAX;

/// An event log handle, closed when dropped.
#[derive(Debug)]
struct EvtHandle(EVT_HANDLE);

impl Drop for EvtHandle {
    #[expect(unsafe_code, reason = "EvtClose is a Win32 call")]
    fn drop(&mut self) {
        // SAFETY: The handle came from an Evt function and nothing uses it after this.
        unsafe { EvtClose(self.0) };
    }
}

/// Reads the events in `channel` that `xpath` selects, oldest first, each rendered as XML
/// with its message.
///
/// An event whose XML doesn't read as an event is kept as its error, so one damaged event
/// doesn't hide the others. A message that can't be formatted, such as one whose provider's
/// message file is gone, is kept as the reason.
///
/// # Errors
///
/// Returns the error of `EvtQuery`, `EvtNext` or `EvtRender`, such as access denied for a
/// channel the user can't read.
pub fn read_events(
    channel: &str,
    xpath: &str,
) -> Result<Vec<Result<EventRecord, EventXmlError>>, WinError> {
    let query = open_query(channel, xpath)?;
    let mut publishers = Publishers::default();
    let mut events = Vec::new();
    loop {
        let batch = next_batch(&query)?;
        if batch.is_empty() {
            return Ok(events);
        }
        for event in batch {
            let xml = render_xml(&event)?;
            let parsed = EventRecord::from_xml(&xml, EventMessage::Unavailable(String::new()));
            events.push(parsed.map(|mut record| {
                record.message = publishers.message(&record.provider, &event);
                record
            }));
        }
    }
}

#[expect(unsafe_code, reason = "EvtQuery is a Win32 call")]
fn open_query(channel: &str, xpath: &str) -> Result<EvtHandle, WinError> {
    let path = wide::wide(channel.as_ref());
    let query = wide::wide(xpath.as_ref());
    // SAFETY: A null session is the local machine, and both strings are NUL-terminated.
    let handle = unsafe {
        EvtQuery(
            0,
            path.as_ptr(),
            query.as_ptr(),
            EvtQueryChannelPath | EvtQueryForwardDirection,
        )
    };
    if handle == 0 {
        return Err(WinError::last("EvtQuery"));
    }
    Ok(EvtHandle(handle))
}

/// The next events of `query`, or none at its end.
#[expect(unsafe_code, reason = "EvtNext is a Win32 call")]
fn next_batch(query: &EvtHandle) -> Result<Vec<EvtHandle>, WinError> {
    let mut handles = [0_isize; BATCH];
    let mut returned = 0_u32;
    let size = u32::try_from(BATCH).unwrap_or(u32::MAX);
    // SAFETY: `handles` holds `size` slots, and `returned` receives how many were filled.
    let read = unsafe {
        EvtNext(
            query.0,
            size,
            handles.as_mut_ptr(),
            NO_TIMEOUT,
            0,
            &raw mut returned,
        )
    };
    if read == 0 {
        let error = WinError::last("EvtNext");
        return if error.code() == ERROR_NO_MORE_ITEMS {
            Ok(Vec::new())
        } else {
            Err(error)
        };
    }
    let count = usize::try_from(returned).unwrap_or(0).min(BATCH);
    Ok(handles[..count]
        .iter()
        .map(|&handle| EvtHandle(handle))
        .collect())
}

/// The event's XML, as `EvtRender` writes it.
#[expect(unsafe_code, reason = "EvtRender is a Win32 call")]
fn render_xml(event: &EvtHandle) -> Result<String, WinError> {
    let mut used = 0_u32;
    let mut properties = 0_u32;
    // SAFETY: A null context with EvtRenderEventXml renders the whole event; a zero-size null
    // buffer asks only for the size, which `used` receives in bytes.
    let sized = unsafe {
        EvtRender(
            0,
            event.0,
            EvtRenderEventXml,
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
            event.0,
            EvtRenderEventXml,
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

/// Each provider's metadata, opened once, or the error that opening it gave.
#[derive(Debug, Default)]
struct Publishers {
    opened: HashMap<String, Result<EvtHandle, WinError>>,
}

impl Publishers {
    /// The message of `event`, from `provider`.
    fn message(&mut self, provider: &str, event: &EvtHandle) -> EventMessage {
        let metadata = self
            .opened
            .entry(provider.to_owned())
            .or_insert_with(|| open_publisher(provider));
        match metadata {
            Ok(metadata) => format_message(metadata, event),
            Err(error) => EventMessage::Unavailable(format!(
                "the provider's metadata can't be opened: {error}"
            )),
        }
    }
}

#[expect(unsafe_code, reason = "EvtOpenPublisherMetadata is a Win32 call")]
fn open_publisher(provider: &str) -> Result<EvtHandle, WinError> {
    let name = wide::wide(provider.as_ref());
    // SAFETY: A null session is the local machine, the name is NUL-terminated, a null log file
    // path reads the installed provider, and locale 0 is the user's.
    let handle = unsafe { EvtOpenPublisherMetadata(0, name.as_ptr(), ptr::null(), 0, 0) };
    if handle == 0 {
        return Err(WinError::last("EvtOpenPublisherMetadata"));
    }
    Ok(EvtHandle(handle))
}

/// The event's message, formatted by its provider's metadata. Windows still writes the
/// message when an insert can't be resolved, so that counts as a message.
#[expect(unsafe_code, reason = "EvtFormatMessage is a Win32 call")]
fn format_message(metadata: &EvtHandle, event: &EvtHandle) -> EventMessage {
    let mut used = 0_u32;
    // SAFETY: Both handles are open; no values are passed; a zero-size null buffer asks only
    // for the size, which `used` receives in UTF-16 units.
    let sized = unsafe {
        EvtFormatMessage(
            metadata.0,
            event.0,
            0,
            0,
            ptr::null(),
            EvtFormatMessageEvent,
            0,
            ptr::null_mut(),
            &raw mut used,
        )
    };
    if sized == 0 {
        let error = WinError::last("EvtFormatMessage");
        if !is_partial(error.code()) && error.code() != ERROR_INSUFFICIENT_BUFFER {
            return EventMessage::Unavailable(error.to_string());
        }
    }
    let mut buffer = vec![0_u16; usize::try_from(used).unwrap_or(0)];
    let size = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
    // SAFETY: The buffer holds `size` UTF-16 units, the size the first call asked for.
    let formatted = unsafe {
        EvtFormatMessage(
            metadata.0,
            event.0,
            0,
            0,
            ptr::null(),
            EvtFormatMessageEvent,
            size,
            buffer.as_mut_ptr(),
            &raw mut used,
        )
    };
    if formatted == 0 {
        let error = WinError::last("EvtFormatMessage");
        if !is_partial(error.code()) {
            return EventMessage::Unavailable(error.to_string());
        }
    }
    let text = wide::from_wide(&buffer);
    let text = text.trim();
    if text.is_empty() {
        EventMessage::Unavailable("the provider's message is empty".to_owned())
    } else {
        EventMessage::Text(text.to_owned())
    }
}

/// Whether `code` is one of the errors after which `EvtFormatMessage` still wrote the
/// message, with an insert left unresolved.
fn is_partial(code: u32) -> bool {
    matches!(
        code,
        ERROR_EVT_UNRESOLVED_VALUE_INSERT
            | ERROR_EVT_UNRESOLVED_PARAMETER_INSERT
            | ERROR_EVT_MAX_INSERTS_REACHED
    )
}

#[cfg(test)]
mod tests {
    use blackbox_core::decode::EventMessage;

    #[test]
    fn the_system_log_reads_with_messages() {
        let events = super::read_events(
            "System",
            "*[System[Provider[@Name='Microsoft-Windows-Kernel-General'] and (EventID=12 or \
             EventID=13)]]",
        )
        .expect("every user can read the System log");
        let first = events
            .first()
            .expect("Windows logs Kernel-General 12 at every start")
            .as_ref()
            .expect("the XML reads as an event");
        assert_eq!(
            first.provider, "Microsoft-Windows-Kernel-General",
            "provider"
        );
        assert!(matches!(first.event_id, 12 | 13), "id {}", first.event_id);
        assert!(
            matches!(first.message, EventMessage::Text(_)),
            "Kernel-General's manifest renders: {:?}",
            first.message
        );
        let record_ids: Vec<u64> = events
            .iter()
            .filter_map(|event| event.as_ref().ok())
            .map(|event| event.record_id)
            .collect();
        assert!(record_ids.is_sorted(), "oldest first: {record_ids:?}");
    }

    #[test]
    fn a_bad_query_is_an_error() {
        assert!(
            super::read_events("System", "*[System[").is_err(),
            "not XPath"
        );
        assert!(
            super::read_events("No-Such-Channel/Operational", "*").is_err(),
            "no such channel"
        );
    }
}
