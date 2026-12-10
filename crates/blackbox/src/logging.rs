use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::Mutex;

use tracing::Level;

/// The size past which the service's log is moved aside when the service starts.
const LOG_ROTATE_BYTES: u64 = 10 * 1024 * 1024;

/// Sends log lines to the console's standard error.
pub(crate) fn to_stderr() {
    tracing_subscriber::fmt()
        .with_max_level(Level::INFO)
        .with_target(false)
        .with_writer(io::stderr)
        .init();
}

/// Sends log lines to `path`, appending, after moving a log past 10 MiB to `<path>.old`.
pub(crate) fn to_file(path: &Path) -> io::Result<()> {
    if fs::metadata(path).is_ok_and(|metadata| metadata.len() > LOG_ROTATE_BYTES) {
        fs::rename(path, path.with_extension("log.old"))?;
    }
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    tracing_subscriber::fmt()
        .with_max_level(Level::INFO)
        .with_target(false)
        .with_writer(Mutex::new(file))
        .init();
    Ok(())
}
