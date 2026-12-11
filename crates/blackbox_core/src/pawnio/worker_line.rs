use std::fmt::{self, Display, Formatter};

use crate::channel::Prominence;
use crate::pawnio::lane::Lane;
use crate::pawnio::planned_channel::PlannedChannel;
use crate::pawnio::wire_error::WireError;
use crate::unit::Unit;

/// The first line every worker writes, which names the protocol and its version.
const HEADER: &str = "blackbox-pawnio 1";

/// One line the `PawnIO` worker writes on its standard output.
///
/// The protocol is plain text, one message per line: the header, then either `absent` or
/// `failed` with the reason, or a `channel` line per channel and `ready`; after that a `values`
/// or `error` line answers each request. A value is Rust's shortest decimal form of the
/// number, which reads back to the same `f64`, or `-` for none.
#[derive(Debug, Clone, PartialEq)]
pub enum WorkerLine {
    /// `blackbox-pawnio 1`.
    Header,
    /// `channel <lane> <unit> <prominence> <key>`.
    Channel(PlannedChannel),
    /// `ready <detail>`: every channel is listed, and the worker takes requests.
    Ready {
        /// What it found, for `blackbox status`, such as the driver and module versions.
        detail: String,
    },
    /// `absent <reason>`: nothing to read here. The worker exits.
    Absent {
        /// What is missing.
        reason: String,
    },
    /// `failed <reason>`: it should work here but doesn't. The worker exits.
    Failed {
        /// What failed.
        reason: String,
    },
    /// `values <lane> <value>...`: one read of a lane, a value per channel of the lane.
    Values {
        /// The lane read.
        lane: Lane,
        /// Each channel's value, `None` when its register couldn't be read.
        values: Vec<Option<f64>>,
    },
    /// `error <lane> <reason>`: no register of the lane could be read.
    Error {
        /// The lane asked for.
        lane: Lane,
        /// Why.
        reason: String,
    },
}

impl WorkerLine {
    /// The message `text`, one line without its line ending, holds.
    ///
    /// # Errors
    ///
    /// Returns an error for a line that isn't a message, or one with a field out of place.
    pub fn parse(text: &str) -> Result<Self, WireError> {
        let wrong = |what: &str| WireError::new(format!("{what} in {text:?}"));
        if text == HEADER {
            return Ok(Self::Header);
        }
        let (word, rest) = text.split_once(' ').ok_or_else(|| wrong("no message"))?;
        match word {
            "channel" => {
                let mut fields = rest.splitn(4, ' ');
                let lane = fields.next().and_then(Lane::from_word);
                let unit = fields.next().and_then(unit_of_word);
                let prominence = fields.next().and_then(prominence_of_word);
                let key = fields
                    .next()
                    .filter(|key| !key.is_empty() && !key.contains(' '));
                match (lane, unit, prominence, key) {
                    (Some(lane), Some(unit), Some(prominence), Some(key)) => {
                        Ok(Self::Channel(PlannedChannel {
                            lane,
                            unit,
                            prominence,
                            key: key.to_owned(),
                        }))
                    }
                    _ => Err(wrong("a malformed channel")),
                }
            }
            "ready" => Ok(Self::Ready {
                detail: rest.to_owned(),
            }),
            "absent" => Ok(Self::Absent {
                reason: rest.to_owned(),
            }),
            "failed" => Ok(Self::Failed {
                reason: rest.to_owned(),
            }),
            "values" => {
                let mut fields = rest.split(' ');
                let lane = fields
                    .next()
                    .and_then(Lane::from_word)
                    .ok_or_else(|| wrong("an unknown lane"))?;
                let mut values = Vec::new();
                for field in fields {
                    values.push(value_of_word(field).map_err(|()| wrong("a malformed value"))?);
                }
                Ok(Self::Values { lane, values })
            }
            "error" => {
                let (lane, reason) = rest.split_once(' ').unwrap_or((rest, ""));
                let lane = Lane::from_word(lane).ok_or_else(|| wrong("an unknown lane"))?;
                Ok(Self::Error {
                    lane,
                    reason: reason.to_owned(),
                })
            }
            _ => Err(wrong("an unknown message")),
        }
    }
}

impl Display for WorkerLine {
    /// The message as one line, without its line ending. A line break in a reason or detail
    /// becomes a space, so the message stays one line.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header => f.write_str(HEADER),
            Self::Channel(channel) => write!(
                f,
                "channel {} {} {} {}",
                channel.lane,
                unit_word(channel.unit),
                prominence_word(channel.prominence),
                channel.key
            ),
            Self::Ready { detail } => write!(f, "ready {}", one_line(detail)),
            Self::Absent { reason } => write!(f, "absent {}", one_line(reason)),
            Self::Failed { reason } => write!(f, "failed {}", one_line(reason)),
            Self::Values { lane, values } => {
                write!(f, "values {lane}")?;
                for value in values {
                    match value {
                        Some(value) => write!(f, " {value}")?,
                        None => f.write_str(" -")?,
                    }
                }
                Ok(())
            }
            Self::Error { lane, reason } => write!(f, "error {lane} {}", one_line(reason)),
        }
    }
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn unit_word(unit: Unit) -> &'static str {
    match unit {
        Unit::Celsius => "celsius",
        Unit::Volts => "volts",
        Unit::Count => "count",
        Unit::Watts => "watts",
        Unit::Percent => "percent",
        Unit::Megahertz => "megahertz",
        Unit::Gibibytes => "gibibytes",
        Unit::Milliseconds => "milliseconds",
        Unit::Flags => "flags",
        Unit::Rpm => "rpm",
    }
}

