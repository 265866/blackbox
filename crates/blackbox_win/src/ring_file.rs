use std::fs::{File, OpenOptions};
use std::os::windows::fs::{FileExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{io, mem, ptr, slice, thread};

use blackbox_core::{BLOCK_SIZE, Block, BlockDevice, WriterPresence};
use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, FILETIME};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_NO_BUFFERING,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_STORAGE_INFO, FileStorageInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
    SetFileTime, UnlockFileEx,
};
use windows_sys::Win32::System::IO::OVERLAPPED;

use crate::data_dir;
use crate::data_dir_error::DataDirError;
use crate::file_access::FileAccess;
use crate::found::Found;
use crate::win_error::WinError;

/// The blocks zeroed per write when a new ring file is preallocated, 1 MiB.
const ZERO_CHUNK: usize = 256;

/// The ring's file: preallocated, opened unbuffered and write-through, so each write returns
/// only once the drive reports it on stable media.
///
/// The file is written once in full when it is created, so later writes never extend its valid
/// data and never change its metadata, and its timestamps are frozen for the same reason.
#[derive(Debug)]
pub struct RingFile {
    file: File,
    blocks: u64,
}

impl RingFile {
    /// Opens the ring at `path` for a recorder, creating and preallocating it with `blocks`
    /// zero blocks if it doesn't exist, as [`FileAccess`] says for `access`. A ring that has
    /// to be replaced, since someone other than SYSTEM, `TrustedInstaller` or the
    /// Administrators group owned it, starts empty.
    ///
    /// While it is open the recorder holds an exclusive lock on one byte far past its end, which
    /// [`RingFile::writer_presence`] looks for.
    ///
    /// # Errors
    ///
    /// Returns an error when another recorder has the file open, another program has it open
    /// and won't share it with a writer, the file is a link or has more than one name, it can't
    /// be checked, given its access list or replaced, the volume's sectors don't divide a block,
    /// or a call fails.
    pub fn open_for_recording(
        path: &Path,
        blocks: u64,
        access: FileAccess,
    ) -> Result<Self, RingFileError> {
        let opened = data_dir::open_in_data_dir(
            path,
            access,
            open_exclusive,
            |file| check_single_plain_file(file, path),
            |source| RingFileError::Secure {
                path: path.to_owned(),
                source,
            },
        )?;
        let file = opened.file;
        take_writer_lock(&file, path)?;
        if opened.found == Found::Replaced {
            tracing::warn!(
                path = %path.display(),
                "the ring was owned by someone other than SYSTEM, TrustedInstaller or the \
                 Administrators group, so it was replaced by a new, empty one"
            );
        }
        check_sector_size(&file, path)?;
        freeze_timestamps(&file, path);
        let len = file
            .metadata()
            .map_err(|source| RingFileError::io("reading the size of", path, source))?
            .len();
        let mut ring = Self { file, blocks: 0 };
        if len == 0 {
            ring.preallocate(blocks, path)?;
        } else {
            ring.blocks = whole_blocks(len, path)?;
        }
        Ok(ring)
    }

    /// Opens the ring at `path` to read it while a recorder may be writing it, sharing it with
    /// any writer, so a recorder can start while it is open.
    ///
    /// # Errors
    ///
    /// Returns an error when the file can't be opened or isn't a whole number of blocks.
    pub fn open_for_reading(path: &Path) -> Result<Self, RingFileError> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_NO_BUFFERING)
            .open(path)
            .map_err(|source| RingFileError::io("opening", path, source))?;
        let len = file
            .metadata()
            .map_err(|source| RingFileError::io("reading the size of", path, source))?
            .len();
        let blocks = whole_blocks(len, path)?;
        Ok(Self { file, blocks })
    }

    /// Whether a recorder is writing the ring at `path`, found by asking for a shared lock on
    /// the byte a recorder locks exclusively. The ring is opened sharing it with
    /// writers, and the lock is let go at once, so it never stops a recorder from starting.
    ///
    /// # Errors
    ///
    /// Returns an error when the file can't be opened, such as when it doesn't exist, or locked
    /// for another reason.
    pub fn writer_presence(path: &Path) -> Result<WriterPresence, RingFileError> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(path)
            .map_err(|source| RingFileError::io("opening", path, source))?;
        if !lock_writer_byte(&file, ByteLock::Shared).map_err(RingFileError::Win)? {
            return Ok(WriterPresence::Writing);
        }
        unlock_writer_byte(&file).map_err(RingFileError::Win)?;
        Ok(WriterPresence::Idle)
    }

    /// Sizes the new file and writes zeros over all of it.
    fn preallocate(&mut self, blocks: u64, path: &Path) -> Result<(), RingFileError> {
        let bytes = blocks * BLOCK_SIZE as u64;
        self.file
            .set_len(bytes)
            .map_err(|source| RingFileError::io("sizing", path, source))?;
        self.blocks = blocks;
        let zeros = vec![Block::ZERO; ZERO_CHUNK];
        let mut first = 0;
        while first < blocks {
            let count = usize::try_from(blocks - first)
                .unwrap_or(ZERO_CHUNK)
                .min(ZERO_CHUNK);
            self.write(first, &zeros[..count])
                .map_err(|source| RingFileError::io("preallocating", path, source))?;
            first += count as u64;
        }
        tracing::info!(path = %path.display(), bytes, "created the ring file");
        Ok(())
    }

    fn check_range(&self, first: u64, count: usize) -> io::Result<u64> {
        let end = first.checked_add(count as u64);
        if end.is_none_or(|end| end > self.blocks) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a block range past the end of the ring",
            ));
        }
        Ok(first * BLOCK_SIZE as u64)
    }
}

