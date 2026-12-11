use std::time::Duration;

use crate::decode::decoded_event::{KERNEL_POWER_PROVIDER, WER_PROVIDER, WHEA_PROVIDER};

/// The event log query for the events `blackbox decode` reads: every WHEA-Logger event,
/// `BugCheck` event 1001 and Kernel-Power event 41, all in the System log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrashQuery {
    /// How far back to read, or `None` for the whole log.
    pub since: Option<Duration>,
}

impl CrashQuery {
    /// The log the events are in.
    pub const CHANNEL: &'static str = "System";

    /// The `XPath` filter `EvtQuery` takes, in the subset of `XPath` 1.0 the event log reads.
    /// `timediff` counts milliseconds back from now.
    #[must_use]
    pub fn xpath(&self) -> String {
        let providers = format!(
            "(Provider[@Name='{WHEA_PROVIDER}'] or (Provider[@Name='{WER_PROVIDER}'] and \
             EventID=1001) or (Provider[@Name='{KERNEL_POWER_PROVIDER}'] and EventID=41))"
        );
        match self.since {
            Some(since) => format!(
                "*[System[{providers} and TimeCreated[timediff(@SystemTime) <= {}]]]",
                since.as_millis()
            ),
            None => format!("*[System[{providers}]]"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::CrashQuery;

    #[test]
    fn the_filter_names_the_three_providers_and_the_time() {
        let all = CrashQuery { since: None }.xpath();
        assert_eq!(
            all,
            "*[System[(Provider[@Name='Microsoft-Windows-WHEA-Logger'] or \
             (Provider[@Name='Microsoft-Windows-WER-SystemErrorReporting'] and EventID=1001) or \
             (Provider[@Name='Microsoft-Windows-Kernel-Power'] and EventID=41))]]",
            "every time"
        );
        let recent = CrashQuery {
            since: Some(Duration::from_hours(60 * 24)),
        }
        .xpath();
        assert!(
            recent.ends_with(" and TimeCreated[timediff(@SystemTime) <= 5184000000]]]"),
            "60 days in milliseconds: {recent}"
        );
    }
}
