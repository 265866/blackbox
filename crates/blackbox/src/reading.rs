use std::error::Error;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use blackbox_core::doctor::CrashKeySummary;
use blackbox_core::{
    AgeDisplay, RingSnapshot, StatusReport, SystemClock, TailColumns, TailOptions, TailTable,
    TimeZone, UtcOffset,
};
use blackbox_win::{LocalZone, RingFile};

use crate::data_location::{DataLocation, DataUse};
use crate::status_view::StatusView;
use crate::terminal::Terminal;

/// `blackbox status`: where the ring is, whether a recorder writes it, how fresh it is, the
/// crash key, and what each source found.
pub(crate) fn status(
    data_dir: Option<PathBuf>,
    view: StatusView,
    terminal: Option<Terminal>,
) -> Result<(), Box<dyn Error>> {
    use blackbox_core::Clock as _;

    let explicit = data_dir.is_some();
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let path = location.ring();
    let snapshot = read(&location)?;
    let zone = LocalZone::current();
    let crash_key = CrashKeySummary::of(&blackbox_win::keyboard_crash_settings());
    let report = StatusReport {
        ring_path: &path,
        snapshot: &snapshot,
        writer: RingFile::writer_presence(&path)?,
        now: SystemClock::start().utc(),
        zone: local_zone(zone.as_ref()),
        crash_key: &crash_key,
    };
    let mut out = io::stdout().lock();
    if let Some(terminal) = terminal {
        view.write(
            &mut out,
            terminal,
            &report,
            explicit.then_some(location.dir()),
        )?;
    } else {
        write!(out, "{report}")?;
    }
    Ok(())
}

/// `blackbox tail`: the samples of the last `seconds` before the newest, as a table.
pub(crate) fn tail(
    data_dir: Option<PathBuf>,
    seconds: u64,
    columns: TailColumns,
    ages: AgeDisplay,
    terminal: Option<Terminal>,
) -> Result<(), Box<dyn Error>> {
    let explicit = data_dir.is_some();
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let snapshot = read(&location)?;
    let zone = LocalZone::current();
    let frames = snapshot.frames_within(Duration::from_secs(seconds));
    let options = TailOptions { columns, ages };
    let table = TailTable::new(
        &frames,
        snapshot.catalog(),
        &options,
        local_zone(zone.as_ref()),
    );
    if table.is_empty() {
        return Err(format!("{} holds no samples yet", location.ring().display()).into());
    }
    let mut out = io::stdout().lock();
    if let Some(terminal) = terminal {
        terminal.title(&mut out, "Recent samples")?;
        if table.channel_count() == 0 {
            writeln!(out, "  No channels match this selection.")?;
        } else {
            write!(out, "{}", table.with_width(terminal.width - 1))?;
        }
        writeln!(out)?;
        terminal.hint(
            &mut out,
            "blackbox status --all",
            "Find channel names for --channel",
            explicit.then_some(location.dir()),
        )?;
        writeln!(out)?;
    } else {
        write!(out, "{table}")?;
    }
    Ok(())
}

fn read(location: &DataLocation) -> Result<RingSnapshot, Box<dyn Error>> {
    let path = location.ring();
    if !path.try_exists()? {
        return Err(format!(
            r"there is no ring at {}

  Record for 10 seconds in a writable folder
    blackbox run --data-dir .\capture --duration 10
    blackbox status --data-dir .\capture

  To record at boot, run blackbox install as administrator.
  To read another recording, pass --data-dir <PATH>.",
            path.display()
        )
        .into());
    }
    let mut file = RingFile::open_for_reading(&path)?;
    Ok(RingSnapshot::read(&mut file)?)
}

/// The requested time range in an empty report.
pub(crate) fn time_range(since: Option<Duration>) -> String {
    match since.map(|span| span.as_secs() / 86_400) {
        Some(1) => " in the last day".to_owned(),
        Some(days) => format!(" in the last {days} days"),
        None => String::new(),
    }
}

/// The clock to show times on: Windows's time zone, or UTC when Windows can't say.
pub(crate) fn local_zone(zone: Option<&LocalZone>) -> &dyn TimeZone {
    match zone {
        Some(zone) => zone,
        None => &UtcOffset::UTC,
    }
}
