use std::fs::{File, OpenOptions};
use std::os::windows::fs::{FileExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::{io, mem, ptr, slice};

use blackbox_core::{BLOCK_SIZE, Block, BlockDevice, WriterPresence};
use windows_sys::Win32::Foundation::{ERROR_SHARING_VIOLATION, FILETIME};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_NO_BUFFERING,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_STORAGE_INFO, FileStorageInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    SetFileTime,
};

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
    /// zero blocks if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Returns an error when another recorder has the file open, the file is a link or has more
    /// than one name, the volume's sectors don't divide a block, or a call fails.
    pub fn open_for_recording(path: &Path, blocks: u64) -> Result<Self, RingFileError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(
                FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH | FILE_FLAG_OPEN_REPARSE_POINT,
            )
            .open(path)
            .map_err(|source| {
                if source.raw_os_error() == i32::try_from(ERROR_SHARING_VIOLATION).ok() {
                    RingFileError::AlreadyRecording {
                        path: path.to_owned(),
                    }
                } else {
                    RingFileError::io("opening", path, source)
                }
            })?;
        check_single_plain_file(&file, path)?;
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

    /// Opens the ring at `path` to read it while a recorder may be writing it.
    ///
    /// # Errors
    ///
    /// Returns an error when the file can't be opened or isn't a whole number of blocks.
    pub fn open_for_reading(path: &Path) -> Result<Self, RingFileError> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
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

    /// Whether a recorder has the ring at `path` open for writing, found by asking to open it
    /// while denying other writers: Windows refuses while one has it open.
    ///
    /// # Errors
    ///
    /// Returns an error when the file can't be opened for another reason, such as not
    /// existing.
    pub fn writer_presence(path: &Path) -> Result<WriterPresence, RingFileError> {
        match OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
        {
            Ok(_) => Ok(WriterPresence::Idle),
            Err(source) if source.raw_os_error() == i32::try_from(ERROR_SHARING_VIOLATION).ok() => {
                Ok(WriterPresence::Writing)
            }
            Err(source) => Err(RingFileError::io("opening", path, source)),
        }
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
/// somewhere other than the data directory.
#[expect(unsafe_code, reason = "GetFileInformationByHandle is a Win32 call")]
fn check_single_plain_file(file: &File, path: &Path) -> Result<(), RingFileError> {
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
    /// The file is a link or has a second name.
    #[error("{path:?} is a link or has a second name; delete it and start again")]
    Link {
        /// The file.
        path: PathBuf,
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
