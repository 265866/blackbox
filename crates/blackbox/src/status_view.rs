use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use blackbox_core::doctor::CrashKeySummary;
use blackbox_core::incidents::Span;
use blackbox_core::{
    Catalog, Channel, Prominence, SampleFrame, SampleReading, SessionEnd, SourceState,
    StatusReport, Unit, WriterPresence,
};

use crate::terminal::{Terminal, Tone};

/// The most useful readings at a glance, or the full set for finding channels by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusView {
    Summary,
    All,
}

const TREND: usize = 16;

impl StatusView {
    pub(crate) fn write(
        self,
        out: &mut impl Write,
        terminal: Terminal,
        report: &StatusReport<'_>,
        data_dir: Option<&Path>,
    ) -> io::Result<()> {
        terminal.title(out, "Recorder")?;
        session(out, terminal, report)?;
        let snapshot = report.snapshot;
        let Some(catalog) = snapshot.catalog() else {
            writeln!(out, "\n  Sensor catalog missing or damaged.")?;
            return terminal.hint(
                out,
                "blackbox tail --all",
                "Read surviving samples by channel ID",
                data_dir,
            );
        };
        let mut frames = snapshot.frames_within(Duration::from_secs(2));
        frames.retain(|frame| {
            snapshot
                .session()
                .is_some_and(|s| s.session == frame.session)
        });
        let recent = &frames[frames.len().saturating_sub(TREND)..];
        self.sensors(out, terminal, catalog, recent)?;
        self.sources(out, terminal, catalog)?;
        if self == Self::Summary {
            writeln!(out)?;
            terminal.hint(
                out,
                "blackbox status --all",
                &format!(
                    "See all {} channels and source details",
                    catalog.channels.len()
                ),
                data_dir,
            )?;
        }
        writeln!(out)
    }

    fn sensors(
        self,
        out: &mut impl Write,
        terminal: Terminal,
        catalog: &Catalog,
        frames: &[SampleFrame],
    ) -> io::Result<()> {
        let trends = self == Self::Summary && terminal.width >= 72 && frames.len() > 1;
        let extra = if trends {
            format!("Last {} frames", frames.len())
        } else if self == Self::All {
            "Source".to_owned()
        } else {
            String::new()
        };
        let width = terminal.width.saturating_sub(57).clamp(16, 48);
        let heading = format!(
            "  {:<8}{:<width$}  {:>12}  {:>10}  {extra}",
            "", "Sensor", "Latest", "Unchanged"
        );
        let stacked = terminal.width < 60 || (self == Self::All && terminal.width < 72);
        let heading = if stacked {
            "  Latest sensor readings"
        } else {
            heading.trim_end()
        };
        writeln!(out, "\n{}", terminal.paint(Tone::Muted, heading))?;
        let channels = self.channels(catalog);
        let mut last = "";
        for channel in channels {
            let group = group(&channel.key).name;
            let label = if group == last { "" } else { group };
            last = group;
            let name = match self {
                Self::Summary => channel
                    .key
                    .strip_prefix("cpu.")
                    .or_else(|| channel.key.strip_prefix("board."))
                    .unwrap_or(&channel.key)
                    .replace(['.', '_'], " "),
                Self::All => channel.key.replace(char::is_control, " "),
            };
            let value = |frame: &SampleFrame| {
                frame
                    .sample
                    .readings
                    .iter()
                    .find(|r| r.channel == channel.id)
                    .copied()
            };
            let reading = frames.last().and_then(value);
            let age = reading.map_or_else(
                || "·".to_owned(),
                |reading| Span(Duration::from_millis(u64::from(reading.age_ms))).to_string(),
            );
            let extra = if trends {
                let points: Vec<Option<f32>> = frames
                    .iter()
                    .map(|frame| value(frame).map(|r| r.value))
                    .collect();
                terminal.paint(Tone::Accent, sparkline(&points))
            } else if self == Self::All {
                channel.source.replace(char::is_control, " ")
            } else {
                String::new()
            };
            write!(
                out,
                "  {}",
                terminal.paint(Tone::Accent, format_args!("{label:<8}"))
            )?;
            let measurement = measurement(reading, channel.unit);
            if stacked {
                writeln!(out, "{}", terminal.wrap(&name, 10))?;
                let text = format!("{measurement}  ·  unchanged {age}  {extra}");
                writeln!(out, "          {}", terminal.wrap(text.trim_end(), 10))?;
                continue;
            }
            if name.chars().count() > width {
                writeln!(out, "{}", terminal.wrap(&name, 10))?;
                write!(out, "          {:width$}", "")?;
            } else {
                write!(out, "{name:<width$}")?;
            }
            let value = terminal.paint(Tone::Strong, format_args!("{measurement:>12}"));
            write!(out, "  {value}  {age:>10}")?;
            if !extra.is_empty() {
                write!(out, "  {extra}")?;
            }
            writeln!(out)?;
        }
        Ok(())
    }

