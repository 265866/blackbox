use std::fs::{File, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, io, process, thread};

use anyhow::ensure;
use blackbox_win::Setup;

use super::policy;

/// The updater waits for other windows and the tray to release the installed binary.
/// Read-only sessions can still open when profile storage is unavailable.
pub(crate) fn session() -> io::Result<Option<File>> {
    if !policy::installed() {
        return Ok(None);
    }
    let dir = Setup::directory().ok();
    let lease = dir.as_ref().and_then(|dir| {
        fs::create_dir_all(dir).ok()?;
        Setup::marker(&dir.join(format!("session-{}", process::id()))).ok()
    });
    if dir.as_deref().is_some_and(closing) || Setup::running() {
        return Err(io::Error::other(
            "blackbox is updating. Reopen it after setup finishes",
        ));
    }
    Ok(lease)
}

fn closing(dir: &Path) -> bool {
    use std::io::Read as _;

    let mut owner = String::new();
    let Ok(file) = File::open(dir.join("installing")) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
        && file.take(16).read_to_string(&mut owner).is_ok()
        && owner.parse::<u32>().is_ok_and(|pid| pid != process::id())
}

/// The initiating process stays open to handle elevation or report a failure.
pub(crate) fn installing() -> bool {
    Setup::directory().is_ok_and(|dir| closing(&dir)) && policy::installed()
}

pub(super) fn close_other_sessions(dir: &Path) -> anyhow::Result<File> {
    use std::io::Write as _;

    let mut signal = Setup::marker(&dir.join("installing"))?;
    write!(signal, "{}", process::id())?;
    signal.lock_shared()?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while other_session(dir)? {
        ensure!(
            Instant::now() < deadline,
            "close other blackbox windows and try the update again"
        );
        thread::sleep(Duration::from_millis(100));
    }
    Ok(signal)
}

fn other_session(dir: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(dir)? {
        if entry?
            .file_name()
            .to_str()
            .and_then(|s| s.strip_prefix("session-"))
            .and_then(|s| s.parse::<u32>().ok())
            .is_some_and(|pid| pid != process::id())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::io::Write as _;

    use super::*;

    #[test]
    fn peers_close_but_the_owner_and_later_sessions_do_not() {
        let dir = env::temp_dir().join(format!("blackbox-peers-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        let owner = Setup::marker(&dir.join(format!("session-{}", process::id()))).unwrap();
        let signal = close_other_sessions(&dir).unwrap();
        assert!(!closing(&dir), "updater stays open until setup starts");
        drop(signal);
        let mut remote = Setup::marker(&dir.join("installing")).unwrap();
        write!(remote, "0").unwrap();
        assert!(!closing(&dir), "a file alone cannot close the console");
        remote.lock_shared().unwrap();
        assert!(closing(&dir), "a different window should close");
        drop(remote);
        assert!(!closing(&dir), "a crash leaves no stale marker");
        drop(owner);
        fs::remove_dir(dir).unwrap();
    }
}
