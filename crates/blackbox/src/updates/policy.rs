use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::fs::File;
use std::path::Path;
use std::{env, fs, io, process};

use blackbox_win::Setup;

/// The startup action for this Windows account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Policy {
    Off,
    Notify,
    Auto,
}

impl Display for Policy {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Off => "off",
            Self::Notify => "notify",
            Self::Auto => "auto",
        })
    }
}

/// A service copy lives one directory above the installed CLI. Neither that copy nor a
/// portable build can update itself by running setup.
pub(super) fn installed() -> bool {
    let (Ok(exe), Ok(root)) = (env::current_exe(), blackbox_win::program_files_dir()) else {
        return false;
    };
    let bin = root.join("bin");
    exe.canonicalize().is_ok_and(|actual| {
        bin.join("blackbox.exe")
            .canonicalize()
            .is_ok_and(|expected| expected == actual)
            && bin.join("unins000.exe").is_file()
    })
}

pub(crate) fn policy() -> Result<Policy, Box<dyn Error>> {
    read(&Setup::directory()?, installed())
}

fn read(dir: &Path, installed: bool) -> Result<Policy, Box<dyn Error>> {
    use std::io::Read as _;

    let path = dir.join("policy");
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(if installed {
                Policy::Notify
            } else {
                Policy::Off
            });
        }
        Err(error) => return Err(error.into()),
    };
    let mut text = String::new();
    file.take(33).read_to_string(&mut text)?;
    if text.len() > 32 {
        return Err(format!("update policy at {} is too long", path.display()).into());
    }
    match text.trim() {
        "off" => Ok(Policy::Off),
        "auto" if installed => Ok(Policy::Auto),
        "notify" | "auto" => Ok(Policy::Notify),
        _ => Err(format!(
            "invalid update policy at {}. Use blackbox update policy off, notify or auto",
            path.display()
        )
        .into()),
    }
}

pub(crate) fn set_policy(mode: Policy) -> Result<(), Box<dyn Error>> {
    if mode == Policy::Auto && !installed() {
        return Err("automatic installation requires the setup version of blackbox. Use notify for a portable copy".into());
    }
    let dir = Setup::directory()?;
    fs::create_dir_all(&dir)?;
    save(&dir, "policy", &mode.to_string())?;
    Ok(())
}

/// Publish the complete value with one rename so a second process never reads a partial setting.
pub(super) fn save(dir: &Path, name: &str, value: &str) -> io::Result<()> {
    use std::io::Write as _;

    let draft = dir.join(format!("{name}-{}.tmp", process::id()));
    let mut file = File::create_new(&draft)?;
    let result = file.write_all(value.as_bytes());
    drop(file);
    if let Err(error) = result.and_then(|()| fs::rename(&draft, dir.join(name))) {
        fs::remove_file(draft)?;
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_opt_in_on_the_installed_copy_allows_setup() {
        let dir = env::temp_dir().join(format!("blackbox-policy-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        let setup = true;
        let portable = false;
        assert_eq!(read(&dir, setup).unwrap(), Policy::Notify);
        assert_eq!(read(&dir, portable).unwrap(), Policy::Off);
        for mode in [Policy::Off, Policy::Notify, Policy::Auto] {
            save(&dir, "policy", &mode.to_string()).unwrap();
            assert_eq!(read(&dir, setup).unwrap(), mode);
        }
        assert_eq!(read(&dir, portable).unwrap(), Policy::Notify);
        save(&dir, "policy", "unexpected").unwrap();
        assert!(read(&dir, setup).is_err(), "invalid modes fail closed");
        save(&dir, "policy", &format!("{:<32}unexpected", "auto")).unwrap();
        assert!(
            read(&dir, setup).is_err(),
            "do not accept a truncated policy"
        );
        fs::remove_file(dir.join("policy")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
