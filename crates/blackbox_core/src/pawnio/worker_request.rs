use std::fmt::{self, Display, Formatter};

use crate::pawnio::lane::Lane;
use crate::pawnio::wire_error::WireError;

/// What the recorder asks its `PawnIO` worker for, one line on the worker's standard input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerRequest {
    /// `read fast` or `read slow`: read every channel of the lane once.
    Read(Lane),
}

impl WorkerRequest {
    /// The request `line` holds, without its line ending.
    ///
    /// # Errors
    ///
    /// Returns an error for any other line.
    pub fn parse(line: &str) -> Result<Self, WireError> {
        line.strip_prefix("read ")
            .and_then(Lane::from_word)
            .map(Self::Read)
            .ok_or_else(|| WireError::new(format!("an unknown request {line:?}")))
    }
}

impl Display for WorkerRequest {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(lane) => write!(f, "read {lane}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::WorkerRequest;
    use crate::pawnio::lane::Lane;

    #[test]
    fn requests_survive_their_line() {
        for request in [
            WorkerRequest::Read(Lane::Fast),
            WorkerRequest::Read(Lane::Slow),
        ] {
            assert_eq!(
                WorkerRequest::parse(&request.to_string()),
                Ok(request),
                "{request}"
            );
        }
        assert_eq!(
            WorkerRequest::Read(Lane::Fast).to_string(),
            "read fast",
            "the wire form"
        );
    }

    #[test]
    fn anything_else_is_refused() {
        for line in ["", "read", "read medium", "write fast", "read fast "] {
            assert!(WorkerRequest::parse(line).is_err(), "{line:?}");
        }
    }
}
