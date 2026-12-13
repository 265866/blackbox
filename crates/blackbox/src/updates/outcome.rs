use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io, process};

use anyhow::{bail, ensure};
use blackbox_core::doctor::ServiceState;
use blackbox_win::{Elevation, Setup};
use semver::Version;
use sigstore_verify::crypto::hash;

use super::policy::{self, Policy};
use super::{release, session};

/// Callers must leave the console and release the running executable after setup starts.
#[derive(Debug)]
pub(crate) enum Outcome {
    Message(String),
    Installing(String),
}

impl Display for Outcome {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(text) | Self::Installing(text) => f.write_str(text),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    Notify,
    Auto,
    Install,
}

pub(crate) fn startup() -> Result<Outcome, Box<dyn Error>> {
    let request = match policy::policy()? {
        Policy::Off => return Ok(Outcome::Message(String::new())),
        Policy::Notify => Request::Notify,
        Policy::Auto => Request::Auto,
    };
    Ok(run(request)?)
}

/// Updates never interrupt an existing session for setup.
pub(crate) fn periodic() -> Result<Outcome, Box<dyn Error>> {
    match policy::policy()? {
        Policy::Off => Ok(Outcome::Message(String::new())),
        Policy::Notify | Policy::Auto => Ok(run(Request::Notify)?),
    }
}

pub(crate) fn check() -> Result<Outcome, Box<dyn Error>> {
    Ok(message(
        &release::latest()?,
        &current(),
        policy::installed(),
    ))
}

pub(crate) fn install() -> Result<Outcome, Box<dyn Error>> {
    if !policy::installed() {
        return Err("this is a portable copy. Download the new ZIP or install blackbox from https://github.com/265866/blackbox/releases/latest".into());
    }
    Ok(run(Request::Install)?)
}

fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo checked the package version")
}

fn message(version: &Version, running: &Version, installed: bool) -> Outcome {
    if version <= running {
        return Outcome::Message(format!("blackbox {running} is up to date."));
    }
    let action = if installed {
        "Run blackbox update install."
    } else {
        "Download the ZIP at https://github.com/265866/blackbox/releases/latest"
    };
    Outcome::Message(format!("blackbox {version} available. {action}"))
}

fn run(request: Request) -> anyhow::Result<Outcome> {
    let dir = Setup::directory()?;
    fs::create_dir_all(&dir)?;
    let _guard = match Setup::marker(&dir.join("checking")) {
        Ok(guard) => guard,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if request == Request::Install {
                bail!("an update check is already running. Try again when it finishes");
            }
            return Ok(Outcome::Message(String::new()));
        }
        Err(error) => return Err(error.into()),
    };
    let running = current();
    let stage = staging(&dir)?;
    if policy::installed() && stage.is_dir() {
        if stage != dir {
            blackbox_win::prepare_private_dir(&stage)?;
        }
        clean(&stage, &running)?;
    }
    let version = match request {
        Request::Notify => notify_version(&dir)?,
        Request::Auto | Request::Install => release::latest()?,
    };
    if version <= running {
        return Ok(if request == Request::Install {
            message(&version, &running, policy::installed())
        } else {
            Outcome::Message(String::new())
        });
    }
    if request == Request::Notify {
        if policy::policy().map_err(|e| anyhow::anyhow!("{e}"))? == Policy::Off {
            return Ok(Outcome::Message(String::new()));
        }
        return Ok(message(&version, &running, policy::installed()));
    }
    if cancelled(request)? {
        return Ok(Outcome::Message(String::new()));
    }
    if stage != dir {
        blackbox_win::prepare_private_dir(&stage)?;
    }
    let path = stage.join(format!("blackbox-staged-{version}-{}.exe", process::id()));
    let mut file = File::create_new(&path)?;
    let fetched = release::download(&version, &mut file);
    drop(file);
    let result = fetched.and_then(|bundle| handoff(&dir, &path, &version, &bundle, request));
    if !matches!(result, Ok(Outcome::Installing(_))) {
        fs::remove_file(&path)?;
    }
    result
}

/// A cached tag can only inform a notification. Both installation paths ask GitHub directly.
fn notify_version(dir: &Path) -> anyhow::Result<Version> {
    use std::io::Read as _;

    if let Ok(file) = File::open(dir.join("latest"))
        && file
            .metadata()?
            .modified()?
            .elapsed()
            .is_ok_and(|age| age < Duration::from_hours(24))
    {
        let mut tag = String::new();
        if file.take(128).read_to_string(&mut tag).is_ok()
            && let Ok(version) = Version::parse(&tag)
            && version.pre.is_empty()
            && version.build.is_empty()
        {
            return Ok(version);
        }
    }
    let latest = release::latest()?;
    policy::save(dir, "latest", &latest.to_string())?;
    Ok(latest)
}

/// Never launch setup from a user-writable folder in an already elevated process.
fn staging(dir: &Path) -> anyhow::Result<PathBuf> {
    if Elevation::current()? == Elevation::Elevated {
        let protected = blackbox_win::program_files_dir()?.join("updates");
        Ok(protected)
    } else {
        Ok(dir.to_owned())
    }
}

