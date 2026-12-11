/// The registry key of the page file settings, under `HKEY_LOCAL_MACHINE`.
pub const MEMORY_MANAGEMENT_KEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management";

/// A page file Windows uses now, from `ExistingPageFiles`, with the size it has and the setting
/// in `PagingFiles` that sizes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagingFile {
    /// Its path, such as `C:\pagefile.sys`.
    pub path: String,
    /// Its size now in bytes, when the file's size can be read.
    pub size: Option<u64>,
    /// How its size is set.
    pub sizing: PagingFileSizing,
}

/// How a page file's size is set in `PagingFiles`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagingFileSizing {
    /// Windows sizes it, growing it for the crash dump setting when the disk has room: an
    /// entry of `?:\pagefile.sys`, or a drive's entry with no sizes or sizes of 0.
    SystemManaged,
    /// A fixed initial and largest size, in MiB.
    Custom {
        /// The size it starts at.
        initial_mib: u64,
        /// The size it may grow to.
        max_mib: u64,
    },
    /// No entry in `PagingFiles` names its drive.
    Unknown,
}

impl PagingFile {
    /// The page files in `existing`, the entries of `ExistingPageFiles` such as
    /// `\??\C:\pagefile.sys`, each with its size from `size_of` and its sizing from `settings`,
    /// the entries of `PagingFiles` such as `C:\pagefile.sys 0 0`.
    pub fn from_registry(
        existing: &[String],
        settings: &[String],
        size_of: impl Fn(&str) -> Option<u64>,
    ) -> Vec<Self> {
        existing
            .iter()
            .map(|entry| {
                let path = entry.trim().trim_start_matches(r"\??\").to_owned();
                Self {
                    size: size_of(&path),
                    sizing: sizing_for(&path, settings),
                    path,
                }
            })
            .collect()
    }

    /// The drive it is on, such as `C:`, upper case.
    #[must_use]
    pub fn drive(&self) -> String {
        drive_of(&self.path)
    }
}

/// The drive at the start of `path`, such as `C:`, upper case, or empty when it starts with no
/// drive.
#[must_use]
pub fn drive_of(path: &str) -> String {
    let mut chars = path.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic() || letter == '?' => {
            format!("{}:", letter.to_ascii_uppercase())
        }
        _ => String::new(),
    }
}

/// The sizing the entry of `settings` for the drive of `path` gives, or the `?:` entry's.
fn sizing_for(path: &str, settings: &[String]) -> PagingFileSizing {
    let drive = drive_of(path);
    let mut wildcard = None;
    for entry in settings {
        let mut parts = entry.split_whitespace();
        let Some(file) = parts.next() else {
            continue;
        };
        let entry_drive = drive_of(file);
        let sizes: Vec<u64> = parts.filter_map(|part| part.parse().ok()).collect();
        let sizing = match sizes.as_slice() {
            [] | [0, 0] | [0] => PagingFileSizing::SystemManaged,
            [initial, max] => PagingFileSizing::Custom {
                initial_mib: *initial,
                max_mib: *max,
            },
            [initial, ..] => PagingFileSizing::Custom {
                initial_mib: *initial,
                max_mib: *initial,
            },
        };
        if entry_drive == drive {
            return sizing;
        }
        if entry_drive == "?:" {
            wildcard = Some(sizing);
        }
    }
    wildcard.unwrap_or(PagingFileSizing::Unknown)
}

#[cfg(test)]
mod tests {
    use super::{PagingFile, PagingFileSizing};

    fn files(existing: &[&str], settings: &[&str]) -> Vec<PagingFile> {
        let existing: Vec<String> = existing.iter().map(|&entry| entry.to_owned()).collect();
        let settings: Vec<String> = settings.iter().map(|&entry| entry.to_owned()).collect();
        PagingFile::from_registry(&existing, &settings, |_| Some(10 << 30))
    }

    #[test]
    fn an_automatic_entry_is_system_managed_for_every_drive() {
        let found = files(&[r"\??\C:\pagefile.sys"], &[r"?:\pagefile.sys"]);
        assert_eq!(found[0].path, r"C:\pagefile.sys", "the NT prefix goes");
        assert_eq!(found[0].drive(), "C:", "the drive");
        assert_eq!(
            found[0].sizing,
            PagingFileSizing::SystemManaged,
            "the ?: entry"
        );
    }

    #[test]
    fn a_drive_entry_with_sizes_is_custom() {
        let found = files(
            &[r"\??\D:\pagefile.sys", r"\??\C:\pagefile.sys"],
            &[r"C:\pagefile.sys 0 0", r"D:\pagefile.sys 4096 8192"],
        );
        assert_eq!(
            found[0].sizing,
            PagingFileSizing::Custom {
                initial_mib: 4096,
                max_mib: 8192
            },
            "D: has sizes"
        );
        assert_eq!(
            found[1].sizing,
            PagingFileSizing::SystemManaged,
            "C: has zeros"
        );
    }

    #[test]
    fn a_page_file_no_entry_names_is_unknown() {
        let found = files(&[r"\??\E:\pagefile.sys"], &[r"C:\pagefile.sys 0 0"]);
        assert_eq!(found[0].sizing, PagingFileSizing::Unknown, "no E: entry");
    }
}
