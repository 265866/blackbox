use std::fmt::{self, Display, Formatter};
use std::path::Path;
use std::time::Duration;

use crate::doctor::CrashKeySummary;
use crate::ring::{RingSnapshot, SessionEnd};
use crate::sample::SampleFrame;
use crate::source::SourceState;
use crate::time_zone::TimeZone;
use crate::utc_micros::UtcMicros;

/// What `blackbox status` prints: where the ring is, whether a recorder writes it, how fresh
/// its newest sample is, how the last session ended, the crash key, and what each source found.
#[derive(Debug)]
pub struct StatusReport<'report> {
    /// The ring file.
    pub ring_path: &'report Path,
    /// What the ring holds.
    pub snapshot: &'report RingSnapshot,
    /// Whether a recorder has the ring open for writing now.
    pub writer: WriterPresence,
    /// The time now, to show how old the newest sample is.
    pub now: UtcMicros,
    /// The clock times are shown on.
    pub zone: &'report dyn TimeZone,
    /// The keyboard drivers' crash key, as `doctor`'s Crash key check reads it.
    pub crash_key: &'report CrashKeySummary,
}

/// Whether a recorder has the ring open for writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterPresence {
    /// A recorder is writing it.
    Writing,
    /// No process has it open for writing.
    Idle,
}

impl Display for StatusReport<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let snapshot = self.snapshot;
        let newest = snapshot.newest_frame();
        writeln!(f, "Ring:           {}", self.ring_path.display())?;
        match (snapshot.session(), self.writer) {
            (None, _) => writeln!(f, "Recorder:       never started on this ring")?,
            (Some(session), WriterPresence::Writing) => writeln!(
                f,
                "Recorder:       recording, session {} since {}",
                session.session,
                session.started.local_in(self.zone)
            )?,
            (Some(session), WriterPresence::Idle) => match session.clean_stop {
                Some(at) => writeln!(
                    f,
                    "Recorder:       stopped cleanly at {} (session {})",
                    at.local_in(self.zone),
                    session.session
                )?,
                None => writeln!(
                    f,
                    "Recorder:       stopped without a clean shutdown (session {}): killed, \
                     crashed, frozen or lost power",
                    session.session
                )?,
            },
        }
        match &newest {
            Some(frame) => writeln!(
                f,
                "Newest sample:  {}, {} ago (frame {})",
                frame.sample.utc.local_in(self.zone),
                human(self.now.since(frame.sample.utc)),
                frame.seq
            )?,
            None => writeln!(f, "Newest sample:  none yet")?,
        }
        self.write_history(f, newest.as_ref())?;
        self.write_previous(f)?;
        writeln!(f, "Crash key:      {}", self.crash_key)?;
        self.write_sources(f)
    }
}

impl StatusReport<'_> {
    fn write_history(&self, f: &mut Formatter<'_>, newest: Option<&SampleFrame>) -> fmt::Result {
        let snapshot = self.snapshot;
        write!(
            f,
            "History:        {} of {} blocks hold samples",
            snapshot.blocks_in_use(),
            snapshot.data_slots()
        )?;
        if let (Some(oldest), Some(newest)) = (snapshot.oldest_frame(), newest) {
            write!(
                f,
                ", {} from {}",
                human(newest.sample.utc.since(oldest.sample.utc)),
                oldest.sample.utc.local_in(self.zone)
            )?;
        }
        writeln!(f)
    }

    fn write_previous(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Some(previous) = self.snapshot.session().and_then(|session| session.previous) else {
            return Ok(());
        };
        match previous.end {
            SessionEnd::Clean { at } => writeln!(
                f,
                "Before that:    session {} stopped cleanly at {}",
                previous.session,
                at.local_in(self.zone)
            ),
            SessionEnd::Unclean {
                last_alive: Some(at),
            } => writeln!(
                f,
                "Before that:    session {} stopped without a clean shutdown; last sample {}",
                previous.session,
                at.local_in(self.zone)
            ),
            SessionEnd::Unclean { last_alive: None } => writeln!(
                f,
                "Before that:    session {} stopped without a clean shutdown before its first \
                 sample",
                previous.session
            ),
        }
    }

    fn write_sources(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Some(catalog) = self.snapshot.catalog() else {
            return writeln!(f, "Sources:        unknown; the catalog is missing or torn");
        };
        writeln!(f, "Sources:")?;
        let width = catalog
            .sources
            .iter()
            .map(|source| source.name.len())
            .max()
            .unwrap_or(0);
        for source in &catalog.sources {
            let state = match &source.state {
                SourceState::Available { channels } => format!("{channels} channels"),
                SourceState::Absent { reason } => format!("absent: {reason}"),
                SourceState::Failed { reason } => format!("failed: {reason}"),
            };
            write!(f, "  {:<width$}  {state}", source.name)?;
            if !source.detail.is_empty() {
                write!(f, " ({})", source.detail)?;
            }
            writeln!(f)?;
        }
        writeln!(f, "Channels:       {}", catalog.channels.len())?;
        let width = catalog
            .channels
            .iter()
            .map(|channel| channel.key.len())
            .max()
            .unwrap_or(0);
        for channel in &catalog.channels {
            writeln!(
                f,
                "  {:<width$}  {:<4}  {}",
                channel.key,
                channel.unit.symbol(),
                channel.source
            )?;
        }
        Ok(())
    }
}