    pub(crate) fn channels(self, catalog: &Catalog) -> Vec<&Channel> {
        let mut channels: Vec<&Channel> = catalog
            .channels
            .iter()
            .filter(|channel| self == Self::All || channel.prominence == Prominence::Summary)
            .collect();
        if self == Self::Summary
            && !channels
                .iter()
                .any(|channel| channel.key.starts_with("board."))
        {
            for unit in [Unit::Celsius, Unit::Volts, Unit::Rpm] {
                if let Some(channel) = catalog
                    .channels
                    .iter()
                    .find(|channel| channel.unit == unit && channel.key.starts_with("board."))
                {
                    channels.push(channel);
                }
            }
        }
        channels.sort_by_key(|channel| group(&channel.key).order);
        channels
    }

    fn sources(
        self,
        out: &mut impl Write,
        terminal: Terminal,
        catalog: &Catalog,
    ) -> io::Result<()> {
        writeln!(
            out,
            "\n  {}",
            terminal.paint(Tone::Strong, "Sources at startup")
        )?;
        let mut available = Vec::new();
        let mut absent = Vec::new();
        for source in &catalog.sources {
            let (tone, state) = match &source.state {
                SourceState::Available { channels } if self == Self::Summary => {
                    available.push(format!("{} ({channels})", source.name));
                    continue;
                }
                SourceState::Absent { .. } if self == Self::Summary => {
                    absent.push(source.name.as_str());
                    continue;
                }
                SourceState::Available { channels } => (Tone::Good, format!("{channels} channels")),
                SourceState::Absent { reason } => (Tone::Muted, format!("absent  {reason}")),
                SourceState::Failed { reason } => (Tone::Error, format!("failed  {reason}")),
            };
            let text = if self == Self::All && !source.detail.is_empty() {
                format!("{state}  {}", source.detail)
            } else {
                state
            };
            writeln!(
                out,
                "  {:<14}  {}",
                source.name.replace(char::is_control, " "),
                terminal.paint(tone, terminal.wrap(&text, 18))
            )?;
        }
        if !available.is_empty() {
            writeln!(
                out,
                "  {}  {}",
                terminal.paint(Tone::Good, "Available"),
                terminal.wrap(&available.join("  "), 13)
            )?;
        }
        if !absent.is_empty() {
            writeln!(
                out,
                "  {}     {}",
                terminal.paint(Tone::Muted, "Absent"),
                terminal.wrap(&absent.join("  "), 13)
            )?;
        }
        Ok(())
    }
}

/// The display order and label of a sensor group.
struct SensorGroup {
    order: u8,
    name: &'static str,
}

