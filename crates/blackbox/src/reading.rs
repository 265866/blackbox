use std::error::Error;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use blackbox_core::{
    AgeDisplay, RingSnapshot, StatusReport, SystemClock, TailColumns, TailOptions, TailTable,
    TimeZone, UtcOffset,
};
use blackbox_win::{LocalZone, RingFile};

use crate::data_location::{DataLocation, DataUse};

/// `blackbox status`: where the ring is, whether a recorder writes it, how fresh it is, and
/// what each source found.
pub(crate) fn status(data_dir: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    use blackbox_core::Clock as _;

    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let path = location.ring();
    let snapshot = read(&location)?;
    let zone = LocalZone::current();
    let report = StatusReport {
        ring_path: &path,
        snapshot: &snapshot,
        writer: RingFile::writer_presence(&path)?,
        now: SystemClock::start().utc(),
        zone: local_zone(zone.as_ref()),
    };
    write!(io::stdout().lock(), "{report}")?;
    Ok(())
}

/// `blackbox tail`: the samples of the last `seconds` before the newest, as a table.
pub(crate) fn tail(
    data_dir: Option<PathBuf>,
    seconds: u64,
    columns: TailColumns,
    ages: AgeDisplay,
) -> Result<(), Box<dyn Error>> {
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
    write!(io::stdout().lock(), "{table}")?;
    Ok(())
}

fn read(location: &DataLocation) -> Result<RingSnapshot, Box<dyn Error>> {
    let path = location.ring();
    if !path.exists() {
        return Err(format!(
            "there is no ring at {}; start one with `blackbox run` or `blackbox install`, or \
             point at another directory with --data-dir",
            path.display()
        )
        .into());
    }
    let mut file = RingFile::open_for_reading(&path)?;
    Ok(RingSnapshot::read(&mut file)?)
}

/// The clock to show times on: Windows's time zone, or UTC when Windows can't say.
pub(crate) fn local_zone(zone: Option<&LocalZone>) -> &dyn TimeZone {
    match zone {
        Some(zone) => zone,
        None => &UtcOffset::UTC,
    }
}