impl BlockDevice for RingFile {
    fn len_blocks(&self) -> u64 {
        self.blocks
    }

    fn read(&mut self, first: u64, blocks: &mut [Block]) -> io::Result<()> {
        let mut offset = self.check_range(first, blocks.len())?;
        let mut buffer = as_bytes_mut(blocks);
        while !buffer.is_empty() {
            let read = self.file.seek_read(buffer, offset)?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            buffer = &mut buffer[read..];
            offset += read as u64;
        }
        Ok(())
    }

    fn write(&mut self, first: u64, blocks: &[Block]) -> io::Result<()> {
        let mut offset = self.check_range(first, blocks.len())?;
        let mut buffer = as_bytes(blocks);
        while !buffer.is_empty() {
            let written = self.file.seek_write(buffer, offset)?;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            buffer = &buffer[written..];
            offset += written as u64;
        }
        Ok(())
    }
}

/// Opens the ring at `path` to write it unbuffered and write-through, creating it, without
/// following a link, and denying other writers.
fn open_exclusive(path: &Path) -> Result<File, RingFileError> {
    let opened = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(
            FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH | FILE_FLAG_OPEN_REPARSE_POINT,
        )
        .open(path);
    match opened {
        Ok(file) => Ok(file),
        Err(source) if source.raw_os_error() == i32::try_from(ERROR_SHARING_VIOLATION).ok() => {
            if RingFile::writer_presence(path)? == WriterPresence::Writing {
                Err(RingFileError::AlreadyRecording {
                    path: path.to_owned(),
                })
            } else {
                Err(RingFileError::HeldOpen {
                    path: path.to_owned(),
                })
            }
        }
        Err(source) => Err(RingFileError::io("opening", path, source)),
    }
}

/// The byte a recorder locks while it writes the ring: far past the end of any ring a volume
/// can hold, so the lock never covers data a reader reads.
const WRITER_BYTE: u64 = 1 << 62;

/// How long a recorder keeps asking for its lock before giving up, far longer than a reader
/// holds its shared lock for.
const WRITER_LOCK_WAIT: Duration = Duration::from_millis(100);

/// How long a recorder waits between asking for its lock.
const WRITER_LOCK_RETRY: Duration = Duration::from_millis(5);

/// How [`WRITER_BYTE`] is locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ByteLock {
    /// By the recorder writing the ring, alone.
    Exclusive,
    /// By a reader asking whether a recorder holds it.
    Shared,
}

/// Takes the recorder's lock on the ring `file` at `path`, waiting out a reader that holds its
/// shared lock for a moment.
fn take_writer_lock(file: &File, path: &Path) -> Result<(), RingFileError> {
    let deadline = Instant::now() + WRITER_LOCK_WAIT;
    loop {
        if lock_writer_byte(file, ByteLock::Exclusive).map_err(RingFileError::Win)? {
            return Ok(());
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(RingFileError::HeldOpen {
                path: path.to_owned(),
            });
        }
        thread::sleep(WRITER_LOCK_RETRY.min(deadline - now));
    }
}

