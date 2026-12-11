use std::fmt::{self, Display, Formatter};

use crate::decode::decoded_event::DecodedEvent;
use crate::decode::json::Json;
use crate::time_zone::TimeZone;
use crate::utc_micros::UtcMicros;

/// The text `blackbox decode` prints: each event with its time, provider and ID, what it
/// means and its search fingerprint, oldest first, then each distinct failure with how many
/// times it happened.
#[derive(Debug)]
pub struct DecodeReport<'report> {
    /// The decoded events, oldest first.
    pub events: &'report [DecodedEvent],
    /// The clock to show times on.
    pub zone: &'report dyn TimeZone,
}

/// The events that share one grouping key.
struct Group<'report> {
    key: &'report str,
    search: &'report str,
    count: usize,
    first: UtcMicros,
    last: UtcMicros,
}

impl DecodeReport<'_> {
    /// The events as a JSON array, oldest first.
    #[must_use]
    pub fn to_json(&self) -> Json {
        Json::array(self.events, DecodedEvent::to_json)
    }

    fn groups(&self) -> Vec<Group<'_>> {
        let mut groups: Vec<Group<'_>> = Vec::new();
        for decoded in self.events {
            let key = decoded.fingerprint.grouping_key.as_str();
            let time = decoded.event.time;
            if let Some(group) = groups.iter_mut().find(|group| group.key == key) {
                group.count += 1;
                group.first = group.first.min(time);
                group.last = group.last.max(time);
            } else {
                groups.push(Group {
                    key,
                    search: &decoded.fingerprint.search,
                    count: 1,
                    first: time,
                    last: time,
                });
            }
        }
        groups
    }
}

impl Display for DecodeReport<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for decoded in self.events {
            let event = &decoded.event;
            writeln!(
                f,
                "{}  {} {}",
                event.time.local_in(self.zone),
                event.provider,
                event.event_id
            )?;
            writeln!(f, "  {}", decoded.summary())?;
            writeln!(f, "  Search: {}", decoded.fingerprint.search)?;
            writeln!(f)?;
        }
        let groups = self.groups();
        writeln!(
            f,
            "{} events, {} distinct fingerprints:",
            self.events.len(),
            groups.len()
        )?;
        for group in groups {
            let first = group.first.local_in(self.zone);
            write!(f, "  {:>3} x  {first}", group.count)?;
            if group.count > 1 {
                write!(f, " to {}", group.last.local_in(self.zone))?;
            }
            writeln!(f, "  {}", group.search)?;
        }
        Ok(())
    }
}
