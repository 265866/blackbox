use std::collections::BTreeSet;
use std::fmt::{self, Display, Formatter};

use crate::channel::{ChannelId, Prominence};
use crate::ring::Catalog;
use crate::sample::{SampleFrame, SampleReading};
use crate::unit::Unit;
use crate::utc_micros::UtcOffset;

/// Recent frames as a table: a row per frame, a column per channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailTable {
    columns: Vec<Column>,
    rows: Vec<Vec<String>>,
}

/// Which channels a [`TailTable`] shows, and how.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TailOptions {
    /// The channels to show.
    pub columns: TailColumns,
    /// Whether each value shows its age.
    pub ages: AgeDisplay,
    /// The clock the times are shown on.
    pub offset: UtcOffsetChoice,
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

/// The offset from UTC times are shown at, UTC unless set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcOffsetChoice(pub UtcOffset);

impl Default for UtcOffsetChoice {
    fn default() -> Self {
        Self(UtcOffset::UTC)
    }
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
    /// The table of `frames`, naming channels from `catalog` when there is one.
    #[must_use]
    pub fn new(frames: &[SampleFrame], catalog: Option<&Catalog>, options: &TailOptions) -> Self {
        let mut columns = vec![Column {
            key: "time".to_owned(),
            unit: options.offset.0.to_string(),
            channel: None,
        }];
        columns.extend(channel_columns(frames, catalog, &options.columns));
        let mut rows = Vec::with_capacity(frames.len());
        for frame in frames {
            let mut row = Vec::with_capacity(columns.len());
            row.push(frame.sample.utc.local(options.offset.0).time_of_day());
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
        Self { columns, rows }
    }

    /// Whether the table has no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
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
        write_row(f, &widths, &headings)?;
        write_row(f, &widths, &units)?;
        for row in &self.rows {
            let cells: Vec<&str> = row.iter().map(String::as_str).collect();
            write_row(f, &widths, &cells)?;
        }
        Ok(())
    }
}

/// One line of the table, the first cell left-aligned and the rest right-aligned.
fn write_row(f: &mut Formatter<'_>, widths: &[usize], cells: &[&str]) -> fmt::Result {
    let mut line = String::new();
    for (index, (cell, &width)) in cells.iter().zip(widths).enumerate() {
        let padded = if index == 0 {
            format!("{cell:<width$}")
        } else {
            format!("  {cell:>width$}")
        };
        line.push_str(&padded);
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
    let value = f64::from(reading.value);
    let text = match unit {
        Some(Unit::Flags) => format!("0x{:x}", flags(value)),
        Some(Unit::Megahertz | Unit::Rpm) => format!("{value:.0}"),
        Some(Unit::Gibibytes | Unit::Milliseconds) => format!("{value:.2}"),
        Some(Unit::Count) if value.fract() == 0.0 => format!("{value:.0}"),
        Some(Unit::Watts | Unit::Percent | Unit::Celsius | Unit::Count) | None => {
            format!("{value:.1}")
        }
    };
    match ages {
        AgeDisplay::Hide => text,
        AgeDisplay::Show => format!("{text} ({:.1}s)", f64::from(reading.age_ms) / 1000.0),
    }
}

/// A flags value as the bits it holds.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "flag values are stored as whole non-negative floats, so the integer is exact"
)]
fn flags(value: f64) -> u64 {
    value.max(0.0) as u64
}

#[cfg(test)]
mod tests {
    use super::{AgeDisplay, TailColumns, TailOptions, TailTable, UtcOffsetChoice};
    use crate::channel::{Channel, ChannelId, Prominence};
    use crate::mono_nanos::MonoNanos;
    use crate::ring::Catalog;
    use crate::sample::{Sample, SampleFrame, SampleReading};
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
    fn every_channel_includes_unnamed_ones_by_id() {
        let options = TailOptions {
            columns: TailColumns::All,
            ages: AgeDisplay::Show,
            offset: UtcOffsetChoice(UtcOffset::from_minutes(60)),
        };
        let table = TailTable::new(&[frame(1, 10.0)], Some(&catalog()), &options);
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
        let table = TailTable::new(&[frame(1, 10.0)], Some(&catalog()), &options);
        assert!(
            table.to_string().starts_with("time          gpu.reasons\n"),
            "{table}"
        );
    }

    #[test]
    fn a_missing_value_shows_a_dash() {
        let mut frame = frame(1, 10.0);
        frame.sample.readings.clear();
        let table = TailTable::new(&[frame], Some(&catalog()), &TailOptions::default());
        assert!(table.to_string().ends_with("  -\n"), "{table}");
    }

    #[test]
    fn no_frames_make_an_empty_table() {
        let table = TailTable::new(&[], Some(&catalog()), &TailOptions::default());
        assert!(table.is_empty(), "no rows");
    }
}
