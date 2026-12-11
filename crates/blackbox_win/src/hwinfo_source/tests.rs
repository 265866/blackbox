use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::time::{Duration, SystemTime};
use std::{process, ptr, thread};

use blackbox_core::{Source as _, SourceState, Unit};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use super::{HwinfoSource, Names, ReadError};
use crate::wide;

fn names(test: &str) -> Names {
    let prefix = format!(r"Local\blackbox_hwinfo_{}_{test}", process::id());
    Names {
        mapping: format!("{prefix}_sm2"),
        mutex: format!("{prefix}_mutex"),
    }
}

/// A synthetic legacy snapshot with one motherboard fan.
fn snapshot(rpm: f64) -> [u8; 624] {
    let mut bytes = [0; 624];
    bytes[..4].copy_from_slice(b"HWiS");
    let poll = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    bytes[12..20].copy_from_slice(&poll.to_le_bytes());
    for (offset, value) in [
        (4, 1_u32),
        (20, 44),
        (24, 264),
        (28, 1),
        (32, 308),
        (36, 316),
        (40, 1),
        (44, 9),
        (308, 3),
        (316, 5),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes[52..54].copy_from_slice(b"EC");
    bytes[320..327].copy_from_slice(b"CPU Fan");
    bytes[576..579].copy_from_slice(b"RPM");
    bytes[592..600].copy_from_slice(&rpm.to_le_bytes());
    bytes
}

#[expect(unsafe_code, reason = "the test creates a private named kernel mutex")]
fn mutex(names: &Names) -> OwnedHandle {
    let name = wide::wide(names.mutex.as_ref());
    // SAFETY: The attributes are optional and the name is NUL-terminated.
    let raw = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
    // SAFETY: GetLastError reads this thread's last error without arguments.
    let error = unsafe { GetLastError() };
    assert!(!raw.is_null());
    // SAFETY: The returned handle belongs to this test.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    assert_ne!(error, ERROR_ALREADY_EXISTS);
    handle
}

#[expect(
    unsafe_code,
    reason = "the test publishes bytes to a fresh Win32 mapping"
)]
fn publish(names: &Names, bytes: &[u8; 624]) -> OwnedHandle {
    let name = wide::wide(names.mapping.as_ref());
    // SAFETY: The page-file mapping has default attributes and a NUL-terminated name.
    let raw = unsafe {
        CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            ptr::null(),
            PAGE_READWRITE,
            0,
            624,
            name.as_ptr(),
        )
    };
    // SAFETY: GetLastError reads this thread's last error without arguments.
    let error = unsafe { GetLastError() };
    assert!(!raw.is_null());
    // SAFETY: The returned handle belongs to this test.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    assert_ne!(error, ERROR_ALREADY_EXISTS);
    // SAFETY: The handle owns a writable mapping of exactly this size.
    let view = unsafe { MapViewOfFile(handle.as_raw_handle(), FILE_MAP_WRITE, 0, 0, bytes.len()) };
    assert!(!view.Value.is_null());
    // SAFETY: The new mapping holds this entire array, does not overlap it and has no readers yet.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), view.Value.cast(), bytes.len()) };
    // SAFETY: No pointer into the view is used after the copy.
    assert_ne!(unsafe { UnmapViewOfFile(view) }, 0);
    handle
}

#[test]
fn opens_reads_and_reconnects_without_holding_the_old_producer_open() {
    let objects = names("restart");
    let absent = HwinfoSource::open_named(names("restart"));
    assert!(matches!(absent.report.state, SourceState::Absent { .. }));
    let lock = mutex(&objects);
    let mapping = publish(&objects, &snapshot(1400.0));
    let opened = HwinfoSource::open_named(names("restart"));
    assert_eq!(opened.report.state, SourceState::Available { channels: 1 });
    let mut source = opened.source.unwrap();
    assert_eq!(source.name(), "hwinfo");
    assert_eq!(source.cadence().period(), Duration::from_secs(1));
    assert_eq!(source.channels()[0].unit, Unit::Rpm);
    let mut values = [None];
    source.sample(&mut values).unwrap();
    assert_eq!(values, [Some(1400.0)]);
    drop(mapping);
    assert!(source.sample(&mut [None]).is_err());
    drop(lock);
    let _new_lock = mutex(&objects);
    let _new_mapping = publish(&objects, &snapshot(0.0));
    source.sample(&mut values).unwrap();
    assert_eq!(values, [Some(0.0)]);
}

#[test]
fn refuses_a_copy_past_the_end_of_the_mapping() {
    let objects = names("bounds");
    let _lock = mutex(&objects);
    let mut bytes = snapshot(1000.0);
    bytes[40..44].copy_from_slice(&200_u32.to_le_bytes());
    let _mapping = publish(&objects, &bytes);
    assert!(objects.snapshot().is_err());
}

#[test]
#[expect(
    unsafe_code,
    reason = "the test holds the publisher mutex while a reader waits"
)]
fn a_busy_or_abandoned_mutex_never_supplies_a_sample() {
    let objects = names("busy");
    let lock = mutex(&objects);
    let _mapping = publish(&objects, &snapshot(450.0));
    // SAFETY: The test owns this valid, initially unlocked mutex.
    let acquired = unsafe { WaitForSingleObject(lock.as_raw_handle(), 0) };
    assert_eq!(acquired, WAIT_OBJECT_0);
    let result = thread::spawn(|| names("busy").snapshot()).join().unwrap();
    // SAFETY: The test thread acquired the mutex and still owns the handle.
    assert_ne!(unsafe { ReleaseMutex(lock.as_raw_handle()) }, 0);
    assert!(matches!(result, Err(ReadError::Timeout)));
    thread::scope(|scope| {
        scope.spawn(|| {
            // SAFETY: The outer test holds the mutex handle past this thread's exit.
            let acquired = unsafe { WaitForSingleObject(lock.as_raw_handle(), 0) };
            assert_eq!(acquired, WAIT_OBJECT_0);
        });
    });
    assert!(matches!(objects.snapshot(), Err(ReadError::Abandoned)));
    let result = thread::spawn(|| names("busy").snapshot()).join().unwrap();
    assert!(result.is_ok(), "the reader released the abandoned mutex");
}
