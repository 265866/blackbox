use std::collections::HashMap;
use std::error::Error;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

use blackbox_core::incidents::Span;
use blackbox_core::{
    Catalog, Channel, ChannelId, RingSnapshot, SampleFrame, SampleReading, UtcMicros,
    WriterPresence,
};
use blackbox_win::RingFile;

use crate::data_location::{DataLocation, DataUse};
use crate::status_view::{self, StatusView};
use crate::terminal::{Terminal, Tone};

/// A column per channel, with a gap wherever the source missed a sample.
pub(crate) struct SensorWindow {
    pub(crate) times: Vec<UtcMicros>,
    catalog: Catalog,
    columns: HashMap<ChannelId, Vec<Option<SampleReading>>>,
}

pub(crate) struct Recording {
    pub(crate) window: SensorWindow,
    pub(crate) writer: WriterPresence,
    pub(crate) session: String,
}

impl Recording {
    pub(crate) fn read(
        location: &DataLocation,
        cache: &mut Option<RingSnapshot>,
    ) -> Result<Self, Box<dyn Error>> {
        let path = location.ring();
        if !path.try_exists()? {
            return Err(format!("No recording in {}", location.dir().display()).into());
        }
        let mut file = RingFile::open_for_reading(&path)?;
        let snapshot = if let Some(snapshot) = cache {
            snapshot.refresh(&mut file)?;
            snapshot
        } else {
            cache.insert(RingSnapshot::read(&mut file)?)
        };
        let session = snapshot
            .session()
            .ok_or("Waiting for the first recording")?;
        let catalog = snapshot
            .catalog()
            .ok_or("Missing sensor catalog. Use blackbox tail --all to read surviving samples.")?;
        let writer = RingFile::writer_presence(&path)?;
        let mut frames = snapshot.frames_within(Duration::from_secs(30));
        frames.retain(|frame| frame.session == session.session);
        let length = frames.last().map_or(Duration::ZERO, |frame| {
            frame.sample.utc.since(session.started)
        });
        let end = match (writer, session.clean_stop) {
            (WriterPresence::Writing, _) => "",
            (WriterPresence::Idle, Some(_)) => "  ·  Clean stop",
            (WriterPresence::Idle, None) => "  ·  Unclean stop",
        };
        Ok(Self {
            window: SensorWindow::new(catalog.clone(), &frames),
            writer,
            session: format!("Session #{}  ·  {}{end}", session.session, Span(length)),
        })
    }
}

impl SensorWindow {
    pub(crate) fn new(catalog: Catalog, frames: &[SampleFrame]) -> Self {
        let mut columns: HashMap<_, _> = catalog
            .channels
            .iter()
            .map(|channel| (channel.id, vec![None; frames.len()]))
            .collect();
        for (index, frame) in frames.iter().enumerate() {
            for &reading in &frame.sample.readings {
                if let Some(column) = columns.get_mut(&reading.channel) {
                    column[index] = Some(reading);
                }
            }
        }
        Self {
            catalog,
            times: frames.iter().map(|frame| frame.sample.utc).collect(),
            columns,
        }
    }

    pub(crate) fn channels(&self, view: StatusView, filter: &str) -> Vec<&Channel> {
        let mut matches = view.channels(&self.catalog);
        if !filter.is_empty() {
            let needle = filter.to_lowercase();
            matches.retain(|channel| channel.key.to_lowercase().contains(&needle));
        }
        matches
    }

    pub(crate) fn values(&self, channel: &Channel) -> &[Option<SampleReading>] {
        &self.columns[&channel.id]
    }
}

pub(crate) fn range(values: &[Option<SampleReading>]) -> [Option<SampleReading>; 2] {
    let readings = values.iter().flatten().copied();
    [
        readings.clone().min_by(|a, b| a.value.total_cmp(&b.value)),
        readings.max_by(|a, b| a.value.total_cmp(&b.value)),
    ]
}

