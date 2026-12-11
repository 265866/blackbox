use std::error::Error;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use blackbox_core::SystemClock;
use blackbox_core::incidents::{IncidentList, IncidentReport, Store, StoreAccess};
use blackbox_win::LocalZone;

use crate::data_location::{DataLocation, DataUse};
use crate::reading;

/// `blackbox incidents`: the incidents of the last `since`, or all of them, oldest first.
pub(crate) fn incidents(
    data_dir: Option<PathBuf>,
    since: Option<Duration>,
) -> Result<(), Box<dyn Error>> {
    use blackbox_core::Clock as _;

    let store = open(data_dir)?;
    let from = since.map(|since| SystemClock::start().utc().minus(since));
    let incidents = store.incidents(from)?;
    let mut out = io::stdout().lock();
    if incidents.is_empty() {
        writeln!(
            out,
            "No incidents{}.",
            since.map_or_else(String::new, |since| format!(
                " in the last {} days",
                since.as_secs() / 86_400
            ))
        )?;
        return Ok(());
    }
    let zone = LocalZone::current();
    let list = IncidentList {
        incidents: &incidents,
        zone: reading::local_zone(zone.as_ref()),
    };
    write!(out, "{list}")?;
    Ok(())
}

/// `blackbox show`: the incident `id` in full.
pub(crate) fn show(data_dir: Option<PathBuf>, id: i64) -> Result<(), Box<dyn Error>> {
    let store = open(data_dir)?;
    let detail = store
        .detail(id)?
        .ok_or_else(|| format!("there is no incident #{id}; `blackbox incidents` lists them"))?;
    let zone = LocalZone::current();
    let report = IncidentReport {
        detail: &detail,
        zone: reading::local_zone(zone.as_ref()),
    };
    write!(io::stdout().lock(), "{report}")?;
    Ok(())
}

/// The incident database, opened to read without changing it.
fn open(data_dir: Option<PathBuf>) -> Result<Store, Box<dyn Error>> {
    let location = DataLocation::resolve(data_dir, DataUse::Read)?;
    Ok(Store::open(&location.database(), StoreAccess::Read)?)
}