fn group(key: &str) -> SensorGroup {
    if key.starts_with("cpu.") {
        SensorGroup {
            order: 0,
            name: "CPU",
        }
    } else if key.starts_with("board.") {
        SensorGroup {
            order: 2,
            name: "Board",
        }
    } else if key.starts_with("nvme") || key.starts_with("disk.") {
        SensorGroup {
            order: 3,
            name: "Drives",
        }
    } else if key.starts_with("adapter")
        || key
            .split('.')
            .next()
            .is_some_and(|prefix| prefix.contains("gpu"))
    {
        SensorGroup {
            order: 1,
            name: "GPU",
        }
    } else {
        SensorGroup {
            order: 4,
            name: "System",
        }
    }
}

pub(crate) fn measurement(reading: Option<SampleReading>, unit: Unit) -> String {
    let value = reading.map_or_else(|| "—".to_owned(), |reading| reading.value_text(unit));
    match unit {
        Unit::Celsius => format!("{value} °C"),
        Unit::Count => value,
        Unit::Percent => format!("{value}%"),
        Unit::Watts
        | Unit::Megahertz
        | Unit::Gibibytes
        | Unit::Milliseconds
        | Unit::Flags
        | Unit::Rpm
        | Unit::Volts => format!("{value} {}", unit.symbol()),
    }
}

