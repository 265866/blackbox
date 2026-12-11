use std::mem;

use crate::pawnio::planned_channel::PlannedChannel;
use crate::pawnio::wire_error::WireError;
use crate::pawnio::worker_line::WorkerLine;

/// What a `PawnIO` worker said when it started: its channels, or why it has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handshake {
    /// It reads these channels, fast lane first, and takes requests.
    Ready {
        /// Every channel, in the order its lane's values come.
        channels: Vec<PlannedChannel>,
        /// What it found, such as the driver version.
        detail: String,
    },
    /// Nothing to read here.
    Absent {
        /// What is missing.
        reason: String,
    },
    /// It should work here but doesn't.
    Failed {
        /// What failed.
        reason: String,
    },
}

/// Reads a worker's first lines, one at a time, into its [`Handshake`].
#[derive(Debug, Default)]
pub struct HandshakeReader {
    header: bool,
    channels: Vec<PlannedChannel>,
}

impl HandshakeReader {
    /// Takes the next line, without its line ending, and returns the handshake once `line`
    /// completes it.
    ///
    /// # Errors
    ///
    /// Returns an error for a line that isn't a message, a first line that isn't the header,
    /// or a message that doesn't belong in a handshake, such as `values`.
    pub fn accept(&mut self, line: &str) -> Result<Option<Handshake>, WireError> {
        let message = WorkerLine::parse(line)?;
        if !self.header {
            return if message == WorkerLine::Header {
                self.header = true;
                Ok(None)
            } else {
                Err(WireError::new(format!(
                    "the first line {line:?} isn't the protocol header"
                )))
            };
        }
        match message {
            WorkerLine::Channel(channel) => {
                if self.channels.iter().any(|known| known.key == channel.key) {
                    return Err(WireError::new(format!(
                        "the channel {} is listed twice",
                        channel.key
                    )));
                }
                self.channels.push(channel);
                Ok(None)
            }
            WorkerLine::Ready { detail } => Ok(Some(Handshake::Ready {
                channels: mem::take(&mut self.channels),
                detail,
            })),
            WorkerLine::Absent { reason } => Ok(Some(Handshake::Absent { reason })),
            WorkerLine::Failed { reason } => Ok(Some(Handshake::Failed { reason })),
            WorkerLine::Header | WorkerLine::Values { .. } | WorkerLine::Error { .. } => Err(
                WireError::new(format!("{line:?} doesn't belong in the handshake")),
            ),
        }
    }
}