/// Locks [`WRITER_BYTE`] of `file` as `lock` asks, without waiting: `false` when another
/// handle holds a lock that conflicts.
#[expect(unsafe_code, reason = "LockFileEx is a Win32 call")]
fn lock_writer_byte(file: &File, lock: ByteLock) -> Result<bool, WinError> {
    let flags = match lock {
        ByteLock::Exclusive => LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
        ByteLock::Shared => LOCKFILE_FAIL_IMMEDIATELY,
    };
    let mut overlapped = writer_byte_overlapped();
    // SAFETY: The handle is the open file, which is synchronous, so the call is done with
    // `overlapped` when it returns.
    if unsafe { LockFileEx(file.as_raw_handle(), flags, 0, 1, 0, &raw mut overlapped) } != 0 {
        return Ok(true);
    }
    match WinError::last("LockFileEx") {
        error if error.code() == ERROR_LOCK_VIOLATION => Ok(false),
        error => Err(error),
    }
}

/// Lets go of the lock on [`WRITER_BYTE`] that this handle holds.
#[expect(unsafe_code, reason = "UnlockFileEx is a Win32 call")]
fn unlock_writer_byte(file: &File) -> Result<(), WinError> {
    let mut overlapped = writer_byte_overlapped();
    // SAFETY: As in `lock_writer_byte`.
    if unsafe { UnlockFileEx(file.as_raw_handle(), 0, 1, 0, &raw mut overlapped) } == 0 {
        return Err(WinError::last("UnlockFileEx"));
    }
    Ok(())
}

/// The `OVERLAPPED` that places a lock at [`WRITER_BYTE`].
fn writer_byte_overlapped() -> OVERLAPPED {
    let mut overlapped = OVERLAPPED::default();
    overlapped.Anonymous.Anonymous.Offset =
        u32::try_from(WRITER_BYTE & u64::from(u32::MAX)).unwrap_or(0);
    overlapped.Anonymous.Anonymous.OffsetHigh = u32::try_from(WRITER_BYTE >> 32).unwrap_or(0);
    overlapped
}

/// `blocks` as the bytes they hold.
#[expect(
    unsafe_code,
    reason = "unbuffered I/O needs the blocks as one aligned byte buffer"
)]
fn as_bytes(blocks: &[Block]) -> &[u8] {
    // SAFETY: Block is `repr(C)` around a byte array whose size equals its alignment, so it has
    // no padding and the slice is `len * BLOCK_SIZE` initialized bytes, borrowed as long as
    // `blocks`.
    unsafe { slice::from_raw_parts(blocks.as_ptr().cast::<u8>(), size_of_val(blocks)) }
}

/// `blocks` as the bytes they hold, to read into.
#[expect(
    unsafe_code,
    reason = "unbuffered I/O needs the blocks as one aligned byte buffer"
)]
fn as_bytes_mut(blocks: &mut [Block]) -> &mut [u8] {
    let len = size_of_val(blocks);
    // SAFETY: As in `as_bytes`; every byte pattern is a valid Block, so writes through the
    // bytes keep the blocks valid.
    unsafe { slice::from_raw_parts_mut(blocks.as_mut_ptr().cast::<u8>(), len) }
}

/// The number of blocks in a file of `len` bytes.
fn whole_blocks(len: u64, path: &Path) -> Result<u64, RingFileError> {
    if !len.is_multiple_of(BLOCK_SIZE as u64) {
        return Err(RingFileError::OddSize {
            path: path.to_owned(),
            bytes: len,
        });
    }
    Ok(len / BLOCK_SIZE as u64)
}

/// Refuses a file that is a link or has a second name, which could make the writes land
/// somewhere other than the data directory. The file must have been opened with
/// `FILE_FLAG_OPEN_REPARSE_POINT`, so a link is opened itself rather than followed.
#[expect(unsafe_code, reason = "GetFileInformationByHandle is a Win32 call")]
pub(crate) fn check_single_plain_file(file: &File, path: &Path) -> Result<(), RingFileError> {
    // SAFETY: BY_HANDLE_FILE_INFORMATION is plain data, for which zero bytes are valid.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { mem::zeroed() };
    // SAFETY: The handle is the open file and `info` is the structure the call fills.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
        return Err(RingFileError::Win(WinError::last(
            "GetFileInformationByHandle",
        )));
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || info.nNumberOfLinks != 1 {
        return Err(RingFileError::Link {
            path: path.to_owned(),
        });
    }
    Ok(())
}

