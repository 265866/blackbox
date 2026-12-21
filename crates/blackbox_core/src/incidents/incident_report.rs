use std::fmt::{self, Display, Formatter};
use std::time::Duration;

use crate::dumps::{AnalysisResult, ArchiveKind, ArchivedFileLine, DumpAnalysis};
use crate::incidents::event_kind::EventKind;
use crate::incidents::incident::{Incident, IncidentDetail};
use crate::incidents::incident_class::IncidentClass;
use crate::incidents::span::Span;
use crate::sample::SampleFrame;
use crate::tail_table::{TailColumns, TailOptions, TailTable};
use crate::time_zone::TimeZone;
use crate::utc_micros::UtcMicros;

/// How much of the copied samples `blackbox show` prints: the seconds before the incident.
const SHOWN_SAMPLES: Duration = Duration::from_secs(60);

/// The least time between two rows of that table, so a minute fits on a screen.
const ROW_SPACING: Duration = Duration::from_secs(1);

/// The incidents as `blackbox incidents` prints them: per incident its number, time, class
/// and count, then its summary and search string.
#[derive(Debug, Clone, Copy)]
pub struct IncidentList<'list> {
    /// The incidents, oldest first.
    pub incidents: &'list [Incident],
    /// The clock to show times on.
    pub zone: &'list dyn TimeZone,
}

/// One incident in full, as `blackbox show` prints it.
#[derive(Debug, Clone, Copy)]
pub struct IncidentReport<'detail> {
    /// The incident and everything stored about it.
    pub detail: &'detail IncidentDetail,
    /// The clock to show times on.
    pub zone: &'detail dyn TimeZone,
    /// Which channels to show from the incident's archived samples.
    pub sample_options: &'detail TailOptions,
}

impl Display for IncidentList<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for incident in self.incidents {
            writeln!(
                f,
                "#{:<4} {}  {}  {}",
                incident.id,
                incident.first.local_in(self.zone),
                incident.class,
                events(incident.count)
            )?;
            writeln!(f, "      {}", incident.summary)?;
            writeln!(f, "      Search: {}", incident.fingerprint.search)?;
        }
        Ok(())
    }
}

impl Display for IncidentReport<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.write(f, usize::MAX)
    }
}

