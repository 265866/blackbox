use std::path::PathBuf;
use std::time::Duration;

use crate::doctor::{
    DoctorCheck, DoctorInputs, DoctorReport, DumpSettings, KeyboardCrashSettings, KeyboardDriver,
    MachineFacts, PagingFile, PagingFileSizing, RecorderState, ServiceState, Verdict,
};
use crate::status_report::WriterPresence;

const GIB: u64 = 1 << 30;

/// The settings the research found on the machine this was built on: automatic dumps, restart
/// on, `AlwaysKeepMemoryDump` 1, the default 5 small dumps, and right Ctrl + Backspace on
/// `kbdhid`.
fn this_machine() -> DoctorInputs {
    DoctorInputs {
        dump: DumpSettings {
            crash_dump_enabled: Some(7),
            filter_pages: None,
            auto_reboot: Some(1),
            always_keep_memory_dump: Some(1),
            minidumps_count: Some(5),
            dump_file: Some(PathBuf::from(r"C:\Windows\MEMORY.DMP")),
            minidump_dir: Some(PathBuf::from(r"C:\Windows\Minidump")),
            dedicated_dump_file: None,
            dump_file_size_mib: None,
        },
        keyboards: vec![
            KeyboardCrashSettings {
                driver: KeyboardDriver::Kbdhid,
                installed: true,
                crash_on_ctrl_scroll: None,
                dump1_keys: Some(2),
                dump2_key: Some(0x0f),
            },
            KeyboardCrashSettings {
                driver: KeyboardDriver::I8042prt,
                installed: true,
                crash_on_ctrl_scroll: None,
                dump1_keys: None,
                dump2_key: None,
            },
        ],
        machine: MachineFacts {
            ram_bytes: Some(64 * GIB),
            kernel_bytes: Some(2 * GIB),
            system_drive: "C:".to_owned(),
            paging_files: vec![PagingFile {
                path: r"C:\pagefile.sys".to_owned(),
                size: Some(9_728 << 20),
                sizing: PagingFileSizing::SystemManaged,
            }],
            dump_volume_free: Some(500 * GIB),
            memory_dump_size: None,
            minidumps: Ok(5),
            service: ServiceState::Running,
            recorder: RecorderState::Newest {
                age: Duration::from_millis(300),
                writer: WriterPresence::Writing,
            },
            debugger: Some(PathBuf::from(r"C:\Debuggers\cdb.exe")),
        },
    }
}

fn find<'report>(report: &'report DoctorReport, name: &str) -> &'report DoctorCheck {
    report
        .checks
        .iter()
        .find(|check| check.name == name)
        .unwrap_or_else(|| panic!("a check named {name}: {report:?}"))
}

fn verdict(inputs: &DoctorInputs, name: &str) -> Verdict {
    find(&DoctorReport::of(inputs), name).verdict
}

#[test]
fn this_machine_warns_only_about_the_small_dumps() {
    let report = DoctorReport::of(&this_machine());
    let warnings: Vec<&str> = report
        .checks
        .iter()
        .filter(|check| check.verdict != Verdict::Ok)
        .map(|check| check.name)
        .collect();
    assert_eq!(warnings, vec!["Small dumps kept"], "{report}");
    let key = find(&report, "Crash key");
    assert!(
        key.found
            .contains("hold right Ctrl and press Backspace twice on USB keyboards"),
        "{}",
        key.found
    );
    assert_eq!(report.worst(), Verdict::Warn, "the worst verdict");
}

#[test]
fn each_dump_type_gets_its_verdict() {
    let cases = [
        (Some(0), Verdict::Fail),
        (Some(1), Verdict::Ok),
        (Some(2), Verdict::Ok),
        (Some(3), Verdict::Warn),
        (Some(7), Verdict::Ok),
        (Some(5), Verdict::Warn),
        (None, Verdict::Ok),
    ];
    for (value, expected) in cases {
        let mut inputs = this_machine();
        inputs.dump.crash_dump_enabled = value;
        inputs.machine.paging_files[0].sizing = PagingFileSizing::SystemManaged;
        assert_eq!(
            verdict(&inputs, "Crash dump type"),
            expected,
            "CrashDumpEnabled {value:?}"
        );
    }
}