/// One point per frame on the channel's own scale. A dot marks a missing reading.
pub(crate) fn sparkline(values: &[Option<f32>]) -> String {
    let numbers = values.iter().flatten().copied();
    let min = numbers.clone().fold(f32::INFINITY, f32::min);
    let max = numbers.fold(f32::NEG_INFINITY, f32::max);
    let mut line = String::new();
    for value in values {
        let Some(value) = value else {
            line.push('·');
            continue;
        };
        if min >= max {
            line.push('─');
            continue;
        }
        let level = (value - min) / (max - min);
        let step = [0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875]
            .partition_point(|&threshold| level >= threshold);
        line.push(['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][step]);
    }
    line
}

fn session(out: &mut impl Write, terminal: Terminal, report: &StatusReport<'_>) -> io::Result<()> {
    let snapshot = report.snapshot;
    let newest = snapshot.newest_frame();
    if let Some(session) = snapshot.session() {
        let (tone, state) = match (report.writer, session.clean_stop) {
            (WriterPresence::Writing, _) => (
                Tone::Good,
                format!("Recording since {}", session.started.local_in(report.zone)),
            ),
            (WriterPresence::Idle, Some(at)) => (
                Tone::Strong,
                format!("Stopped cleanly at {}", at.local_in(report.zone)),
            ),
            (WriterPresence::Idle, None) => {
                (Tone::Warning, "Stopped without a clean shutdown".to_owned())
            }
        };
        let state = format!("{state}  ·  Session {}", session.session);
        writeln!(out, "  {}", terminal.paint(tone, terminal.wrap(&state, 2)))?;
        if let Some(previous) = session.previous {
            let end = match previous.end {
                SessionEnd::Clean { at } => {
                    format!("stopped cleanly at {}", at.local_in(report.zone))
                }
                SessionEnd::Unclean {
                    last_alive: Some(at),
                } => format!("unclean stop, last sample {}", at.local_in(report.zone)),
                SessionEnd::Unclean { last_alive: None } => {
                    "unclean stop before its first sample".to_owned()
                }
            };
            writeln!(
                out,
                "  Previous   {}",
                terminal.wrap(&format!("#{}  {end}", previous.session), 13)
            )?;
        }
    } else {
        writeln!(out, "  Recorder has never started on this ring.")?;
    }
    if let Some(frame) = &newest {
        let age = Span(report.now.since(frame.sample.utc));
        let mut text = format!(
            "{}  ·  {age} ago  ·  #{}",
            frame.sample.utc.local_in(report.zone),
            frame.seq
        );
        if snapshot
            .session()
            .is_some_and(|session| frame.session != session.session)
        {
            text = format!("{text} from session {} (no new samples yet)", frame.session);
        }
        writeln!(out, "  Latest     {}", terminal.wrap(&text, 13))?;
    } else {
        writeln!(out, "  Latest     No samples yet")?;
    }
    let mut history = format!(
        "{} / {} blocks",
        snapshot.blocks_in_use(),
        snapshot.data_slots()
    );
    if let (Some(first), Some(last)) = (snapshot.oldest_frame(), newest) {
        let span = Span(last.sample.utc.since(first.sample.utc));
        history = format!(
            "{history}  ·  {span} from {}",
            first.sample.utc.local_in(report.zone)
        );
    }
    writeln!(out, "  History    {}", terminal.wrap(&history, 13))?;
    writeln!(
        out,
        "  Ring       {}",
        terminal.wrap(&report.ring_path.display().to_string(), 13)
    )?;
    crash_key(out, terminal, report.crash_key)
}

/// The crash key on one line, in the warning color when none works or a driver's values have a
/// problem.
fn crash_key(
    out: &mut impl Write,
    terminal: Terminal,
    summary: &CrashKeySummary,
) -> io::Result<()> {
    let tone = if summary.working.is_empty() || !summary.problems.is_empty() {
        Tone::Warning
    } else {
        Tone::Good
    };
    let text = summary.to_string().replace('`', "");
    writeln!(
        out,
        "  Crash key  {}",
        terminal.paint(tone, terminal.wrap(&text, 13))
    )
}

#[cfg(test)]
mod tests {
    use blackbox_core::doctor::{CrashKeySummary, KeyboardCrashSettings, KeyboardDriver};
    use blackbox_core::{Catalog, Channel, Prominence, SampleReading, Unit};

    use super::StatusView;
    use crate::terminal::Terminal;

    fn crash_key_line(keyboards: &[KeyboardCrashSettings]) -> String {
        let mut out = Vec::new();
        super::crash_key(
            &mut out,
            Terminal::plain(200),
            &CrashKeySummary::of(keyboards),
        )
        .expect("writes to memory");
        String::from_utf8(out).expect("UTF-8")
    }

    #[test]
    fn the_crash_key_is_one_line_with_the_command_that_sets_one() {
        let keyboard = KeyboardCrashSettings {
            driver: KeyboardDriver::Kbdhid,
            installed: true,
            crash_on_ctrl_scroll: None,
            dump1_keys: Some(2),
            dump2_key: Some(0x0f),
        };
        assert_eq!(
            crash_key_line(&[keyboard]),
            "  Crash key  hold right Ctrl and press Backspace twice on USB keyboards (kbdhid, \
             from crashdump)\n",
            "a custom combination"
        );
        let none = KeyboardCrashSettings {
            dump1_keys: None,
            dump2_key: None,
            ..keyboard
        };
        assert_eq!(
            crash_key_line(&[none]),
            "  Crash key  none configured; blackbox doctor --fix --crash-key sets one\n",
            "none, without the backticks"
        );
    }

    #[test]
    fn trends_keep_missing_readings_distinct_from_a_constant_value() {
        assert_eq!(super::sparkline(&[None, Some(5.0), Some(5.0)]), "·──");
        assert_eq!(
            super::sparkline(&[Some(1.0), None, Some(3.0), Some(2.0)]),
            "▁·█▅"
        );
    }

    #[test]
    fn a_board_without_summary_channels_still_shows_one_reading_per_unit() {
        let channel = |key, unit| Channel::new(key, unit, "board", Prominence::Detail);
        let catalog = Catalog {
            channels: vec![
                channel("board.0.voltage1", Unit::Volts),
                channel("board.0.voltage2", Unit::Volts),
                channel("board.0.fan1", Unit::Rpm),
                channel("board.0.temp1", Unit::Celsius),
            ],
            sources: Vec::new(),
        };
        let channels = StatusView::Summary.channels(&catalog);
        assert_eq!(channels.len(), 3, "one voltage, temperature and fan");
        let reading = SampleReading {
            channel: catalog.channels[0].id,
            value: 1.234,
            age_ms: 32,
        };
        assert_eq!(super::measurement(Some(reading), Unit::Volts), "1.234 V");
        assert_eq!(StatusView::All.channels(&catalog).len(), 4, "both voltages");
    }
}
