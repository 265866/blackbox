use std::fs;
use std::io::{self, Read};
use std::path::{self, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

use crate::{data_dir, registry};

/// Where Windows records each installed packaged app, with its folder as `Path`.
const PACKAGES_KEY: &str = r"SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\PackageRepository\Packages";

/// The start and end of the x64 `WinDbg` package's full name, with its version between.
const WINDBG_PREFIX: &str = "Microsoft.WinDbg_";
const WINDBG_SUFFIX: &str = "_x64__8wekyb3d8bbwe";

/// Microsoft's public symbol server.
const SYMBOL_SERVER: &str = "https://msdl.microsoft.com/download/symbols";

/// How often a running analysis is checked for its end, the timeout and a stop.
const POLL: Duration = Duration::from_millis(250);

/// The console debugger, `cdb.exe`, of the `WinDbg` app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Debugger {
    path: PathBuf,
}

/// Why an analysis gave no output to read.
#[must_use]
#[derive(Debug, thiserror::Error)]
pub enum DebuggerError {
    /// The debugger couldn't be started or waited for.
    #[error("running {path} failed: {source}")]
    Run {
        /// The debugger.
        path: String,
        /// The error.
        source: io::Error,
    },
    /// It ran past the time it was given, and was stopped.
    #[error("the debugger was still running after {seconds} s and was stopped")]
    TimedOut {
        /// The time it was given, in seconds.
        seconds: u64,
    },
    /// The recorder stopped while it ran, so it was stopped too.
    #[error("the recorder stopped while the debugger ran")]
    Stopped,
}

impl Debugger {
    /// The `cdb.exe` of the newest x64 `WinDbg` app, which the Store and `winget` install.
    /// Nothing is installed or downloaded.
    #[must_use]
    pub fn find() -> Option<Self> {
        windbg().map(|path| Self { path })
    }

    /// Where it is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs `cdb -z <dump> -y srv*<symbols>*<Microsoft's server> -c "!analyze -v; lmv; q"` in a
    /// child process at below-normal priority with no window, and returns what it printed. The
    /// child runs in `symbols`, so it reads no `ntsd.ini` or other file from blackbox's current
    /// directory, and is killed when it runs past `timeout` or `stop` says so.
    ///
    /// # Errors
    ///
    /// Returns an error when the debugger can't be started, times out or is stopped.
    pub fn analyze(
        &self,
        dump: &Path,
        symbols: &Path,
        timeout: Duration,
        stop: &dyn Fn() -> bool,
    ) -> Result<String, DebuggerError> {
        use std::os::windows::process::CommandExt as _;

        let run_error = |source| DebuggerError::Run {
            path: self.path.display().to_string(),
            source,
        };
        let dump = path::absolute(dump).map_err(run_error)?;
        let symbols = path::absolute(symbols).map_err(run_error)?;
        let mut child = Command::new(&self.path)
            .current_dir(&symbols)
            .arg("-z")
            .arg(&dump)
            .arg("-y")
            .arg(format!("srv*{}*{SYMBOL_SERVER}", symbols.display()))
            .arg("-c")
            .arg("!analyze -v; lmv; q")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW)
            .spawn()
            .map_err(run_error)?;
        let reader = child.stdout.take().map(read_all);
        let ended = wait(&mut child, timeout, stop);
        let output = reader
            .and_then(|reader| reader.join().ok())
            .unwrap_or_default();
        match ended {
            Wait::Exited => Ok(String::from_utf8_lossy(&output).into_owned()),
            Wait::Failed(error) => Err(run_error(error)),
            Wait::TimedOut => Err(DebuggerError::TimedOut {
                seconds: timeout.as_secs(),
            }),
            Wait::Stopped => Err(DebuggerError::Stopped),
        }
    }
}

/// How waiting for the debugger ended.
#[derive(Debug)]
enum Wait {
    Exited,
    Failed(io::Error),
    TimedOut,
    Stopped,
}