pub(crate) fn print(
    data_dir: Option<PathBuf>,
    filter: &str,
    terminal: Option<Terminal>,
) -> Result<(), Box<dyn Error>> {
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let recording = Recording::read(&location, &mut None)?;
    let window = &recording.window;
    let mut out = io::stdout().lock();
    let channels = window.channels(StatusView::All, filter);
    if let Some(terminal) = terminal {
        terminal.title(&mut out, "Sensors")?;
        if channels.is_empty() {
            writeln!(
                out,
                "  {}",
                terminal.wrap("No channels match this selection.", 2)
            )?;
        } else {
            write_ranges(&mut out, terminal, window, &channels)?;
        }
        writeln!(out)?;
    } else if channels.is_empty() {
        writeln!(out, "No channels match this selection.")?;
    } else {
        writeln!(
            out,
            "{:<34} {:>13} {:>13} {:>13}",
            "Sensor (30 s)", "Latest", "Minimum", "Maximum"
        )?;
        for channel in channels {
            let [latest, min, max] = measurements(window, channel);
            writeln!(
                out,
                "{:<34} {latest:>13} {min:>13} {max:>13}",
                channel.key.replace(char::is_control, " ")
            )?;
        }
    }
    Ok(())
}

fn measurements(window: &SensorWindow, channel: &Channel) -> [String; 3] {
    let values = window.values(channel);
    let [min, max] = range(values);
    [values.last().copied().flatten(), min, max]
        .map(|reading| status_view::measurement(reading, channel.unit))
}

fn write_ranges(
    out: &mut impl Write,
    terminal: Terminal,
    window: &SensorWindow,
    channels: &[&Channel],
) -> io::Result<()> {
    let key_width = terminal.width.saturating_sub(2 + 3 * 14 + 1).min(64);
    let stacked = key_width < 16;
    let heading = if stacked {
        "Last 30 seconds".to_owned()
    } else {
        format!(
            "{:<key_width$} {:>13} {:>13} {:>13}",
            "Sensor (30 s)", "Latest", "Minimum", "Maximum"
        )
    };
    writeln!(out, "  {}", terminal.paint(Tone::Muted, heading))?;
    for channel in channels {
        let key = channel.key.replace(char::is_control, " ");
        let values = measurements(window, channel);
        if stacked || values.iter().any(|value| value.chars().count() > 13) {
            writeln!(
                out,
                "\n  {}",
                terminal.paint(Tone::Strong, terminal.wrap(&key, 2))
            )?;
            for (label, value) in ["Latest", "Minimum", "Maximum"].into_iter().zip(values) {
                writeln!(out, "    {label:<7}  {}", terminal.wrap(&value, 13))?;
            }
        } else {
            let [latest, min, max] = values;
            let latest = terminal.paint(Tone::Strong, format_args!("{latest:>13}"));
            let name = if key.chars().count() > key_width {
                writeln!(out, "  {}", terminal.wrap(&key, 2))?;
                ""
            } else {
                &key
            };
            writeln!(out, "  {name:<key_width$} {latest} {min:>13} {max:>13}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use blackbox_core::{Catalog, Channel, Prominence, Unit};

    use super::SensorWindow;
    use crate::status_view::StatusView;
    use crate::terminal::Terminal;

    #[test]
    fn narrow_sensor_ranges_keep_long_keys_and_label_missing_values() {
        let key = "board.hwinfo.temperature.regulator";
        let window = SensorWindow::new(
            Catalog {
                channels: vec![Channel::new(
                    key,
                    Unit::Celsius,
                    "board",
                    Prominence::Detail,
                )],
                sources: Vec::new(),
            },
            &[],
        );
        let channels = window.channels(StatusView::All, "");
        for width in [24, 40, 60, 61, 72, 80] {
            let mut out = Vec::new();
            super::write_ranges(&mut out, Terminal::plain(width), &window, &channels)
                .expect("write to memory");
            let text = String::from_utf8(out).expect("readable text");
            assert!(
                text.lines().all(|line| line.chars().count() < width),
                "{width}: {text}"
            );
            assert!(
                text.replace(char::is_whitespace, "").contains(key),
                "{text}"
            );
            for column in ["Latest", "Minimum", "Maximum"] {
                assert!(text.contains(column), "{text}");
            }
            assert_eq!(text.matches("— °C").count(), 3, "{text}");
        }
    }
}
