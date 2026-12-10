use std::env;
use std::error::Error;
use std::io::{self, Write as _};

use blackbox_win::Elevation;

use crate::data_location::DataLocation;

/// `blackbox install`: registers this executable as the `blackbox` service and starts it.
pub(crate) fn install() -> Result<(), Box<dyn Error>> {
    require_elevation("install")?;
    let location = DataLocation::for_service()?;
    let executable = env::current_exe()?;
    blackbox_win::install_service(&executable)?;
    writeln!(
        io::stdout().lock(),
        "Installed and started the {} service, running {}.\nIt records into {} and starts with \
         Windows. Check it with `blackbox status`.",
        blackbox_win::SERVICE_NAME,
        executable.display(),
        location.dir().display()
    )?;
    Ok(())
}

/// `blackbox uninstall`: stops and removes the service, keeping the ring.
pub(crate) fn uninstall() -> Result<(), Box<dyn Error>> {
    require_elevation("uninstall")?;
    blackbox_win::uninstall_service()?;
    let dir = blackbox_win::program_data_dir()?;
    writeln!(
        io::stdout().lock(),
        "Stopped and removed the {} service. Its ring and log stay in {}; delete that \
         directory to remove them.",
        blackbox_win::SERVICE_NAME,
        dir.display()
    )?;
    Ok(())
}

/// Fails with a clear message when this process isn't elevated.
fn require_elevation(command: &str) -> Result<(), Box<dyn Error>> {
    if Elevation::current()? == Elevation::Limited {
        return Err(format!(
            "`blackbox {command}` changes the Windows services, which needs an elevated \
             prompt. Open Terminal with \"Run as administrator\" and run it again"
        )
        .into());
    }
    Ok(())
}
