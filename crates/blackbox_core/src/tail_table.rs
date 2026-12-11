use std::collections::BTreeSet;
use std::fmt::{self, Display, Formatter};
use std::ops::Range;

use crate::channel::{ChannelId, Prominence};
use crate::ring::Catalog;
use crate::sample::{SampleFrame, SampleReading};
use crate::time_zone::TimeZone;
use crate::unit::Unit;
use crate::utc_micros::UtcOffset;

/// Recent frames as a table: a row per frame, a column per channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailTable {
    columns: Vec<Column>,
    rows: Vec<Vec<String>>,
    width: usize,
}

/// Which channels a [`TailTable`] shows, and how.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TailOptions {
    /// The channels to show.
    pub columns: TailColumns,
    /// Whether each value shows its age.
    pub ages: AgeDisplay,
}

/// The channels a [`TailTable`] shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TailColumns {
    /// The few channels that summarize the machine.
    #[default]
    Summary,
    /// Every channel.
    All,
    /// The channels whose key contains any of these.
    Matching(Vec<String>),
}

/// Whether each value shows how long ago it last changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AgeDisplay {
    /// Values alone.
    #[default]
    Hide,
    /// Each value followed by its age, such as `41.0 (2.3s)`.
    Show,
}

/// One column: its heading, its unit and the channel it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Column {
    key: String,
    unit: String,
    channel: Option<ChannelColumn>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChannelColumn {
    id: ChannelId,
    unit: Option<Unit>,
}

impl TailTable {
    /// The table of `frames`, naming channels from `catalog` when there is one, with times on
    /// the clock of `zone`. The time column's heading gives the first frame's offset from UTC,
    /// and a frame on another offset, after a daylight saving change, gives its own.
    #[must_use]
    pub fn new(
        frames: &[SampleFrame],
        catalog: Option<&Catalog>,
        options: &TailOptions,
        zone: &dyn TimeZone,
    ) -> Self {
        let heading_offset = frames
            .first()
            .map_or(UtcOffset::UTC, |frame| zone.offset_at(frame.sample.utc));
        let mut columns = vec![Column {
            key: "time".to_owned(),
            unit: heading_offset.to_string(),
            channel: None,
        }];
        columns.extend(channel_columns(frames, catalog, &options.columns));
        let mut rows = Vec::with_capacity(frames.len());
        for frame in frames {
            let mut row = Vec::with_capacity(columns.len());
            let time = frame.sample.utc.local_in(zone);
            row.push(if time.offset() == heading_offset {
                time.time_of_day()
            } else {
                format!("{} {}", time.time_of_day(), time.offset())
            });
            for column in &columns[1..] {
                let reading = column.channel.and_then(|channel| {
                    frame
                        .sample
                        .readings
                        .iter()
                        .find(|reading| reading.channel == channel.id)
                        .map(|reading| (channel.unit, *reading))
                });
                row.push(match reading {
                    Some((unit, reading)) => cell(unit, reading, options.ages),
                    None => "-".to_owned(),
                });
            }
            rows.push(row);
        }
        Self {
            columns,
            rows,
            width: usize::MAX,
        }
    }

    /// Fits as many channels as possible beside the time column, repeating the timestamps
    /// for each group. A single channel wider than the available space stays intact.
    #[must_use]
    pub fn with_width(mut self, columns: usize) -> Self {
        self.width = columns;
        self
    }

    /// Whether the table has no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The number of matching channels, excluding the time column.
    #[must_use]
    pub fn channel_count(&self) -> usize {
        self.columns.len() - 1
    }
}

impl Display for TailTable {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let widths: Vec<usize> = self
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                let values = self.rows.iter().map(|row| row[index].len());
                values
                    .chain([column.key.len(), column.unit.len()])
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let headings: Vec<&str> = self
            .columns
            .iter()
            .map(|column| column.key.as_str())
            .collect();
        let units: Vec<&str> = self
            .columns
            .iter()
            .map(|column| column.unit.as_str())
            .collect();
        let mut first = 1;
        loop {
            let mut end = first;
            let mut used = widths[0];
            while end < widths.len() {
                used += widths[end] + 2;
                if used > self.width && end > first {
                    break;
                }
                end += 1;
            }
            write_row(f, &widths, &headings, first..end)?;
            write_row(f, &widths, &units, first..end)?;
            for row in &self.rows {
                write_row(f, &widths, row, first..end)?;
            }
            if end == widths.len() {
                return Ok(());
            }
            writeln!(f)?;
            first = end;
        }
    }
}