#[test]
fn auto_reboot_off_warns() {
    let mut inputs = this_machine();
    inputs.dump.auto_reboot = Some(0);
    assert_eq!(
        verdict(&inputs, "Restart after a bug check"),
        Verdict::Warn,
        "0"
    );
    inputs.dump.auto_reboot = None;
    assert_eq!(
        verdict(&inputs, "Restart after a bug check"),
        Verdict::Ok,
        "unset"
    );
}

#[test]
fn always_keep_memory_dump_warns_unless_set_or_no_memory_dump_is_written() {
    let name = "Keep MEMORY.DMP when space is low";
    let mut inputs = this_machine();
    inputs.dump.always_keep_memory_dump = None;
    assert_eq!(verdict(&inputs, name), Verdict::Warn, "unset");
    inputs.dump.always_keep_memory_dump = Some(0);
    assert_eq!(verdict(&inputs, name), Verdict::Warn, "0");
    inputs.dump.crash_dump_enabled = Some(3);
    assert_eq!(
        verdict(&inputs, name),
        Verdict::Ok,
        "small dumps write no MEMORY.DMP"
    );
}

#[test]
fn small_dumps_kept_warns_at_the_default_or_fewer() {
    let name = "Small dumps kept";
    for (value, expected) in [
        (None, Verdict::Warn),
        (Some(1), Verdict::Warn),
        (Some(5), Verdict::Warn),
        (Some(6), Verdict::Ok),
        (Some(50), Verdict::Ok),
    ] {
        let mut inputs = this_machine();
        inputs.dump.minidumps_count = value;
        assert_eq!(verdict(&inputs, name), expected, "MinidumpsCount {value:?}");
    }
}

#[test]
fn unset_dump_paths_warn() {
    let mut inputs = this_machine();
    inputs.dump.minidump_dir = None;
    assert_eq!(
        verdict(&inputs, "Dump files"),
        Verdict::Warn,
        "no MinidumpDir"
    );
}

#[test]
fn no_page_file_on_the_boot_volume_fails() {
    let name = "Page file for the dump";
    let mut inputs = this_machine();
    inputs.machine.paging_files[0].path = r"D:\pagefile.sys".to_owned();
    let report = DoctorReport::of(&inputs);
    assert_eq!(find(&report, name).verdict, Verdict::Fail, "only on D:");
    assert!(
        find(&report, name).found.contains(r"only D:\pagefile.sys"),
        "{report}"
    );
    inputs.machine.paging_files.clear();
    assert_eq!(verdict(&inputs, name), Verdict::Fail, "no page file");
    inputs.dump.dedicated_dump_file = Some(PathBuf::from(r"D:\dedicated.sys"));
    assert_eq!(verdict(&inputs, name), Verdict::Ok, "a dedicated dump file");
}

#[test]
fn a_kernel_dump_needs_a_page_file_past_the_kernel_pools() {
    let name = "Page file for the dump";
    let mut inputs = this_machine();
    inputs.dump.crash_dump_enabled = Some(2);
    inputs.machine.paging_files[0].sizing = PagingFileSizing::Custom {
        initial_mib: 1024,
        max_mib: 1024,
    };
    inputs.machine.paging_files[0].size = Some(GIB);
    assert_eq!(
        verdict(&inputs, name),
        Verdict::Fail,
        "1 GiB under 2 GiB of pools"
    );
    inputs.machine.paging_files[0].size = Some(3 * GIB);
    assert_eq!(
        verdict(&inputs, name),
        Verdict::Warn,
        "3 GiB, under twice the pools"
    );
    inputs.machine.paging_files[0].size = Some(4 * GIB);
    assert_eq!(verdict(&inputs, name), Verdict::Ok, "twice the pools");
    inputs.dump.crash_dump_enabled = Some(7);
    inputs.machine.paging_files[0].size = Some(GIB);
    inputs.machine.paging_files[0].sizing = PagingFileSizing::SystemManaged;
    assert_eq!(
        verdict(&inputs, name),
        Verdict::Warn,
        "automatic grows a system-managed page file after a crash"
    );
}

