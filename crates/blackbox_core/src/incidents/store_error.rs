use rusqlite::ffi::SQLITE_READONLY_ROLLBACK;

/// Why the incident database couldn't do what was asked.
#[must_use]
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// `SQLite` failed.
    #[error("the incident database failed while {action}: {source}")]
    Sqlite {
        /// What the store was doing, such as `inserting events`.
        action: &'static str,
        /// `SQLite`'s error.
        source: rusqlite::Error,
    },
    /// The database has a schema this blackbox doesn't know, as one a newer blackbox wrote.
    #[error(
        "the incident database has schema version {found}, newer than the {supported} this \
         blackbox knows; use a newer blackbox"
    )]
    NewerSchema {
        /// The database's version.
        found: i64,
        /// The newest version this build knows.
        supported: i64,
    },
    /// A reader found the journal of a write the recorder didn't finish, which only a writer can
    /// roll back.
    #[error(
        "the recorder stopped mid-write; start it (or the service) to recover the incident \
         database"
    )]
    Interrupted,
    /// A reader found no database, or one the recorder hasn't created the schema in.
    #[error("there is no incident database at {path}; the service or `blackbox run` creates it")]
    Missing {
        /// Where it was looked for.
        path: String,
    },
    /// A stored value doesn't read as this version writes it.
    #[error("the incident database holds {what} this blackbox can't read: {value}")]
    Unreadable {
        /// What was being read, such as `an incident class`.
        what: &'static str,
        /// The value.
        value: String,
    },
    /// A reader opened a database the recorder hasn't brought to version 2 yet, which has no
    /// crash archive.
    #[error(
        "the incident database predates the crash archive; start the recorder (or the service) \
         with this version to add it"
    )]
    NoArchive,
}

impl StoreError {
    /// An error of `SQLite` while doing `action`.
    pub(crate) fn sqlite(action: &'static str) -> impl Fn(rusqlite::Error) -> Self {
        move |source| match source.sqlite_error() {
            Some(error) if error.extended_code.get() == SQLITE_READONLY_ROLLBACK => {
                Self::Interrupted
            }
            _ => Self::Sqlite { action, source },
        }
    }
}
