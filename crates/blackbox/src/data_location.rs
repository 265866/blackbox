use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use blackbox_win::Elevation;

/// The ring's file name in the data directory.
const RING_FILE: &str = "ring.bin";

/// The service's log file name in the data directory.
const LOG_FILE: &str = "blackbox.log";

/// Where a command keeps or finds the ring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DataLocation {
    dir: PathBuf,
}

/// What a command does with the data directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DataUse {
    /// It records into the ring, so the directory must exist and be safe to write.
    Record,
    /// It only reads the ring.
    Read,
}

impl DataLocation {
    /// The directory `explicit` names, or `%ProgramData%\blackbox`, prepared for `data_use`.
    ///
    /// The service records into `%ProgramData%\blackbox` as SYSTEM, so recording there needs
    /// an elevated prompt, which creates it writable by administrators alone. A directory given
    /// with `--data-dir` or `BLACKBOX_DATA_DIR` belongs to the user and is used as it is.
    pub(crate) fn resolve(
        explicit: Option<PathBuf>,
        data_use: DataUse,
    ) -> Result<Self, Box<dyn Error>> {
        if let Some(dir) = explicit {
            if data_use == DataUse::Record {
                fs::create_dir_all(&dir)
                    .map_err(|error| format!("creating {} failed: {error}", dir.display()))?;
            }
            return Ok(Self { dir });
        }
        let dir = blackbox_win::program_data_dir()?;
        if data_use == DataUse::Record {
            if Elevation::current()? == Elevation::Limited {
                return Err(format!(
                    "recording into {} needs an elevated prompt, since the service records \
                     there. Run from an elevated prompt, or record somewhere of your own with \
                     --data-dir \"%LOCALAPPDATA%\\blackbox\" or the BLACKBOX_DATA_DIR variable",
                    dir.display()
                )
                .into());
            }
            blackbox_win::prepare_protected_dir(&dir)?;
        }
        Ok(Self { dir })
    }

    /// The service's directory, `%ProgramData%\blackbox`, created writable by SYSTEM and
    /// administrators alone.
    pub(crate) fn for_service() -> Result<Self, Box<dyn Error>> {
        let dir = blackbox_win::program_data_dir()?;
        blackbox_win::prepare_protected_dir(&dir)?;
        Ok(Self { dir })
    }

    /// The data directory.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// The ring file.
    pub(crate) fn ring(&self) -> PathBuf {
        self.dir.join(RING_FILE)
    }

    /// The service's log file.
    pub(crate) fn log(&self) -> PathBuf {
        self.dir.join(LOG_FILE)
    }
}
