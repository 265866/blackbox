use std::error::Error;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs, process, thread};

use blackbox_win::{Elevation, Setup};

use crate::data_location::DataLocation;

/// The executable's name in `%ProgramFiles%\blackbox`.
const EXECUTABLE: &str = "blackbox.exe";

/// `ERROR_SERVICE_EXISTS`: the service control manager already has a `blackbox` service.
const SERVICE_EXISTS: i32 = 1073;

/// How often, and how long apart, `uninstall` tries to delete the installed executable while
/// the stopped service's process exits.
const REMOVE_ATTEMPTS: u32 = 10;
const REMOVE_RETRY: Duration = Duration::from_millis(300);

/// `blackbox install`: copies this executable to `%ProgramFiles%\blackbox`, where only
/// administrators can change it, and registers that copy as the `blackbox` service and starts
/// it.
pub(crate) fn install() -> Result<(), Box<dyn Error>> {
    require_elevation("install")?;
    let location = DataLocation::for_service()?;
    let dir = blackbox_win::program_files_dir()?;
    blackbox_win::prepare_protected_dir(&dir)?;
    let installed = dir.join(EXECUTABLE);
    let current = env::current_exe()?;
    if !is_same_file(&current, &installed) {
        fs::copy(&current, &installed).map_err(|error| {
            format!(
                "copying {} to {} failed: {error}. If the service is installed, run `blackbox \
                 uninstall` first",
                current.display(),
                installed.display()
            )
        })?;
    }
    blackbox_win::register_event_source()?;
    blackbox_win::install_service(&installed)
        .map_err(|error| service_failure("registering the service", &error))?;
    writeln!(
        io::stdout().lock(),
        "Installed and started the {} service, running {}.\nIt records into {} and starts with \
         Windows. Check it with `blackbox status`.",
        blackbox_win::SERVICE_NAME,
        installed.display(),
        location.dir().display()
    )?;
    Ok(())
}

/// `blackbox uninstall`: stops and removes the service, its event source and the executable
/// `install` copied, keeping the ring and the log.
pub(crate) fn uninstall() -> Result<(), Box<dyn Error>> {
    require_elevation("uninstall")?;
    let had_service = blackbox_win::uninstall_service()
        .map_err(|error| service_failure("removing the service", &error))?;
    Setup::forget_recorder()?;
    blackbox_win::unregister_event_source()?;
    let dir = blackbox_win::program_files_dir()?;
    let removal = remove_installed(&dir)?;
    let data = blackbox_win::program_data_dir()?;
    let mut out = io::stdout().lock();
    if had_service {
        writeln!(
            out,
            "Stopped and removed the {} service.",
            blackbox_win::SERVICE_NAME
        )?;
    } else {
        writeln!(
            out,
            "The {} service wasn't installed.",
            blackbox_win::SERVICE_NAME
        )?;
    }
    match removal {
        Removal::Removed => writeln!(out, "Deleted {}.", dir.display())?,
        Removal::KeptDirectory => writeln!(
            out,
            "Deleted {}, and kept {} since it holds other files.",
            dir.join(EXECUTABLE).display(),
            dir.display()
        )?,
        Removal::AtRestart => writeln!(
            out,
            "{} is running this command, so it was renamed, and Windows deletes it when it next \
             starts, and {} too if nothing else is in it by then.",
            dir.join(EXECUTABLE).display(),
            dir.display()
        )?,
        Removal::Absent => {}
    }
    writeln!(
        out,
        "The ring, log and incident database stay in {}; delete that directory to remove them.",
        data.display()
    )?;
    Ok(())
}

/// What `uninstall` did with the installed executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Removal {
    /// It deleted the executable and its directory.
    Removed,
    /// It deleted the executable and kept the directory, which holds other files.
    KeptDirectory,
    /// The executable runs this command, so it was renamed and Windows deletes it when it next
    /// starts.
    AtRestart,
    /// Neither was there.
    Absent,
}

/// Deletes the installed executable in `dir`, then `dir` if nothing else is in it.
fn remove_installed(dir: &Path) -> Result<Removal, Box<dyn Error>> {
    let installed = dir.join(EXECUTABLE);
    if !dir.exists() {
        return Ok(Removal::Absent);
    }
    if installed.exists() {
        if is_same_file(&env::current_exe()?, &installed) {
            let aside = set_aside(&installed)?;
            blackbox_win::delete_at_reboot(&aside)?;
            blackbox_win::delete_at_reboot(dir)?;
            return Ok(Removal::AtRestart);
        }
        remove_with_retries(&installed)?;
    }
    if fs::read_dir(dir)?.next().is_some() {
        return Ok(Removal::KeptDirectory);
    }
    fs::remove_dir(dir).map_err(|error| format!("deleting {} failed: {error}", dir.display()))?;
    Ok(Removal::Removed)
}

/// Renames the running executable `installed` beside itself and returns the new name. Windows
/// renames a running executable but won't delete it; once renamed, an `install` before the
/// restart puts its copy at the old name, which the deletion at the restart doesn't touch, and
/// that copy keeps the directory from being deleted too.
fn set_aside(installed: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let aside = installed.with_file_name(format!("{EXECUTABLE}.{}.uninstalled", process::id()));
    fs::rename(installed, &aside)
        .map_err(|error| format!("renaming {} failed: {error}", installed.display()))?;
    Ok(aside)
}

/// Deletes `path`, trying again for a few seconds while the stopped service's process still
/// holds it.
fn remove_with_retries(path: &Path) -> Result<(), Box<dyn Error>> {
    let mut attempt = 1;
    loop {
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(error) if attempt < REMOVE_ATTEMPTS => {
                tracing::debug!(%error, attempt, "the executable is still in use");
                thread::sleep(REMOVE_RETRY);
                attempt += 1;
            }
            Err(error) => {
                return Err(format!("deleting {} failed: {error}", path.display()).into());
            }
        }
    }
}