impl IncidentReport<'_> {
    /// Groups the selected channels to fit the requested number of columns.
    #[must_use]
    pub fn with_width(self, columns: usize) -> impl Display {
        fmt::from_fn(move |f| self.write(f, columns))
    }

    fn write(&self, f: &mut Formatter<'_>, columns: usize) -> fmt::Result {
        let detail = self.detail;
        let incident = &detail.incident;
        writeln!(f, "Incident #{}: {}", incident.id, incident.class)?;
        writeln!(f, "{}", incident.summary)?;
        writeln!(f)?;
        self.when(f, incident)?;
        writeln!(f, "Search:       {}", incident.fingerprint.search)?;
        writeln!(f, "Grouping key: {}", incident.fingerprint.grouping_key)?;
        let analysis = detail.files.iter().find_map(|file| match &file.analysis {
            Some(AnalysisResult::Analyzed(analysis)) => Some(analysis),
            Some(AnalysisResult::Failed(_)) | None => None,
        });
        if let Some(parts) = analysis
            .map(DumpAnalysis::key_parts)
            .filter(|parts| !parts.is_empty())
        {
            writeln!(f, "From the dump: {}", parts.join("|"))?;
        }
        writeln!(f)?;
        writeln!(f, "Why this class:")?;
        for reason in &incident.reasons {
            writeln!(f, "  - {reason}")?;
        }
        writeln!(f)?;
        self.events(f)?;
        writeln!(f)?;
        self.files(f)?;
        writeln!(f)?;
        self.snapshot(f)?;
        writeln!(f)?;
        self.samples(f, columns)
    }

    fn when(&self, f: &mut Formatter<'_>, incident: &Incident) -> fmt::Result {
        if incident.class.ends_session() {
            if incident.gap.is_some() {
                writeln!(f, "Last alive:   {}", incident.first.local_in(self.zone))?;
            } else {
                writeln!(
                    f,
                    "Last alive:   unknown; nothing recorded when Windows stopped"
                )?;
            }
            if let Some(boot) = incident.boot {
                writeln!(f, "Next boot:    {}", boot.local_in(self.zone))?;
            }
            if let Some(gap) = incident.gap {
                writeln!(
                    f,
                    "Gap:          {} from the last sign of life to the boot",
                    Span(gap)
                )?;
            }
        } else if incident.class == IncidentClass::RecorderStopped {
            writeln!(f, "Last sample:  {}", incident.first.local_in(self.zone))?;
            if let Some(gap) = incident.gap {
                writeln!(
                    f,
                    "Gap:          {} until the recorder started again",
                    Span(gap)
                )?;
            }
        } else {
            writeln!(f, "First:        {}", incident.first.local_in(self.zone))?;
            if incident.last != incident.first {
                writeln!(f, "Last:         {}", incident.last.local_in(self.zone))?;
            }
        }
        writeln!(f, "Count:        {}", events(incident.count))
    }

    fn events(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let detail = self.detail;
        writeln!(f, "Related events:")?;
        if detail.events.is_empty() {
            writeln!(f, "  (none)")?;
        }
        for event in &detail.events {
            writeln!(
                f,
                "  {}  {} {}",
                event.record.time.local_in(self.zone),
                event.record.provider,
                event.record.event_id
            )?;
            writeln!(f, "    {}", event.summary)?;
            writeln!(f, "    Search: {}", event.fingerprint.search)?;
        }
        if detail.more_events > 0 {
            writeln!(f, "  ... and {} more like these", detail.more_events)?;
        }
        Ok(())
    }

    fn files(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let detail = self.detail;
        if detail.files.is_empty() {
            return writeln!(
                f,
                "Crash archive: no dump or error report of this incident is archived."
            );
        }
        writeln!(f, "Crash archive:")?;
        let failed = detail
            .events
            .iter()
            .find(|event| event.kind == EventKind::DumpFailed);
        for file in &detail.files {
            write!(
                f,
                "{}",
                ArchivedFileLine {
                    file,
                    zone: self.zone
                }
            )?;
            if let Some(failed) = failed
                && file.kind == ArchiveKind::MemoryDump
            {
                writeln!(
                    f,
                    "    Incomplete: {} {} says Windows couldn't finish writing it, so it holds \
                     only part of the kernel's memory and the debugger may misread it. `blackbox \
                     doctor` checks the room a dump has.",
                    failed.record.provider, failed.record.event_id
                )?;
            }
        }
        Ok(())
    }

    fn snapshot(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let detail = self.detail;
        let Some(snapshot) = &detail.snapshot else {
            return writeln!(
                f,
                "System snapshot: none; the recorder didn't run in that Windows session."
            );
        };
        writeln!(
            f,
            "System snapshot, taken {}:",
            snapshot.taken.local_in(self.zone)
        )?;
        let width = snapshot.items.keys().map(String::len).max().unwrap_or(0);
        for (key, value) in &snapshot.items {
            writeln!(f, "  {key:<width$}  {value}")?;
        }
        writeln!(f)?;
        match &detail.changes {
            None => writeln!(
                f,
                "Changed since the incident before: no earlier incident has a snapshot."
            ),
            Some(changes) if changes.changes.is_empty() => {
                writeln!(f, "Changed since incident #{}: nothing.", changes.since)
            }
            Some(changes) => {
                writeln!(f, "Changed since incident #{}:", changes.since)?;
                for change in &changes.changes {
                    writeln!(
                        f,
                        "  {}: {} -> {}",
                        change.key,
                        change.before.as_deref().unwrap_or("(none)"),
                        change.after.as_deref().unwrap_or("(none)")
                    )?;
                }
                Ok(())
            }
        }
    }

    fn samples(&self, f: &mut Formatter<'_>, columns: usize) -> fmt::Result {
        let detail = self.detail;
        let Some(newest) = detail.frames.last() else {
            return writeln!(
                f,
                "Samples: none; the recorder's ring didn't hold the minutes before it."
            );
        };
        if detail.catalog.is_none()
            && matches!(self.sample_options.columns, TailColumns::Matching(_))
        {
            return writeln!(
                f,
                "No channel names were saved. Use --all to show channels by ID."
            );
        }
        let from: UtcMicros = newest.sample.utc.minus(SHOWN_SAMPLES);
        let mut shown: Vec<SampleFrame> = Vec::new();
        let mut next_row = newest.sample.utc;
        for frame in detail.frames.iter().rev() {
            if frame.sample.utc < from {
                break;
            }
            if frame.sample.utc <= next_row {
                shown.push(frame.clone());
                next_row = frame.sample.utc.minus(ROW_SPACING);
            }
        }
        shown.reverse();
        writeln!(
            f,
            "The last {} s before it, one sample a second ({} {} at 100 ms copied in all):",
            SHOWN_SAMPLES.as_secs(),
            detail.frames.len(),
            if detail.frames.len() == 1 {
                "sample"
            } else {
                "samples"
            }
        )?;
        let table = TailTable::new(
            &shown,
            detail.catalog.as_ref(),
            self.sample_options,
            self.zone,
        );
        if table.channel_count() == 0 {
            return writeln!(f, "No channels match this selection.");
        }
        write!(f, "{}", table.with_width(columns))
    }
}

/// `count` events, in words.
fn events(count: u64) -> String {
    if count == 0 {
        "no events".to_owned()
    } else if count == 1 {
        "1 event".to_owned()
    } else {
        format!("{count} events")
    }
}