/// Checks that the volume's logical sectors divide a block, as unbuffered I/O needs, and logs
/// the size a single write is atomic for.
#[expect(unsafe_code, reason = "GetFileInformationByHandleEx is a Win32 call")]
fn check_sector_size(file: &File, path: &Path) -> Result<(), RingFileError> {
    // SAFETY: FILE_STORAGE_INFO is plain data, for which zero bytes are valid.
    let mut info: FILE_STORAGE_INFO = unsafe { mem::zeroed() };
    let size = u32::try_from(size_of::<FILE_STORAGE_INFO>()).unwrap_or(u32::MAX);
    // SAFETY: The handle is the open file and the buffer is a FILE_STORAGE_INFO of `size`
    // bytes.
    let read = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStorageInfo,
            (&raw mut info).cast(),
            size,
        )
    };
    if read == 0 {
        return Err(RingFileError::Win(WinError::last(
            "GetFileInformationByHandleEx",
        )));
    }
    let sector = info.LogicalBytesPerSector;
    if sector == 0 || !BLOCK_SIZE.is_multiple_of(usize::try_from(sector).unwrap_or(usize::MAX)) {
        return Err(RingFileError::UnalignedSector {
            path: path.to_owned(),
            sector,
        });
    }
    tracing::info!(
        logical_sector = sector,
        atomic_write = info.PhysicalBytesPerSectorForAtomicity,
        "ring volume sectors"
    );
    Ok(())
}

/// Stops Windows from updating the file's timestamps, so a write never touches its metadata.
#[expect(unsafe_code, reason = "SetFileTime is a Win32 call")]
fn freeze_timestamps(file: &File, path: &Path) {
    let frozen = FILETIME {
        dwLowDateTime: u32::MAX,
        dwHighDateTime: u32::MAX,
    };
    // SAFETY: The handle is the open file, and all-ones FILETIMEs are the documented request
    // to stop updating the last-access and last-write times on this handle.
    let set = unsafe {
        SetFileTime(
            file.as_raw_handle(),
            ptr::null(),
            &raw const frozen,
            &raw const frozen,
        )
    };
    if set == 0 {
        tracing::warn!(
            path = %path.display(),
            error = %WinError::last("SetFileTime"),
            "the ring's timestamps will update on each write"
        );
    }
}

/// Why the ring file can't be used.
#[must_use]
#[derive(Debug, thiserror::Error)]
pub enum RingFileError {
    /// A file operation failed.
    #[error("{action} {path:?} failed: {source}")]
    Io {
        /// What was being done, such as `opening`.
        action: &'static str,
        /// The file.
        path: PathBuf,
        /// The error.
        source: io::Error,
    },
    /// A Win32 call failed.
    #[error(transparent)]
    Win(WinError),
    /// Another recorder has the file open.
    #[error("another blackbox recorder is already writing {path:?}")]
    AlreadyRecording {
        /// The file.
        path: PathBuf,
    },
    /// A program other than a recorder has the file open and won't share it with a writer.
    #[error(
        "another program has {path:?} open and won't let blackbox write to it; close it and \
         start again"
    )]
    HeldOpen {
        /// The file.
        path: PathBuf,
    },
    /// The file is a link or has a second name.
    #[error("{path:?} is a link or has a second name; delete it and start again")]
    Link {
        /// The file.
        path: PathBuf,
    },
    /// The file couldn't be checked, given its access list or replaced.
    #[error("making sure only administrators can change {path:?} failed: {source}")]
    Secure {
        /// The file.
        path: PathBuf,
        /// The error.
        source: DataDirError,
    },
    /// The volume's sector size doesn't divide a block.
    #[error("the volume of {path:?} has {sector}-byte sectors, which don't divide 4096")]
    UnalignedSector {
        /// The file.
        path: PathBuf,
        /// The sector size.
        sector: u32,
    },
    /// The file isn't a whole number of blocks.
    #[error("{path:?} holds {bytes} bytes, not a whole number of 4096-byte blocks")]
    OddSize {
        /// The file.
        path: PathBuf,
        /// Its size.
        bytes: u64,
    },
}

