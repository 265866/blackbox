use std::error::Error;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use blackbox_core::{
    AgeDisplay, RingSnapshot, StatusReport, SystemClock, TailColumns, TailOptions, TailTable,
    UtcOffsetChoice,
};
use blackbox_win::RingFile;

use crate::data_location::{DataLocation, DataUse};

/// `blackbox status`: where the ring is, whether a recorder writes it, how fresh it is, and
/// what each source found.
pub(crate) fn status(data_dir: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    use blackbox_core::Clock as _;

    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    let path = location.ring();
    let snapshot = read(&location)?;
    let report = StatusReport {
        ring_path: &path,
        snapshot: &snapshot,
        writer: RingFile::writer_presence(&path)?,
        now: SystemClock::start().utc(),
        offset: blackbox_win::local_offset(),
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
    let frames = snapshot.frames_within(Duration::from_secs(seconds));
    let options = TailOptions {
        columns,
        ages,
        offset: UtcOffsetChoice(blackbox_win::local_offset()),
    };
    let table = TailTable::new(&frames, snapshot.catalog(), &options);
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