/// One line of the table, the first cell left-aligned and the rest right-aligned.
fn write_row(
    f: &mut Formatter<'_>,
    widths: &[usize],
    cells: &[impl AsRef<str>],
    columns: Range<usize>,
) -> fmt::Result {
    use std::fmt::Write as _;

    let mut line = format!("{:<width$}", cells[0].as_ref(), width = widths[0]);
    for index in columns {
        write!(
            line,
            "  {:>width$}",
            cells[index].as_ref(),
            width = widths[index]
        )?;
    }
    writeln!(f, "{}", line.trim_end())
}

/// The columns `choice` picks, in catalog order, then any channel the frames hold that the
/// catalog doesn't name, by id, when every channel is asked for.
fn channel_columns(
    frames: &[SampleFrame],
    catalog: Option<&Catalog>,
    choice: &TailColumns,
) -> Vec<Column> {
    let mut columns = Vec::new();
    let mut named = BTreeSet::new();
    for channel in catalog.map_or(&[][..], |catalog| &catalog.channels) {
        named.insert(channel.id);
        let shown = match choice {
            TailColumns::Summary => channel.prominence == Prominence::Summary,
            TailColumns::All => true,
            TailColumns::Matching(patterns) => patterns
                .iter()
                .any(|pattern| channel.key.contains(pattern.as_str())),
        };
        if shown {
            columns.push(Column {
                key: channel.key.clone(),
                unit: channel.unit.symbol().to_owned(),
                channel: Some(ChannelColumn {
                    id: channel.id,
                    unit: Some(channel.unit),
                }),
            });
        }
    }
    let unnamed_shown = matches!(choice, TailColumns::All) || catalog.is_none();
    if unnamed_shown {
        let unnamed: BTreeSet<ChannelId> = frames
            .iter()
            .flat_map(|frame| &frame.sample.readings)
            .map(|reading| reading.channel)
            .filter(|id| !named.contains(id))
            .collect();
        for id in unnamed {
            columns.push(Column {
                key: id.to_string(),
                unit: String::new(),
                channel: Some(ChannelColumn { id, unit: None }),
            });
        }
    }
    columns
}