impl RingFileError {
    fn io(action: &'static str, path: &Path, source: io::Error) -> Self {
        Self::Io {
            action,
            path: path.to_owned(),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::{env, fs, process};

    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt as _;

    use blackbox_core::{Block, BlockDevice as _, WriterPresence};
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    use super::{ByteLock, RingFile, RingFileError};
    use crate::file_access::FileAccess;

    /// A directory of its own for one test under the system's temporary directory.
    fn scratch(test: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("blackbox-ring-{test}-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("an old test directory should be removable");
        }
        fs::create_dir(&dir).expect("a test directory");
        dir
    }

    #[test]
    fn a_second_recorder_is_refused_while_the_first_writes() {
        let dir = scratch("twice");
        let path = dir.join("ring.bin");
        let first = RingFile::open_for_recording(&path, 4, FileAccess::AsCreated)
            .expect("the first recorder opens");
        assert!(
            matches!(
                RingFile::open_for_recording(&path, 4, FileAccess::AsCreated),
                Err(RingFileError::AlreadyRecording { .. })
            ),
            "the second is refused"
        );
        drop(first);
        RingFile::open_for_recording(&path, 4, FileAccess::AsCreated)
            .expect("free again once the first closes");
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    /// Creates a ring of four blocks at `path` and closes it.
    fn create(path: &Path) {
        drop(RingFile::open_for_recording(path, 4, FileAccess::AsCreated).expect("a new ring"));
    }

    #[test]
    fn a_reader_holding_the_ring_does_not_stop_a_recorder_and_sees_it_writing() {
        let dir = scratch("reader");
        let path = dir.join("ring.bin");
        create(&path);
        let mut reader = RingFile::open_for_reading(&path).expect("a reader opens it");
        assert_eq!(
            RingFile::writer_presence(&path).expect("readable"),
            WriterPresence::Idle,
            "no recorder yet"
        );
        let recorder = RingFile::open_for_recording(&path, 4, FileAccess::AsCreated)
            .expect("the reader shares the ring with writers");
        assert_eq!(
            RingFile::writer_presence(&path).expect("readable"),
            WriterPresence::Writing,
            "status sees the recorder"
        );
        let mut block = [Block::ZERO];
        reader.read(0, &mut block).expect("the reader still reads");
        assert!(
            matches!(
                RingFile::open_for_recording(&path, 4, FileAccess::AsCreated),
                Err(RingFileError::AlreadyRecording { .. })
            ),
            "a second recorder is still refused"
        );
        drop(recorder);
        assert_eq!(
            RingFile::writer_presence(&path).expect("readable"),
            WriterPresence::Idle,
            "the lock goes with the recorder"
        );
        drop(reader);
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    #[test]
    fn a_program_that_denies_writers_is_named_and_not_taken_for_a_recorder() {
        let dir = scratch("denier");
        let path = dir.join("ring.bin");
        create(&path);
        let denier = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .expect("Users may read the ring");
        assert_eq!(
            RingFile::writer_presence(&path).expect("status still opens it"),
            WriterPresence::Idle,
            "a reader is not a recorder"
        );
        let error = RingFile::open_for_recording(&path, 4, FileAccess::AsCreated)
            .expect_err("no writer can open a file whose reader denies writers");
        assert!(
            matches!(error, RingFileError::HeldOpen { .. }),
            "named as another program: {error}"
        );
        drop(denier);
        RingFile::open_for_recording(&path, 4, FileAccess::AsCreated).expect("free once it closes");
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    #[test]
    fn a_shared_lock_held_past_the_retries_stops_a_recorder_and_then_lets_it_start() {
        let dir = scratch("locked");
        let path = dir.join("ring.bin");
        create(&path);
        let holder = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&path)
            .expect("Users may read the ring");
        assert!(
            super::lock_writer_byte(&holder, ByteLock::Shared).expect("lockable"),
            "a reader may take the shared lock"
        );
        let error = RingFile::open_for_recording(&path, 4, FileAccess::AsCreated)
            .expect_err("the recorder can't take its lock");
        assert!(
            matches!(error, RingFileError::HeldOpen { .. }),
            "named as another program: {error}"
        );
        super::unlock_writer_byte(&holder).expect("unlockable");
        RingFile::open_for_recording(&path, 4, FileAccess::AsCreated)
            .expect("the recorder starts once the lock is let go");
        drop(holder);
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    #[test]
    fn a_ring_with_a_second_name_is_refused() {
        let dir = scratch("linked");
        let elsewhere = dir.join("elsewhere.bin");
        fs::write(&elsewhere, [0_u8; 4096]).expect("a file to link to");
        let path = dir.join("ring.bin");
        fs::hard_link(&elsewhere, &path).expect("a second name for it");
        assert!(
            matches!(
                RingFile::open_for_recording(&path, 4, FileAccess::AsCreated),
                Err(RingFileError::Link { .. })
            ),
            "a hard link could point the writes at another file"
        );
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }

    #[test]
    fn a_ring_of_part_of_a_block_is_refused() {
        let dir = scratch("odd");
        let path = dir.join("ring.bin");
        fs::write(&path, [0_u8; 4097]).expect("a file of a block and a byte");
        assert!(
            matches!(
                RingFile::open_for_recording(&path, 4, FileAccess::AsCreated),
                Err(RingFileError::OddSize { bytes: 4097, .. })
            ),
            "for recording"
        );
        assert!(
            matches!(
                RingFile::open_for_reading(&path),
                Err(RingFileError::OddSize { bytes: 4097, .. })
            ),
            "for reading"
        );
        fs::remove_dir_all(&dir).expect("the test directory should be removable");
    }
}
