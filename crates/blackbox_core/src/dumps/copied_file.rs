use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// How much one read takes while copying or hashing.
const CHUNK: usize = 1 << 20;

/// A file copied into the archive, with the SHA-256 of its contents, read once for both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopiedFile {
    /// The SHA-256 of the contents, in lower-case hexadecimal.
    pub hash: String,
    /// How many bytes were copied.
    pub size: u64,
    /// Where the copy is.
    pub path: PathBuf,
}

impl CopiedFile {
    /// Copies `source` into `folder` under `name`, hashing it as it goes. The copy is written
    /// under a `.partial` name and renamed once complete, so a copy cut short by a crash never
    /// looks finished; a name already taken gets the hash's first 8 digits before its
    /// extension.
    ///
    /// # Errors
    ///
    /// Returns the error of reading `source` or writing the copy; a partial copy is removed.
    pub fn copy(source: &Path, folder: &Path, name: &str) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let partial = folder.join(format!("{name}.partial"));
        let result = copy_into(source, &partial);
        let Hashed { hash, bytes: size } = match result {
            Ok(done) => done,
            Err(error) => {
                if let Err(removal) = fs::remove_file(&partial)
                    && removal.kind() != io::ErrorKind::NotFound
                {
                    tracing::warn!(path = %partial.display(), %removal, "a partial copy stays");
                }
                return Err(error);
            }
        };
        let mut path = folder.join(name);
        if path.exists() {
            let stem = Path::new(name)
                .file_stem()
                .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
            let extension = Path::new(name)
                .extension()
                .map_or_else(String::new, |extension| {
                    format!(".{}", extension.to_string_lossy())
                });
            path = folder.join(format!("{stem}-{}{extension}", &hash[..8]));
        }
        fs::rename(&partial, &path)?;
        Ok(Self { hash, size, path })
    }

    /// The SHA-256 of the first `limit` bytes of `path`, and how many bytes that was: the whole
    /// file when it is shorter.
    ///
    /// # Errors
    ///
    /// Returns the error of reading the file.
    pub fn hash_prefix(path: &Path, limit: u64) -> io::Result<Hashed> {
        let file = File::open(path)?;
        let mut reader = file.take(limit);
        let mut hasher = Sha256::new();
        let mut buffer = vec![0_u8; CHUNK];
        let mut total = 0_u64;
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            total += u64::try_from(read).unwrap_or(u64::MAX);
        }
        Ok(Hashed {
            hash: hex(&hasher.finalize()),
            bytes: total,
        })
    }
}

/// The SHA-256 of a file's contents, or of their start, and how many bytes it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hashed {
    /// The SHA-256, in lower-case hexadecimal.
    pub hash: String,
    /// How many bytes from the start it covers.
    pub bytes: u64,
}

/// Copies `source` to a new file at `partial`, replacing a partial copy a crash left there,
/// and returns the contents' SHA-256 and length.
fn copy_into(source: &Path, partial: &Path) -> io::Result<Hashed> {
    use std::io::Write as _;

    let mut reader = File::open(source)?;
    if let Err(error) = fs::remove_file(partial)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(partial)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; CHUNK];
    let mut total = 0_u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        writer.write_all(&buffer[..read])?;
        total += u64::try_from(read).unwrap_or(u64::MAX);
    }
    writer.sync_all()?;
    Ok(Hashed {
        hash: hex(&hasher.finalize()),
        bytes: total,
    })
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        if write!(text, "{byte:02x}").is_err() {
            break;
        }
    }
    text
}
