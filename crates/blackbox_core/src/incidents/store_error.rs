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
    /// The database was written by a newer blackbox, whose schema this one doesn't know.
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
    /// A reader found a database whose schema the recorder hasn't upgraded yet.
    #[error(
        "the incident database has schema version {found}, older than {supported}; start the \
         recorder once to upgrade it"
    )]
    OlderSchema {
        /// The database's version.
        found: i64,
        /// The version this build reads.
        supported: i64,
    },
    /// A reader found no database.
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
}

impl StoreError {
    /// An error of `SQLite` while doing `action`.
    pub(crate) fn sqlite(action: &'static str) -> impl Fn(rusqlite::Error) -> Self {
        move |source| Self::Sqlite { action, source }
    }
}
