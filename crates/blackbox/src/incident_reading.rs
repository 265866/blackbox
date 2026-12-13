use std::error::Error;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use blackbox_core::incidents::{Incident, IncidentList, IncidentReport, Store, StoreAccess};
use blackbox_core::{SystemClock, TailColumns, TailOptions, TailTable};
use blackbox_win::LocalZone;

use crate::data_location::{DataLocation, DataUse};
use crate::reading;
use crate::terminal::{Terminal, Tone};

pub(crate) fn matches(incident: &Incident, filter: &str) -> bool {
    let needle = filter.to_lowercase();
    needle.is_empty()
        || incident.class.as_str().contains(&needle)
        || incident.class.to_string().contains(&needle)
        || format!("#{}", incident.id).contains(&needle)
        || incident.summary.to_lowercase().contains(&needle)
        || incident.fingerprint.search.to_lowercase().contains(&needle)
}

/// `blackbox incidents`: the incidents of the last `since`, or all of them, oldest first.
pub(crate) fn incidents(
    data_dir: Option<PathBuf>,
    since: Option<Duration>,
    filter: Option<&str>,
    terminal: Option<Terminal>,
) -> Result<(), Box<dyn Error>> {
    use blackbox_core::Clock as _;

    let explicit = data_dir.is_some();
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let store = Store::open(&location.database(), StoreAccess::Read)?;
    let from = since.map(|since| SystemClock::start().utc().minus(since));
    let mut incidents = store.incidents(from)?;
    if let Some(filter) = filter {
        incidents.retain(|incident| matches(incident, filter));
    }
    let mut out = io::stdout().lock();
    if let Some(terminal) = terminal {
        terminal.title(&mut out, "Incidents")?;
    }
    if incidents.is_empty() {
        let message = if filter.is_some() {
            "No incidents match this filter"
        } else {
            "No incidents"
        };
        writeln!(out, "{message}{}.", reading::time_range(since))?;
        return Ok(());
    }
    let zone = LocalZone::current();
    let list = IncidentList {
        incidents: &incidents,
        zone: reading::local_zone(zone.as_ref()),
    };
    if let Some(terminal) = terminal {
        for incident in list.incidents {
            let id = terminal.paint(Tone::Accent, format_args!("#{:<5}", incident.id));
            let class = terminal.paint(Tone::Strong, incident.class);
            let events = if incident.count == 1 {
                "event"
            } else {
                "events"
            };
            writeln!(out, "  {id}  {class}  ·  {} {events}", incident.count)?;
            let time = incident.first.local_in(list.zone);
            writeln!(out, "          {}", terminal.paint(Tone::Muted, time))?;
            writeln!(out, "          {}", terminal.wrap(&incident.summary, 10))?;
            writeln!(
                out,
                "          Search  {}\n",
                terminal.wrap(&incident.fingerprint.search, 18)
            )?;
        }
        if let Some(last) = incidents.last() {
            let command = format!("blackbox show {}", last.id);
            terminal.hint(
                &mut out,
                &command,
                if filter.is_some() {
                    "Inspect the latest match"
                } else {
                    "Inspect the latest incident"
                },
                explicit.then_some(location.dir()),
            )?;
            writeln!(out)?;
        }
    } else {
        write!(out, "{list}")?;
    }
    Ok(())
}

/// `blackbox show`: the incident `id` in full.
pub(crate) fn show(
    data_dir: Option<PathBuf>,
    id: i64,
    columns: TailColumns,
    samples: bool,
    terminal: Option<Terminal>,
) -> Result<(), Box<dyn Error>> {
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let store = Store::open(&location.database(), StoreAccess::Read)?;
    let detail = store
        .detail(id)?
        .ok_or_else(|| format!("there is no incident #{id}; `blackbox incidents` lists them"))?;
    let zone = LocalZone::current();
    if samples {
        let table = TailTable::new(
            &detail.frames,
            detail.catalog.as_ref(),
            &TailOptions {
                columns,
                ..TailOptions::default()
            },
            reading::local_zone(zone.as_ref()),
        );
        let mut out = io::stdout().lock();
        if table.is_empty() {
            writeln!(out, "No samples saved for incident #{id}.")?;
        } else if table.channel_count() == 0 {
            writeln!(out, "No channels match this selection.")?;
        } else {
            write!(
                out,
                "{}",
                table.with_width(terminal.map_or(usize::MAX, |t| t.width - 1))
            )?;
        }
        return Ok(());
    }
    let report = IncidentReport {
        detail: &detail,
        zone: reading::local_zone(zone.as_ref()),
        sample_options: &TailOptions {
            columns,
            ..TailOptions::default()
        },
    };
    let mut out = io::stdout().lock();
    if let Some(terminal) = terminal {
        terminal.title(&mut out, "Incident details")?;
    }
    let width = terminal.map_or(usize::MAX, |terminal| terminal.width - 3);
    Terminal::report(terminal, &mut out, report.with_width(width))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use blackbox_core::UtcMicros;
    use blackbox_core::decode::Fingerprint;
    use blackbox_core::incidents::{Incident, IncidentClass};

    #[test]
    fn searches_match_the_list_fields_and_exclude_private_grouping_keys() {
        let incident = Incident {
            id: 123,
            class: IncidentClass::HardwareError,
            first: UtcMicros::from_micros(0),
            last: UtcMicros::from_micros(0),
            count: 1,
            summary: "Corrected memory fault".to_owned(),
            fingerprint: Fingerprint {
                search: "WHEA-Logger".to_owned(),
                grouping_key: "bank=9".to_owned(),
            },
            reasons: Vec::new(),
            boot: None,
            gap: None,
        };
        for query in ["", "23", "#12", "WARE ERROR", "memory FAULT", "hea-LOG"] {
            assert!(
                super::matches(&incident, query),
                "expected a match for {query:?}"
            );
        }
        assert!(
            !super::matches(&incident, "bank"),
            "grouping key is not a list field"
        );
    }
}
