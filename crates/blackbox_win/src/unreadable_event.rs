use blackbox_core::decode::EventXmlError;

use crate::win_error::WinError;

/// Why one event in a query couldn't be read. The read goes on with the next event.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnreadableEvent {
    /// `EvtRender` couldn't render the event as XML.
    #[error("the event can't be rendered: {0}")]
    Render(WinError),
    /// The rendered XML doesn't read as an event.
    #[error(transparent)]
    Xml(#[from] EventXmlError),
}
