use std::error::Error;
use std::io;
use std::time::Duration;

use blackbox_core::decode::{CrashQuery, DecodeReport, DecodedEvent, NoMessages};
use blackbox_win::{LocalZone, SystemMessages};

use crate::invocation::DecodeOutput;
use crate::reading;
use crate::terminal::Terminal;

/// `blackbox decode`: the WHEA errors, bug checks and unexpected restarts in the System log,
/// decoded and fingerprinted, oldest first.
pub(crate) fn decode(
    since: Option<Duration>,
    output: DecodeOutput,
    terminal: Option<Terminal>,
) -> Result<(), Box<dyn Error>> {
    use std::io::Write as _;

    let query = CrashQuery { since };
    let read = blackbox_win::read_events(CrashQuery::CHANNEL, &query.xpath())
        .map_err(|error| format!("the System log can't be read: {error}"))?;
    let mut events = Vec::with_capacity(read.len());
    let mut unreadable = Vec::new();
    let messages = SystemMessages::open();
    for event in read {
        match event {
            Ok(event) => events.push(match &messages {
                Ok(messages) => DecodedEvent::decode(event, messages),
                Err(_) => DecodedEvent::decode(event, &NoMessages),
            }),
            Err(error) => unreadable.push(error),
        }
    }
    let zone = LocalZone::current();
    let report = DecodeReport {
        events: &events,
        zone: reading::local_zone(zone.as_ref()),
    };
    let mut out = io::stdout().lock();
    match output {
        DecodeOutput::Json => writeln!(out, "{}", report.to_json())?,
        DecodeOutput::Text => {
            if let Some(terminal) = terminal {
                terminal.title(&mut out, "System log")?;
            }
            if events.is_empty() {
                let text = format!(
                    "No WHEA-Logger, BugCheck 1001 or Kernel-Power 41 events in the System log{}.\n",
                    reading::time_range(since)
                );
                Terminal::report(terminal, &mut out, text)?;
            } else {
                Terminal::report(terminal, &mut out, report)?;
            }
        }
    }
    drop(out);
    let mut err = io::stderr().lock();
    if let Err(error) = &messages {
        writeln!(
            err,
            "warning: bug check names and NTSTATUS texts are unavailable: {error}"
        )?;
    }
    for error in unreadable {
        writeln!(err, "warning: an event was skipped: {error}")?;
    }
    Ok(())
}
