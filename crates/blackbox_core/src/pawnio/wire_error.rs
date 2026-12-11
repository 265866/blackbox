/// A line between the recorder and its `PawnIO` worker that doesn't follow the protocol.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the PawnIO worker protocol was broken: {message}")]
pub struct WireError {
    message: String,
}

impl WireError {
    /// An error that says what was wrong, with the line.
    pub fn new(message: String) -> Self {
        Self { message }
    }
}