/// Waits for `child` to exit, killing it at `timeout` or when `stop` says so.
fn wait(child: &mut Child, timeout: Duration, stop: &dyn Fn() -> bool) -> Wait {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Wait::Exited,
            Ok(None) => {}
            Err(error) => {
                kill(child);
                return Wait::Failed(error);
            }
        }
        if stop() {
            kill(child);
            return Wait::Stopped;
        }
        if Instant::now() >= deadline {
            kill(child);
            return Wait::TimedOut;
        }
        thread::sleep(POLL);
    }
}

fn kill(child: &mut Child) {
    if let Err(error) = child.kill() {
        tracing::warn!(%error, "the debugger couldn't be stopped");
    }
    if let Err(error) = child.wait() {
        tracing::warn!(%error, "the stopped debugger couldn't be waited for");
    }
}

/// Reads everything `stream` gives on a thread of its own, so a full pipe never stops the
/// debugger.
fn read_all(mut stream: impl Read + Send + 'static) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut output = Vec::new();
        if let Err(error) = stream.read_to_end(&mut output) {
            tracing::warn!(%error, "the debugger's output was cut short");
        }
        output
    })
}

/// The `cdb.exe` of the newest x64 `WinDbg` package Windows records.
fn windbg() -> Option<PathBuf> {
    let mut packages: Vec<(Vec<u32>, String)> = registry::subkeys(PACKAGES_KEY)
        .into_iter()
        .filter_map(|name| {
            let version = name
                .strip_prefix(WINDBG_PREFIX)?
                .strip_suffix(WINDBG_SUFFIX)?
                .split('.')
                .map(str::parse)
                .collect::<Result<Vec<u32>, _>>()
                .ok()?;
            Some((version, name))
        })
        .collect();
    packages.sort();
    packages.into_iter().rev().find_map(|(_, name)| {
        let folder = registry::string(&format!(r"{PACKAGES_KEY}\{name}"), "Path")?;
        in_windbg_install(&Path::new(&folder).join("amd64").join("cdb.exe"))
    })
}

/// Where `cdb` really is, every link followed, when that is inside a `WinDbg` package folder
/// under `%ProgramFiles%\WindowsApps`. The service runs it as SYSTEM, and with Developer Mode on
/// a user can register a package of their own under `WinDbg`'s name, at a folder or link they
/// control. Only `TrustedInstaller` can change anything under `WindowsApps`, and the resolved
/// path is what runs, so a link can't be repointed later. Users can't open `WindowsApps` itself,
/// so it is compared as the known folder gives it, not resolved.
fn in_windbg_install(cdb: &Path) -> Option<PathBuf> {
    let real = fs::canonicalize(cdb).ok().filter(|real| real.is_file())?;
    let real = PathBuf::from(real.to_str()?.strip_prefix(r"\\?\")?);
    let package = real
        .strip_prefix(data_dir::windows_apps_dir()?)
        .ok()?
        .components()
        .next()?;
    let package = package.as_os_str().to_str()?;
    (package.starts_with(WINDBG_PREFIX) && package.ends_with(WINDBG_SUFFIX)).then_some(real)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::{env, fs, process};

    #[test]
    fn a_debugger_outside_the_windbg_app_is_not_run() {
        let folder = env::temp_dir().join(format!("blackbox-planted-cdb-{}", process::id()));
        fs::create_dir_all(&folder).expect("the folder is created");
        let cdb = folder.join("cdb.exe");
        fs::write(&cdb, b"not a debugger").expect("the file is written");
        let found = super::in_windbg_install(&cdb);
        fs::remove_dir_all(&folder).expect("the folder is removed");
        assert_eq!(found, None, "a cdb.exe outside WindowsApps is refused");
        assert_eq!(
            super::in_windbg_install(Path::new(r"C:\no such folder\cdb.exe")),
            None,
            "a missing cdb.exe is refused"
        );
    }
}