/// A new setup may still be extracting from the file after the old program exits.
/// Clear only our versioned staging names on the next launch or after a day.
fn clean(dir: &Path, running: &Version) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some((tag, pid)) = name
            .to_str()
            .and_then(|s| s.strip_prefix("blackbox-staged-"))
            .and_then(|s| s.strip_suffix(".exe"))
            .and_then(|s| s.rsplit_once('-'))
        else {
            continue;
        };
        let Ok(version) = Version::parse(tag) else {
            continue;
        };
        if !version.pre.is_empty()
            || !version.build.is_empty()
            || pid.parse::<u32>().is_err()
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        if (version <= *running
            || entry
                .metadata()?
                .modified()?
                .elapsed()
                .is_ok_and(|age| age >= Duration::from_hours(24)))
            && let Err(error) = fs::remove_file(entry.path())
        {
            tracing::warn!(%error, "could not remove a staged installer");
        }
    }
    Ok(())
}

fn cancelled(request: Request) -> anyhow::Result<bool> {
    Ok(request == Request::Auto
        && policy::policy().map_err(|e| anyhow::anyhow!("{e}"))? != Policy::Auto)
}

fn handoff(
    dir: &Path,
    path: &Path,
    version: &Version,
    bundle: &str,
    request: Request,
) -> anyhow::Result<Outcome> {
    use anyhow::Context as _;

    let setup = Setup::open(path)?;
    let digest = hash::sha256_reader(setup.file())?;
    release::verify(version, bundle, &digest).context("refusing an unverified installer")?;
    ensure!(
        policy::installed(),
        "the installation changed while downloading"
    );
    let arguments = arguments(
        blackbox_win::registry_dword(r"Software\265866\blackbox\Installer", "Recorder"),
        &blackbox_win::service_state(),
    )?;
    if cancelled(request)? {
        return Ok(Outcome::Message(String::new()));
    }
    let _signal = session::close_other_sessions(dir)?;
    if cancelled(request)? {
        return Ok(Outcome::Message(String::new()));
    }
    setup.launch(&arguments, &blackbox_win::program_files_dir()?)?;
    Ok(Outcome::Installing(format!(
        "Verified blackbox {version} and started setup. Reopen blackbox when it finishes."
    )))
}

fn arguments(owned: Option<u32>, service: &ServiceState) -> anyhow::Result<String> {
    let recorder = match (owned, service) {
        (_, ServiceState::Unknown(reason)) => bail!("could not check the recorder: {reason}"),
        (_, ServiceState::NotInstalled) => "!recorder",
        (Some(1), ServiceState::Running | ServiceState::Other(_)) => "recorder",
        _ => bail!(
            "the recorder was installed manually. Run the new setup yourself to choose how to update it"
        ),
    };
    Ok(format!(
        "/SILENT /SP- /NORESTART /NOCLOSEAPPLICATIONS /MERGETASKS={recorder}"
    ))
}

#[cfg(test)]
mod tests {
    use std::env;

    use super::*;

    #[test]
    fn cleanup_preserves_unrelated_files_and_newer_downloads() {
        let dir = env::temp_dir().join(format!("blackbox-staging-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        let keep = [
            "blackbox-0.3.0-x64-setup.exe",
            "blackbox-staged-0.3.0-x64.exe",
            "blackbox-staged-0.4.0-42.exe",
            "policy",
        ];
        for name in keep {
            File::create_new(dir.join(name)).unwrap();
        }
        let old = dir.join("blackbox-staged-0.3.0-42.exe");
        File::create_new(&old).unwrap();
        clean(&dir, &Version::new(0, 3, 0)).unwrap();
        assert!(!old.exists(), "already installed");
        for name in keep {
            fs::remove_file(dir.join(name)).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn setup_preserves_the_recorder_choice_and_refuses_to_take_over_manual_services() {
        assert!(
            arguments(Some(1), &ServiceState::Running)
                .unwrap()
                .ends_with("=recorder"),
            "keep the managed service"
        );
        assert!(
            arguments(None, &ServiceState::NotInstalled)
                .unwrap()
                .ends_with("=!recorder"),
            "keep CLI-only setup"
        );
        assert!(
            arguments(Some(1), &ServiceState::NotInstalled)
                .unwrap()
                .ends_with("=!recorder"),
            "respect a later uninstall"
        );
        assert!(
            arguments(None, &ServiceState::Running).is_err(),
            "manual service"
        );
        assert!(
            arguments(None, &ServiceState::Unknown("access".into())).is_err(),
            "unknown state"
        );
    }

    #[test]
    fn only_newer_releases_offer_installation() {
        let version = Version::new(0, 4, 1);
        let installed = true;
        for remote in [Version::new(0, 3, 5), version.clone()] {
            assert!(
                message(&remote, &version, installed)
                    .to_string()
                    .contains("up to date"),
                "{remote}"
            );
        }
        let newer = Version::new(0, 5, 0);
        assert!(
            message(&newer, &version, installed)
                .to_string()
                .contains("update install"),
            "setup copy"
        );
        assert!(
            message(&newer, &version, !installed)
                .to_string()
                .contains("ZIP"),
            "portable copy"
        );
    }
}
