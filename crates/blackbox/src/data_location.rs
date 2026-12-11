use std::error::Error;
use std::path::{Path, PathBuf};
use std::{fs, io};

use blackbox_core::{PawnioSetting, SETTINGS_FILE, Settings};
use blackbox_win::{Elevation, FileAccess};

/// The ring's file name in the data directory.
const RING_FILE: &str = "ring.bin";

/// The service's log file name in the data directory.
const LOG_FILE: &str = "blackbox.log";

/// The incident database's file name in the data directory.
const DATABASE_FILE: &str = "blackbox.db";

/// Where a command keeps or finds the ring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DataLocation {
    dir: PathBuf,
    access: FileAccess,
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
            return Ok(Self {
                dir,
                access: FileAccess::AsCreated,
            });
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
        Ok(Self {
            dir,
            access: FileAccess::Protected,
        })
    }

    /// The service's directory, `%ProgramData%\blackbox`, created writable by SYSTEM and
    /// administrators alone, or given that access again when it exists.
    pub(crate) fn for_service() -> Result<Self, Box<dyn Error>> {
        let dir = blackbox_win::program_data_dir()?;
        blackbox_win::prepare_protected_dir(&dir)?;
        Ok(Self {
            dir,
            access: FileAccess::Protected,
        })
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

    /// The incident database.
    pub(crate) fn database(&self) -> PathBuf {
        self.dir.join(DATABASE_FILE)
    }

    /// Whether the recorder may use the `PawnIO` driver, from `blackbox.conf` in the data
    /// directory, `on` when there is no such file; or why the file couldn't be read, which
    /// leaves `PawnIO` unused.
    pub(crate) fn pawnio_setting(&self) -> Result<PawnioSetting, String> {
        let path = self.dir.join(SETTINGS_FILE);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(PawnioSetting::On),
            Err(error) => return Err(format!("{} couldn't be read: {error}", path.display())),
        };
        Settings::parse(&text)
            .map(|settings| settings.pawnio)
            .map_err(|error| format!("{} is invalid: {error}", path.display()))
    }

    /// Who may change the ring and the log: in `%ProgramData%\blackbox` a file only SYSTEM or
    /// administrators could have changed is kept with the directory's access list and any other
    /// is replaced by a new one, and in a directory of the user's own they keep what they have.
    pub(crate) fn file_access(&self) -> FileAccess {
        self.access
    }
}
