use std::collections::HashMap;
use std::error::Error;
use std::io;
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

pub(crate) fn print(data_dir: Option<PathBuf>, filter: &str) -> Result<(), Box<dyn Error>> {
    use std::io::Write as _;
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let recording = Recording::read(&location, &mut None)?;
    let window = &recording.window;
    let mut out = io::stdout().lock();
    let channels = window.channels(StatusView::All, filter);
    if channels.is_empty() {
        writeln!(out, "No channels match this selection.")?;
        return Ok(());
    }
    writeln!(
        out,
        "{:<34} {:>13} {:>13} {:>13}",
        "Sensor (30 s)", "Latest", "Minimum", "Maximum"
    )?;
    for channel in channels {
        let values = window.values(channel);
        let [min, max] = range(values);
        let show = |value| status_view::measurement(value, channel.unit);
        writeln!(
            out,
            "{:<34} {:>13} {:>13} {:>13}",
            channel.key.replace(char::is_control, " "),
            show(values.last().copied().flatten()),
            show(min),
            show(max)
        )?;
    }
    Ok(())
}
