use std::path::Path;
use std::sync::Mutex;
use std::{fs, io};

use blackbox_win::{FileAccess, Found};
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

/// Sends log lines to `path`, appending, after moving a log past 10 MiB to `<path>.old`. A log
/// that can't be moved aside is appended to, with a warning in it.
///
/// # Errors
///
/// Returns an error when the log can't be opened, is a link or has a second name, or can't be
/// checked, given its access list or replaced as `access` asks.
pub(crate) fn to_file(path: &Path, access: FileAccess) -> io::Result<()> {
    let rotated = rotate(path);
    let opened = blackbox_win::open_log_file(path, access)?;
    tracing_subscriber::fmt()
        .with_max_level(Level::INFO)
        .with_target(false)
        .with_writer(Mutex::new(opened.file))
        .init();
    if let Err(error) = rotated {
        tracing::warn!(%error, "the log couldn't be moved aside; appending to it");
    }
    if opened.found == Found::Replaced {
        tracing::warn!(
            path = %path.display(),
            "the log was owned by someone other than SYSTEM, TrustedInstaller or the \
             Administrators group, so it was replaced by a new, empty one"
        );
    }
    Ok(())
}

/// Moves the log at `path` to `<path>.old` when it is past [`LOG_ROTATE_BYTES`].
fn rotate(path: &Path) -> io::Result<()> {
    if fs::metadata(path).is_ok_and(|metadata| metadata.len() > LOG_ROTATE_BYTES) {
        fs::rename(path, path.with_extension("log.old"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::{env, process};

    use super::LOG_ROTATE_BYTES;

    #[test]
    fn a_large_log_moves_aside_and_a_failed_move_leaves_it_in_place() {
        let dir = env::temp_dir().join(format!("blackbox-rotate-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("an old test directory should be removable");
        }
        fs::create_dir(&dir).expect("a test directory");
        let log = dir.join("blackbox.log");
        let old = dir.join("blackbox.log.old");

        File::create(&log)
            .and_then(|file| file.set_len(LOG_ROTATE_BYTES))
            .expect("a log at the limit");
        super::rotate(&log).expect("nothing to move");
        assert!(log.exists() && !old.exists(), "a log at the limit stays");

        File::create(&log)
            .and_then(|file| file.set_len(LOG_ROTATE_BYTES + 1))
            .expect("a log past the limit");
        super::rotate(&log).expect("moved");
        assert!(!log.exists() && old.is_file(), "moved to blackbox.log.old");

        fs::remove_file(&old).expect("removable");
        fs::create_dir(&old).expect("a directory in the way");
        fs::write(old.join("keep"), "x").expect("a file in it");
        File::create(&log)
            .and_then(|file| file.set_len(LOG_ROTATE_BYTES + 1))
            .expect("a log past the limit");
        assert!(super::rotate(&log).is_err(), "the move fails");
        assert!(log.is_file(), "the log stays to be appended to");
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }
}
