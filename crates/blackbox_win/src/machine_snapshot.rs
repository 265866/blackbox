use std::fs::OpenOptions;
use std::ptr;
use std::time::Duration;

use blackbox_core::UtcMicros;
use blackbox_core::decode::CpuSignature;
use blackbox_core::incidents::{CPU_MICROCODE, CPU_SIGNATURE, MemoryModule, SystemSnapshot};
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemFirmwareTable, GetTickCount64};

use crate::{nvme_source, wide};

/// The registry key of the first processor, where Windows records its name, signature and the
/// microcode revision it loaded.
const PROCESSOR_KEY: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";

/// The registry key where Windows records the firmware's and the board's SMBIOS strings.
const BIOS_KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";

/// The registry key of the Windows version.
const VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// The device class key of display adapters, whose numbered subkeys hold each adapter's
/// driver description and version.
const DISPLAY_CLASS_KEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// The device class key of storage controllers (`SCSIAdapter`), laid out as the display one.
const STORAGE_CLASS_KEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e97b-e325-11ce-bfc1-08002be10318}";

/// The device class key of IDE and SATA controllers (`HDC`), where AHCI and vendor SATA drivers
/// are, laid out as the display one.
const DISK_CONTROLLER_CLASS_KEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e96a-e325-11ce-bfc1-08002be10318}";

/// How many adapter subkeys and physical drives are looked at.
const MAX_DEVICES: u32 = 32;

/// The `RSMB` firmware table provider: the raw SMBIOS table.
const RSMB: u32 = u32::from_be_bytes(*b"RSMB");

/// When the running Windows session started, `now` less the milliseconds `GetTickCount64`
/// counts since the boot, time asleep included.
#[expect(unsafe_code, reason = "GetTickCount64 is a Win32 call")]
#[must_use]
pub fn boot_time(now: UtcMicros) -> UtcMicros {
    // SAFETY: The call takes nothing and can't fail.
    let up = unsafe { GetTickCount64() };
    now.minus(Duration::from_millis(up))
}

/// What the machine is now, read without a driver or elevation: the processor's name,
/// signature and loaded microcode revision from the registry; the firmware, board and Windows
/// version from the registry; each memory module from the SMBIOS table; each display adapter's
/// and storage controller's driver from its device class key; and each internal drive's model
/// and firmware from its device descriptor. A value that can't be read is left out.
#[must_use]
pub fn take_system_snapshot(now: UtcMicros) -> SystemSnapshot {
    let mut snapshot = SystemSnapshot::new(now, Some(boot_time(now)));
    processor(&mut snapshot);
    firmware(&mut snapshot);
    memory(&mut snapshot);
    adapters(&mut snapshot, DISPLAY_CLASS_KEY, "gpu");
    adapters(&mut snapshot, STORAGE_CLASS_KEY, "storage");
    adapters(&mut snapshot, DISK_CONTROLLER_CLASS_KEY, "storage.hdc");
    drives(&mut snapshot);
    windows(&mut snapshot);
    snapshot
}

fn processor(snapshot: &mut SystemSnapshot) {
    if let Some(name) = registry_string(PROCESSOR_KEY, "ProcessorNameString") {
        snapshot.set("cpu.model", &name);
    }
    if let Some(vendor) = registry_string(PROCESSOR_KEY, "VendorIdentifier") {
        snapshot.set("cpu.vendor", &vendor);
    }
    let signature = registry_dword(PROCESSOR_KEY, "CPU Family Model Stepping")
        .map(CpuSignature::new)
        .or_else(|| {
            registry_string(PROCESSOR_KEY, "Identifier")
                .and_then(|identifier| SystemSnapshot::signature_from_identifier(&identifier))
        });
    if let Some(signature) = signature {
        snapshot.set(CPU_SIGNATURE, &signature.to_string());
    }
    if let Some(microcode) = registry_binary(PROCESSOR_KEY, "Update Revision")
        .and_then(|bytes| SystemSnapshot::microcode_from_update_revision(&bytes))
    {
        snapshot.set(CPU_MICROCODE, &microcode);
    }
}

fn firmware(snapshot: &mut SystemSnapshot) {
    for [key, value] in [
        ["bios.vendor", "BIOSVendor"],
        ["bios.version", "BIOSVersion"],
        ["bios.date", "BIOSReleaseDate"],
    ] {
        if let Some(text) = registry_string(BIOS_KEY, value) {
            snapshot.set(key, &text);
        }
    }
    let board: Vec<String> = ["BaseBoardManufacturer", "BaseBoardProduct"]
        .into_iter()
        .filter_map(|value| registry_string(BIOS_KEY, value))
        .collect();
    snapshot.set("board", &board.join(" "));
}

fn memory(snapshot: &mut SystemSnapshot) {
    let Some(table) = firmware_table(RSMB) else {
        return;
    };
    for module in MemoryModule::parse_smbios(&table) {
        let prefix = format!("memory.{}", module.locator.replace(' ', "_"));
        if let Some(part) = &module.part_number {
            snapshot.set(&format!("{prefix}.part_number"), part);
        }
        if let Some(maker) = &module.manufacturer {
            snapshot.set(&format!("{prefix}.manufacturer"), maker);
        }
        if let Some(size) = module.size_mib {
            snapshot.set(&format!("{prefix}.size"), &format!("{size} MiB"));
        }
        if let Some(speed) = module.rated_mts {
            snapshot.set(&format!("{prefix}.rated_speed"), &format!("{speed} MT/s"));
        }
        if let Some(speed) = module.configured_mts {
            snapshot.set(
                &format!("{prefix}.configured_speed"),
                &format!("{speed} MT/s"),
            );
        }
    }
}

