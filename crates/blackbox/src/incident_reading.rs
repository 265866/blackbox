use std::error::Error;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use blackbox_core::incidents::{IncidentList, IncidentReport, Store, StoreAccess};
use blackbox_core::{SystemClock, TailColumns, TailOptions, TailTable};
use blackbox_win::LocalZone;

use crate::data_location::{DataLocation, DataUse};
use crate::reading;
use crate::terminal::{Terminal, Tone};

/// `blackbox incidents`: the incidents of the last `since`, or all of them, oldest first.
pub(crate) fn incidents(
    data_dir: Option<PathBuf>,
    since: Option<Duration>,
    terminal: Option<Terminal>,
) -> Result<(), Box<dyn Error>> {
    use blackbox_core::Clock as _;

    let explicit = data_dir.is_some();
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let store = Store::open(&location.database(), StoreAccess::Read)?;
    let from = since.map(|since| SystemClock::start().utc().minus(since));
    let incidents = store.incidents(from)?;
    let mut out = io::stdout().lock();
    if let Some(terminal) = terminal {
        terminal.title(&mut out, "Incidents")?;
    }
    if incidents.is_empty() {
        writeln!(out, "No incidents{}.", reading::time_range(since))?;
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
                "Inspect the latest incident",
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