/// A value as the table shows it, with the precision its unit needs.
fn cell(unit: Option<Unit>, reading: SampleReading, ages: AgeDisplay) -> String {
    let text = unit.map_or_else(
        || format!("{:.1}", reading.value),
        |unit| reading.value_text(unit),
    );
    match ages {
        AgeDisplay::Hide => text,
        AgeDisplay::Show => format!("{text} ({:.1}s)", f64::from(reading.age_ms) / 1000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::{AgeDisplay, TailColumns, TailOptions, TailTable};
    use crate::channel::{Channel, ChannelId, Prominence};
    use crate::mono_nanos::MonoNanos;
    use crate::ring::Catalog;
    use crate::sample::{Sample, SampleFrame, SampleReading};
    use crate::time_zone::TimeZone;
    use crate::unit::Unit;
    use crate::utc_micros::{UtcMicros, UtcOffset};

    fn catalog() -> Catalog {
        Catalog {
            channels: vec![
                Channel::new("cpu.power", Unit::Watts, "test", Prominence::Summary),
                Channel::new("gpu.reasons", Unit::Flags, "test", Prominence::Detail),
            ],
            sources: Vec::new(),
        }
    }

    fn frame(seq: u64, power: f32) -> SampleFrame {
        let catalog = catalog();
        SampleFrame {
            seq,
            session: 1,
            sample: Sample {
                mono: MonoNanos::from_nanos(seq * 100_000_000),
                utc: UtcMicros::from_micros(
                    1_893_456_000_000_000 + i64::try_from(seq).expect("small") * 100_000,
                ),
                readings: vec![
                    SampleReading {
                        channel: catalog.channels[0].id,
                        value: power,
                        age_ms: 1500,
                    },
                    SampleReading {
                        channel: catalog.channels[1].id,
                        value: 4.0,
                        age_ms: 0,
                    },
                    SampleReading {
                        channel: ChannelId::from_raw(0xab),
                        value: 2.0,
                        age_ms: 0,
                    },
                ],
            },
        }
    }

    #[test]
    fn the_summary_shows_summary_channels_aligned() {
        let table = TailTable::new(
            &[frame(1, 65.25), frame(2, 7.0)],
            Some(&catalog()),
            &TailOptions::default(),
            &UtcOffset::UTC,
        );
        assert_eq!(
            table.to_string(),
            "time          cpu.power\n\
             UTC+00:00             W\n\
             00:00:00.100       65.2\n\
             00:00:00.200        7.0\n",
            "a time column and the one summary channel"
        );
    }

    #[test]
    fn a_narrow_table_repeats_the_times_for_every_group_of_channels() {
        let options = TailOptions {
            columns: TailColumns::All,
            ..TailOptions::default()
        };
        let table = TailTable::new(
            &[frame(1, 65.25)],
            Some(&catalog()),
            &options,
            &UtcOffset::UTC,
        );
        let text = table.with_width(25).to_string();
        assert_eq!(text.matches("00:00:00.100").count(), 3, "{text}");
        assert!(text.lines().all(|line| line.len() <= 25), "{text}");
        assert!(
            text.contains("cpu.power") && text.contains("65.2"),
            "{text}"
        );
        assert!(
            text.contains("gpu.reasons") && text.contains("0x4"),
            "{text}"
        );
        assert!(text.contains("#000000ab") && text.contains("2.0"), "{text}");
    }

    #[test]
    fn every_channel_includes_unnamed_ones_by_id() {
        let options = TailOptions {
            columns: TailColumns::All,
            ages: AgeDisplay::Show,
        };
        let table = TailTable::new(
            &[frame(1, 10.0)],
            Some(&catalog()),
            &options,
            &UtcOffset::from_minutes(60),
        );
        assert_eq!(
            table.to_string(),
            "time            cpu.power  gpu.reasons   #000000ab\n\
             UTC+01:00               W         bits\n\
             01:00:00.100  10.0 (1.5s)   0x4 (0.0s)  2.0 (0.0s)\n",
            "flags in hex, ages, and the channel the catalog doesn't name"
        );
    }

    #[test]
    fn matching_picks_channels_by_part_of_their_key() {
        let options = TailOptions {
            columns: TailColumns::Matching(vec!["reasons".to_owned()]),
            ..TailOptions::default()
        };
        let table = TailTable::new(
            &[frame(1, 10.0)],
            Some(&catalog()),
            &options,
            &UtcOffset::UTC,
        );
        assert!(
            table.to_string().starts_with("time          gpu.reasons\n"),
            "{table}"
        );
    }

    #[test]
    fn a_missing_value_shows_a_dash() {
        let mut frame = frame(1, 10.0);
        frame.sample.readings.clear();
        let table = TailTable::new(
            &[frame],
            Some(&catalog()),
            &TailOptions::default(),
            &UtcOffset::UTC,
        );
        assert!(table.to_string().ends_with("  -\n"), "{table}");
    }

    #[test]
    fn no_frames_make_an_empty_table() {
        let table = TailTable::new(
            &[],
            Some(&catalog()),
            &TailOptions::default(),
            &UtcOffset::UTC,
        );
        assert!(table.is_empty(), "no rows");
    }

    /// A made-up zone that moves from UTC-08:00 to UTC-07:00 at `change`, as local time does at
    /// a daylight saving change.
    #[derive(Debug)]
    struct Changing {
        change: UtcMicros,
    }

    impl TimeZone for Changing {
        fn offset_at(&self, at: UtcMicros) -> UtcOffset {
            UtcOffset::from_minutes(if at < self.change { -480 } else { -420 })
        }
    }

    #[test]
    fn a_frame_after_a_daylight_saving_change_shows_its_own_offset() {
        let zone = Changing {
            change: UtcMicros::from_micros(1_893_456_000_250_000),
        };
        let frames = [frame(1, 1.0), frame(2, 2.0), frame(3, 3.0)];
        let table = TailTable::new(&frames, Some(&catalog()), &TailOptions::default(), &zone);
        let text = table.to_string();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[1].starts_with("UTC-08:00 "), "{text}");
        assert!(lines[2].starts_with("16:00:00.100 "), "{text}");
        assert!(lines[3].starts_with("16:00:00.200 "), "{text}");
        assert!(
            lines[4].starts_with("17:00:00.300 UTC-07:00"),
            "the hour moves forward and says so: {text}"
        );
    }
}