#[test]
fn a_complete_dump_needs_memory_plus_257_mib() {
    let name = "Page file for the dump";
    let mut inputs = this_machine();
    inputs.dump.crash_dump_enabled = Some(1);
    inputs.machine.paging_files[0].sizing = PagingFileSizing::Custom {
        initial_mib: 65_536,
        max_mib: 65_536,
    };
    inputs.machine.paging_files[0].size = Some(64 * GIB);
    assert_eq!(
        verdict(&inputs, name),
        Verdict::Fail,
        "exactly memory is short"
    );
    inputs.machine.paging_files[0].size = Some(64 * GIB + (257 << 20));
    assert_eq!(verdict(&inputs, name), Verdict::Ok, "memory plus 257 MiB");
    inputs.machine.paging_files[0].sizing = PagingFileSizing::SystemManaged;
    inputs.machine.paging_files[0].size = Some(GIB);
    assert_eq!(
        verdict(&inputs, name),
        Verdict::Ok,
        "system-managed grows at boot"
    );
}

#[test]
fn the_crash_key_check_reads_every_driver() {
    let name = "Crash key";
    let mut inputs = this_machine();
    inputs.keyboards[0].dump1_keys = None;
    inputs.keyboards[0].dump2_key = None;
    assert_eq!(verdict(&inputs, name), Verdict::Warn, "none configured");
    inputs.keyboards[1].crash_on_ctrl_scroll = Some(1);
    let report = DoctorReport::of(&inputs);
    assert_eq!(find(&report, name).verdict, Verdict::Ok, "PS/2 default");
    assert!(
        find(&report, name)
            .found
            .contains("hold right Ctrl and press Scroll Lock twice on PS/2 keyboards"),
        "{report}"
    );
    inputs.keyboards[0].dump1_keys = Some(2);
    assert_eq!(
        verdict(&inputs, name),
        Verdict::Warn,
        "a half-set kbdhid combination beside a working one"
    );
}

#[test]
fn service_and_recorder_states_get_their_verdicts() {
    let mut inputs = this_machine();
    for (state, expected) in [
        (ServiceState::Running, Verdict::Ok),
        (ServiceState::NotInstalled, Verdict::Warn),
        (ServiceState::Other("stopped".to_owned()), Verdict::Fail),
        (ServiceState::Unknown("denied".to_owned()), Verdict::Warn),
    ] {
        inputs.machine.service = state.clone();
        assert_eq!(verdict(&inputs, "blackbox service"), expected, "{state:?}");
    }
    let stale = Duration::from_secs(30);
    for (state, expected) in [
        (
            RecorderState::NoRing(PathBuf::from("ring.bin")),
            Verdict::Warn,
        ),
        (RecorderState::Empty, Verdict::Warn),
        (
            RecorderState::Newest {
                age: stale,
                writer: WriterPresence::Writing,
            },
            Verdict::Fail,
        ),
        (
            RecorderState::Newest {
                age: stale,
                writer: WriterPresence::Idle,
            },
            Verdict::Warn,
        ),
    ] {
        inputs.machine.recorder = state.clone();
        assert_eq!(verdict(&inputs, "Recorder"), expected, "{state:?}");
    }
}

#[test]
fn a_missing_debugger_and_a_full_disk_warn() {
    let mut inputs = this_machine();
    inputs.machine.debugger = None;
    assert_eq!(
        verdict(&inputs, "Debugger for dump analysis"),
        Verdict::Warn,
        "no cdb"
    );
    inputs.machine.dump_volume_free = Some(GIB);
    assert_eq!(
        verdict(&inputs, "Free space for MEMORY.DMP"),
        Verdict::Warn,
        "1 GiB under twice the kernel pools"
    );
    inputs.machine.dump_volume_free = None;
    assert_eq!(
        verdict(&inputs, "Free space for MEMORY.DMP"),
        Verdict::Warn,
        "unknown"
    );
}

#[test]
fn every_warning_and_failure_says_how_to_fix_it_when_a_fix_exists() {
    let mut inputs = this_machine();
    inputs.dump.crash_dump_enabled = Some(0);
    inputs.dump.always_keep_memory_dump = None;
    let report = DoctorReport::of(&inputs);
    for name in [
        "Crash dump type",
        "Small dumps kept",
        "Keep MEMORY.DMP when space is low",
    ] {
        let check = find(&report, name);
        assert!(
            check
                .fix
                .as_deref()
                .is_some_and(|fix| fix.contains("blackbox doctor --fix") && fix.contains("reg add")),
            "{check:?}"
        );
    }
}