/// Each adapter of the device class at `class_key`: its name, driver version and date, under
/// keys that start with `prefix`.
fn adapters(snapshot: &mut SystemSnapshot, class_key: &str, prefix: &str) {
    for index in 0..MAX_DEVICES {
        let key = format!(r"{class_key}\{index:04}");
        let Some(name) = registry_string(&key, "DriverDesc") else {
            continue;
        };
        snapshot.set(&format!("{prefix}.{index:04}.name"), &name);
        if let Some(version) = registry_string(&key, "DriverVersion") {
            snapshot.set(&format!("{prefix}.{index:04}.driver"), &version);
        }
        if let Some(date) = registry_string(&key, "DriverDate") {
            snapshot.set(&format!("{prefix}.{index:04}.driver_date"), &date);
        }
    }
}

/// Each internal drive's model and firmware. A USB drive or a virtual disk comes and goes, and
/// takes a drive number another drive had, so it is left out.
fn drives(snapshot: &mut SystemSnapshot) {
    use std::os::windows::fs::OpenOptionsExt as _;

    for number in 0..MAX_DEVICES {
        let Ok(file) = OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(format!(r"\\.\PhysicalDrive{number}"))
        else {
            continue;
        };
        let Some(identity) = nvme_source::identity(&file).filter(|identity| !identity.external)
        else {
            continue;
        };
        if let Some(product) = identity.product {
            snapshot.set(&format!("drive.{number}.model"), &product);
        }
        if let Some(revision) = identity.revision {
            snapshot.set(&format!("drive.{number}.firmware"), &revision);
        }
    }
}

fn windows(snapshot: &mut SystemSnapshot) {
    let major = registry_dword(VERSION_KEY, "CurrentMajorVersionNumber");
    let minor = registry_dword(VERSION_KEY, "CurrentMinorVersionNumber");
    let build = registry_string(VERSION_KEY, "CurrentBuild");
    let update = registry_dword(VERSION_KEY, "UBR");
    if let (Some(major), Some(minor), Some(build)) = (major, minor, build) {
        let update = update.map_or_else(String::new, |update| format!(".{update}"));
        snapshot.set("os.build", &format!("{major}.{minor}.{build}{update}"));
    }
    if let Some(version) = registry_string(VERSION_KEY, "DisplayVersion") {
        snapshot.set("os.version", &version);
    }
}

/// The bytes of `HKEY_LOCAL_MACHINE\{key}\{value}`, of a type `flags` allows.
#[expect(unsafe_code, reason = "RegGetValueW is a Win32 call")]
fn registry_value(key: &str, value: &str, flags: u32) -> Option<Vec<u8>> {
    let key = wide::wide(key.as_ref());
    let value = wide::wide(value.as_ref());
    let mut size = 0_u32;
    // SAFETY: Both names are NUL-terminated; a null buffer asks only for the size in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            flags,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut size,
        )
    };
    if status != ERROR_SUCCESS && status != ERROR_MORE_DATA {
        return None;
    }
    let mut buffer = vec![0_u8; usize::try_from(size).ok()?];
    // SAFETY: The buffer holds `size` bytes, the size the first call asked for.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            flags,
            ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    buffer.truncate(usize::try_from(size).ok()?);
    Some(buffer)
}

fn registry_string(key: &str, value: &str) -> Option<String> {
    let bytes = registry_value(key, value, RRF_RT_REG_SZ)?;
    let (units, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = units.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
    let text = wide::from_wide(&units);
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn registry_dword(key: &str, value: &str) -> Option<u32> {
    let bytes = registry_value(key, value, RRF_RT_REG_DWORD)?;
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

fn registry_binary(key: &str, value: &str) -> Option<Vec<u8>> {
    registry_value(key, value, RRF_RT_REG_BINARY)
}

/// The firmware table of `provider`, such as the raw SMBIOS table, which needs no elevation.
#[expect(unsafe_code, reason = "GetSystemFirmwareTable is a Win32 call")]
fn firmware_table(provider: u32) -> Option<Vec<u8>> {
    // SAFETY: A null buffer of size 0 asks only for the size.
    let size = unsafe { GetSystemFirmwareTable(provider, 0, ptr::null_mut(), 0) };
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0_u8; usize::try_from(size).ok()?];
    // SAFETY: The buffer holds `size` bytes, the size the first call asked for.
    let written = unsafe { GetSystemFirmwareTable(provider, 0, buffer.as_mut_ptr().cast(), size) };
    if written == 0 || written > size {
        return None;
    }
    buffer.truncate(usize::try_from(written).ok()?);
    Some(buffer)
}

#[cfg(test)]
mod tests {
    use blackbox_core::{Clock as _, SystemClock};

    #[test]
    fn this_machine_has_a_processor_firmware_and_windows_build() {
        let now = SystemClock::start().utc();
        let snapshot = super::take_system_snapshot(now);
        for key in ["cpu.model", "cpu.signature", "bios.version", "os.build"] {
            assert!(
                snapshot.get(key).is_some(),
                "every Windows records {key}: {:?}",
                snapshot.items
            );
        }
        let boot = snapshot.boot.expect("the boot time");
        assert!(boot < now, "the session started before now");
    }
}