/// What failed in a service control manager call, from the Windows error it holds: the
/// `windows-service` error's own text is only "IO error in winapi call". An existing service,
/// such as one whose program a restart deleted, gets the commands that replace it.
fn service_failure(action: &str, error: &(dyn Error + 'static)) -> String {
    let cause = error.source().unwrap_or(error);
    let exists = cause
        .downcast_ref::<io::Error>()
        .and_then(io::Error::raw_os_error)
        == Some(SERVICE_EXISTS);
    if exists {
        format!(
            "{action} failed: {cause}. From a separate copy of blackbox.exe, run `blackbox \
             uninstall`, then `blackbox install`"
        )
    } else {
        format!("{action} failed: {cause}")
    }
}

/// Whether `first` and `second` both exist and are the same file.
fn is_same_file(first: &Path, second: &Path) -> bool {
    match (fs::canonicalize(first), fs::canonicalize(second)) {
        (Ok(first), Ok(second)) => first == second,
        _ => false,
    }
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::{env, fs, process};

    use std::error::Error;
    use std::fmt::{self, Display, Formatter};
    use std::io;

    use super::{EXECUTABLE, Removal};

    /// A wrapper whose text says nothing, as the `windows-service` crate's errors do, holding the
    /// Windows error as its source.
    #[must_use]
    #[derive(Debug)]
    struct Opaque(io::Error);

    impl Display for Opaque {
        fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
            f.write_str("IO error in winapi call")
        }
    }

    impl Error for Opaque {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn a_service_failure_names_the_windows_error() {
        let exists = super::service_failure(
            "registering the service",
            &Opaque(io::Error::from_raw_os_error(super::SERVICE_EXISTS)),
        );
        assert!(
            exists.starts_with("registering the service failed: ")
                && exists.contains("(os error 1073)")
                && exists.contains("separate copy")
                && exists.ends_with("run `blackbox uninstall`, then `blackbox install`"),
            "{exists}"
        );
        let denied = super::service_failure(
            "removing the service",
            &Opaque(io::Error::from_raw_os_error(5)),
        );
        assert!(
            denied.contains("(os error 5)") && !denied.contains("uninstall"),
            "{denied}"
        );
        let plain = super::service_failure("registering the service", &io::Error::other("why"));
        assert_eq!(
            plain, "registering the service failed: why",
            "an error with no source"
        );
    }

    fn scratch(test: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("blackbox-setup-{test}-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("an old test directory should be removable");
        }
        fs::create_dir(&dir).expect("a test directory");
        dir
    }

    #[test]
    fn the_same_file_is_recognized_by_any_path() {
        let dir = scratch("same");
        let file = dir.join("one.exe");
        fs::write(&file, "x").expect("a file");
        let other = dir.join("two.exe");
        fs::write(&other, "x").expect("another file");
        assert!(
            super::is_same_file(&file, &dir.join(".").join("one.exe")),
            "two paths to one file"
        );
        assert!(!super::is_same_file(&file, &other), "two files");
        assert!(
            !super::is_same_file(&file, &dir.join("missing.exe")),
            "a missing file"
        );
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    #[test]
    fn uninstall_removes_the_copy_and_its_directory_but_nothing_else() {
        let parent = scratch("remove");
        let dir = parent.join("blackbox");
        assert_eq!(
            super::remove_installed(&dir).expect("nothing to remove"),
            Removal::Absent,
            "no directory"
        );

        fs::create_dir(&dir).expect("an install directory");
        fs::write(dir.join(EXECUTABLE), "x").expect("an installed copy");
        assert_eq!(
            super::remove_installed(&dir).expect("removable"),
            Removal::Removed,
            "the copy and its directory"
        );
        assert!(!dir.exists(), "the directory is gone");

        fs::create_dir(&dir).expect("an install directory");
        fs::write(dir.join(EXECUTABLE), "x").expect("an installed copy");
        fs::write(dir.join("notes.txt"), "keep me").expect("someone else's file");
        assert_eq!(
            super::remove_installed(&dir).expect("removable"),
            Removal::KeptDirectory,
            "another file keeps the directory"
        );
        assert!(
            dir.join("notes.txt").is_file() && !dir.join(EXECUTABLE).exists(),
            "only the copy is deleted"
        );
        fs::remove_dir_all(&parent).expect("the test directory should be removable");
    }

    #[test]
    fn a_running_copy_set_aside_frees_its_name_for_a_new_install() {
        let dir = scratch("aside");
        let installed = dir.join(EXECUTABLE);
        let system = env::var_os("SystemRoot").expect("SystemRoot is set");
        fs::copy(PathBuf::from(system).join(r"System32\sort.exe"), &installed)
            .expect("a program to run as the installed copy");
        let mut running = Command::new(&installed)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("the copy runs");
        assert!(
            fs::remove_file(&installed).is_err(),
            "Windows won't delete a running executable"
        );
        let aside = super::set_aside(&installed).expect("a running copy renames");
        assert!(
            aside.is_file(),
            "the old copy is beside it: {}",
            aside.display()
        );
        assert_eq!(aside.parent(), Some(dir.as_path()), "in the same directory");
        assert!(!installed.exists(), "its name is free");
        fs::write(&installed, "new").expect("a new install takes the name");
        assert!(
            running.try_wait().expect("the copy's status").is_none(),
            "sort waits for input through the rename and replacement"
        );
        assert!(running.wait().expect("wait closes sort's stdin").success());
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }
}