fn unit_of_word(word: &str) -> Option<Unit> {
    let unit = match word {
        "celsius" => Unit::Celsius,
        "volts" => Unit::Volts,
        "count" => Unit::Count,
        "watts" => Unit::Watts,
        "percent" => Unit::Percent,
        "megahertz" => Unit::Megahertz,
        "gibibytes" => Unit::Gibibytes,
        "milliseconds" => Unit::Milliseconds,
        "flags" => Unit::Flags,
        "rpm" => Unit::Rpm,
        _ => return None,
    };
    Some(unit)
}

fn prominence_word(prominence: Prominence) -> &'static str {
    match prominence {
        Prominence::Summary => "summary",
        Prominence::Detail => "detail",
    }
}

fn prominence_of_word(word: &str) -> Option<Prominence> {
    match word {
        "summary" => Some(Prominence::Summary),
        "detail" => Some(Prominence::Detail),
        _ => None,
    }
}

/// The value `word` holds: a finite number, or `-` for none. An error for anything else.
fn value_of_word(word: &str) -> Result<Option<f64>, ()> {
    if word == "-" {
        return Ok(None);
    }
    let value: f64 = word.parse().map_err(|_| ())?;
    if value.is_finite() {
        Ok(Some(value))
    } else {
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::WorkerLine;
    use crate::channel::Prominence;
    use crate::pawnio::lane::Lane;
    use crate::pawnio::planned_channel::PlannedChannel;
    use crate::unit::Unit;

    fn round_trip(line: &WorkerLine) -> WorkerLine {
        WorkerLine::parse(&line.to_string()).expect("a line it wrote")
    }

    #[test]
    fn every_message_survives_its_line() {
        let lines = [
            WorkerLine::Header,
            WorkerLine::Channel(PlannedChannel {
                lane: Lane::Slow,
                unit: Unit::Volts,
                prominence: Prominence::Detail,
                key: "cpu.1-6.vid".to_owned(),
            }),
            WorkerLine::Ready {
                detail: "PawnIO 2.1.0, IntelMSR from PawnIO.Modules 0.2.12".to_owned(),
            },
            WorkerLine::Absent {
                reason: "not an Intel or AMD Zen processor".to_owned(),
            },
            WorkerLine::Failed {
                reason: "loading IntelMSR failed".to_owned(),
            },
            WorkerLine::Values {
                lane: Lane::Fast,
                values: vec![Some(45.0), None, Some(1.224_609_375), Some(-48.875)],
            },
            WorkerLine::Values {
                lane: Lane::Slow,
                values: Vec::new(),
            },
            WorkerLine::Error {
                lane: Lane::Slow,
                reason: "every read failed".to_owned(),
            },
        ];
        for line in &lines {
            assert_eq!(&round_trip(line), line, "{line}");
        }
    }

    #[test]
    fn the_wire_form_is_plain_text() {
        let channel = WorkerLine::Channel(PlannedChannel {
            lane: Lane::Fast,
            unit: Unit::Celsius,
            prominence: Prominence::Summary,
            key: "cpu.package.temperature".to_owned(),
        });
        assert_eq!(
            channel.to_string(),
            "channel fast celsius summary cpu.package.temperature",
            "a channel"
        );
        let values = WorkerLine::Values {
            lane: Lane::Fast,
            values: vec![Some(45.0), None, Some(0.1)],
        };
        assert_eq!(values.to_string(), "values fast 45 - 0.1", "values");
        assert_eq!(
            WorkerLine::Header.to_string(),
            "blackbox-pawnio 1",
            "the header"
        );
    }

    #[test]
    fn a_reason_stays_on_one_line() {
        let line = WorkerLine::Failed {
            reason: "first\r\nsecond".to_owned(),
        };
        assert_eq!(
            line.to_string(),
            "failed first  second",
            "line breaks become spaces"
        );
    }

    #[test]
    fn malformed_lines_are_refused() {
        for line in [
            "",
            "blackbox-pawnio 2",
            "hello",
            "channel fast celsius summary",
            "channel fast kelvin summary cpu.x",
            "channel medium celsius summary cpu.x",
            "channel fast celsius loud cpu.x",
            "channel fast celsius summary cpu x",
            "values medium 1",
            "values fast 1 two",
            "values fast NaN",
            "values fast inf",
            "values fast 1  2",
            "error medium broken",
        ] {
            assert!(WorkerLine::parse(line).is_err(), "{line:?}");
        }
    }
}