/// `span` rounded for a person: `0.2s`, `42s`, `12m 30s`, `3h 02m`.
fn human(span: Duration) -> String {
    let seconds = span.as_secs();
    match seconds {
        0..10 => format!("{:.1}s", span.as_secs_f64()),
        10..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::{StatusReport, WriterPresence};
    use crate::channel::{Channel, ChannelId, Prominence};
    use crate::doctor::{CrashKeySummary, KeyboardCrashSettings, KeyboardDriver};
    use crate::mono_nanos::MonoNanos;
    use crate::ring::memory_device::MemoryDevice;
    use crate::ring::{Catalog, RingSnapshot, RingWriter};
    use crate::sample::{Sample, SampleReading};
    use crate::source::{SourceReport, SourceState};
    use crate::unit::Unit;
    use crate::utc_micros::{UtcMicros, UtcOffset};

    const START: i64 = 1_893_456_000_000_000;

    fn catalog() -> Catalog {
        Catalog {
            channels: vec![Channel::new(
                "cpu.power",
                Unit::Watts,
                "pdh",
                Prominence::Summary,
            )],
            sources: vec![
                SourceReport {
                    name: "pdh".to_owned(),
                    state: SourceState::Available { channels: 1 },
                    detail: String::new(),
                },
                SourceReport {
                    name: "nvml".to_owned(),
                    state: SourceState::Absent {
                        reason: "nvml.dll isn't in System32".to_owned(),
                    },
                    detail: String::new(),
                },
            ],
        }
    }

    fn sample(millis: i64) -> Sample {
        Sample {
            mono: MonoNanos::from_nanos(u64::try_from(millis).expect("positive") * 1_000_000),
            utc: UtcMicros::from_micros(START + millis * 1000),
            readings: vec![SampleReading {
                channel: ChannelId::of_key("cpu.power"),
                value: 40.0,
                age_ms: 0,
            }],
        }
    }

    fn report(snapshot: &RingSnapshot, writer: WriterPresence) -> String {
        StatusReport {
            ring_path: Path::new("ring.bin"),
            snapshot,
            writer,
            now: UtcMicros::from_micros(START + 2_500_000),
            zone: &UtcOffset::UTC,
            crash_key: &CrashKeySummary::of(&[KeyboardCrashSettings {
                driver: KeyboardDriver::Kbdhid,
                installed: true,
                crash_on_ctrl_scroll: None,
                dump1_keys: Some(2),
                dump2_key: Some(0x0f),
            }]),
        }
        .to_string()
    }

    #[test]
    fn a_killed_recorder_reads_as_an_unclean_stop() {
        let mut device = MemoryDevice::new(64);
        {
            let mut writer =
                RingWriter::open(&mut device, &catalog(), UtcMicros::from_micros(START))
                    .expect("open");
            writer.commit(&[sample(0), sample(100)]).expect("commit");
        }
        let snapshot = RingSnapshot::read(&mut device).expect("readable");
        let text = report(&snapshot, WriterPresence::Idle);
        assert!(
            text.contains("Recorder:       stopped without a clean shutdown (session 1)"),
            "{text}"
        );
        assert!(
            text.contains("Newest sample:  2030-01-01 00:00:00.100 UTC+00:00, 2.4s ago (frame 2)"),
            "{text}"
        );
        assert!(
            text.contains("  nvml  absent: nvml.dll isn't in System32"),
            "{text}"
        );
        assert!(text.contains("  cpu.power  W     pdh"), "{text}");
        assert!(
            text.contains(
                "\nCrash key:      hold right Ctrl and press Backspace twice on USB keyboards \
                 (kbdhid, from crashdump)\nSources:"
            ),
            "one line before the sources: {text}"
        );
    }

    #[test]
    fn a_running_recorder_and_a_clean_stop_are_told_apart() {
        let mut device = MemoryDevice::new(64);
        let writer =
            RingWriter::open(&mut device, &catalog(), UtcMicros::from_micros(START)).expect("open");
        writer
            .finish(UtcMicros::from_micros(START + 1_000_000))
            .expect("finish");
        let snapshot = RingSnapshot::read(&mut device).expect("readable");
        assert!(
            report(&snapshot, WriterPresence::Idle)
                .contains("stopped cleanly at 2030-01-01 00:00:01.000 UTC+00:00 (session 1)"),
            "clean"
        );
        assert!(
            report(&snapshot, WriterPresence::Writing).contains("recording, session 1 since"),
            "a writer has the file open"
        );
    }

    #[test]
    fn spans_are_rounded_for_people() {
        assert_eq!(
            super::human(Duration::from_millis(230)),
            "0.2s",
            "sub-second"
        );
        assert_eq!(super::human(Duration::from_secs(42)), "42s", "seconds");
        assert_eq!(super::human(Duration::from_secs(750)), "12m 30s", "minutes");
        assert_eq!(super::human(Duration::from_secs(11_000)), "3h 03m", "hours");
    }
}
