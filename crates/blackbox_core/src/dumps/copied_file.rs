use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// How much one read takes while copying or hashing.
const CHUNK: usize = 1 << 20;

/// A file copied into the archive under a `.partial` name, with the SHA-256 of its contents,
/// read once for both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopiedFile {
    /// The SHA-256 of the contents, in lower-case hexadecimal.
    pub hash: String,
    /// How many bytes were copied.
    pub size: u64,
    /// Where the copy is: `<name>.partial` in its folder, until [`finish`](Self::finish).
    pub path: PathBuf,
}

impl CopiedFile {
    /// Copies `source` into `folder` as `<name>.partial`, hashing it as it goes, so a copy cut
    /// short by a crash never looks finished.
    ///
    /// # Errors
    ///
    /// Returns the error of reading `source` or writing the copy; a partial copy is removed,
    /// and `folder` is created only once `source` opens.
    pub fn copy(source: &Path, folder: &Path, name: &str) -> io::Result<Self> {
        let reader = File::open(source)?;
        fs::create_dir_all(folder)?;
        let path = folder.join(format!("{name}.partial"));
        match copy_into(reader, &path) {
            Ok(Hashed { hash, bytes: size }) => Ok(Self { hash, size, path }),
            Err(error) => {
                if let Err(removal) = fs::remove_file(&path)
                    && removal.kind() != io::ErrorKind::NotFound
                {
                    tracing::warn!(path = %path.display(), %removal, "a partial copy stays");
                }
                Err(error)
            }
        }
    }

    /// Renames the partial copy to its name, or, when that is taken, to its name with the
    /// hash's first 8 digits before its extension, and returns where it went.
    ///
    /// # Errors
    ///
    /// Returns the error of renaming the copy.
    pub fn finish(&self) -> io::Result<PathBuf> {
        let name = Path::new(self.path.file_stem().unwrap_or_default());
        let mut path = self.path.with_file_name(name);
        if path.exists() {
            let stem = name.file_stem().unwrap_or_default().to_string_lossy();
            let extension = name.extension().map_or_else(String::new, |extension| {
                format!(".{}", extension.to_string_lossy())
            });
            path = self
                .path
                .with_file_name(format!("{stem}-{}{extension}", &self.hash[..8]));
        }
        fs::rename(&self.path, &path)?;
        Ok(path)
    }

    /// The SHA-256 of the first `limit` bytes of `path`, and how many bytes that was: the whole
    /// file when it is shorter.
    ///
    /// # Errors
    ///
    /// Returns the error of reading the file.
    pub fn hash_prefix(path: &Path, limit: u64) -> io::Result<Hashed> {
        hash_stream(File::open(path)?.take(limit), io::sink())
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

/// Copies `reader` to a new file at `partial`, replacing a partial copy a crash left there,
/// and returns the contents' SHA-256 and length.
fn copy_into(reader: File, partial: &Path) -> io::Result<Hashed> {
    if let Err(error) = fs::remove_file(partial)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(partial)?;
    let hashed = hash_stream(reader, &mut writer)?;
    writer.sync_all()?;
    Ok(hashed)
}

/// Reads `reader` to its end, writing each chunk to `sink`, and returns the SHA-256 and length
/// of what it read.
fn hash_stream(mut reader: impl Read, mut sink: impl Write) -> io::Result<Hashed> {
    use sha2::{Digest as _, Sha256};

    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; CHUNK];
    let mut total = 0_u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        sink.write_all(&buffer[..read])?;
        total += u64::try_from(read).unwrap_or(u64::MAX);
    }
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
