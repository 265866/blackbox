//! Tests of the archive against temporary folders shaped like Windows' and a temporary
//! database. The file contents and the report's fields are made up.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use std::{env, fs, process};

use crate::decode::{EventMessage, EventRecord, NoMessages};
use crate::dumps::{
    AnalysisResult, ArchiveCandidate, ArchiveKind, ArchiveLimits, ArchivePass, ArchiveScan,
    ArchiveSource, DumpAnalysis, HASHED_START,
};
use crate::incidents::{CapturedEvent, IncidentReport, Store, StoreAccess};
use crate::tail_table::TailOptions;
use crate::utc_micros::{UtcMicros, UtcOffset};

/// A fresh directory for one test, removed first if an earlier run left it.
fn scratch(test: &str) -> PathBuf {
    let dir = env::temp_dir().join(format!("blackbox-dumps-{test}-{}", process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("an old test directory should be removable");
    }
    fs::create_dir(&dir).expect("a test directory");
    dir
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().expect("a parent")).expect("the folder");
    fs::write(path, bytes).expect("the file");
}

fn now() -> UtcMicros {
    UtcMicros::parse_utc("2026-12-01T13:00:00Z").expect("a valid time")
}

/// The folders of a machine: a minidump folder, a live kernel report folder and the error
/// report queue and archive, under `root`.
fn sources(root: &Path) -> Vec<ArchiveSource> {
    vec![
        ArchiveSource {
            kind: ArchiveKind::Minidump,
            path: root.join("Minidump"),
        },
        ArchiveSource {
            kind: ArchiveKind::LiveKernelDump,
            path: root.join("LiveKernelReports"),
        },
        ArchiveSource {
            kind: ArchiveKind::WerReport,
            path: root.join("ReportQueue"),
        },
        ArchiveSource {
            kind: ArchiveKind::WerReport,
            path: root.join("ReportArchive"),
        },
        ArchiveSource {
            kind: ArchiveKind::MemoryDump,
            path: root.join("MEMORY.DMP"),
        },
    ]
}

fn pass(store: &mut Store, root: &Path, limits: ArchiveLimits) -> ArchivePass {
    let scan = ArchiveScan::of(&sources(root), &|_| Ok(true));
    assert!(scan.problems.is_empty(), "{:?}", scan.problems);
    ArchivePass::run(
        store,
        &root.join("archive"),
        &scan.candidates,
        limits,
        now(),
        &|| false,
    )
    .expect("the pass runs")
}

/// A live kernel report's Windows Error Reporting event naming its dump and report folder.
fn live_kernel_event(dump: &Path, folder: &Path) -> CapturedEvent {
    let xml = format!(
        "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System>\
         <Provider Name='Windows Error Reporting'/><EventID>1001</EventID><Version>0</Version>\
         <Level>4</Level><TimeCreated SystemTime='2026-12-01T12:59:00Z'/>\
         <EventRecordID>7</EventRecordID><Channel>Application</Channel></System><EventData>\
         <Data Name='EventName'>LiveKernelEvent</Data><Data Name='P1'>141</Data>\
         <Data Name='AttachedFiles'>\n\\\\?\\{}\n\\\\?\\C:\\Windows\\SystemTemp\\x.xml</Data>\
         <Data Name='StorePath'>\\\\?\\{}</Data>\
         <Data Name='ReportId'>0c36d1cd-0000-4000-8000-000000000001</Data></EventData></Event>",
        dump.display(),
        folder.display()
    );
    let record = EventRecord::from_xml(&xml, EventMessage::Text("A message.".to_owned()))
        .expect("the fixture reads");
    CapturedEvent::new(record, xml, &NoMessages).expect("a captured kind")
}

#[test]
fn files_are_copied_once_by_their_contents_and_unchanged_ones_are_skipped() {
    let root = scratch("dedupe");
    write(&root.join(r"Minidump\120126-1-01.dmp"), b"first dump");
    write(&root.join(r"Minidump\120126-2-01.dmp"), b"second dump");
    write(&root.join(r"Minidump\notes.txt"), b"not a dump");
    write(
        &root.join(r"ReportQueue\Kernel_1a_abc_00000000_guid\minidump.dmp"),
        b"first dump",
    );
    write(
        &root.join(r"ReportQueue\AppCrash_app.exe_abc\Report.wer"),
        b"a program's report",
    );
    let mut store = Store::open(&root.join("blackbox.db"), StoreAccess::Write).expect("opens");
    let first = pass(&mut store, &root, ArchiveLimits::default());
    assert_eq!(first.copied.len(), 2, "two distinct contents: {first:?}");
    assert_eq!(first.duplicates, 1, "the report's copy of the first dump");
    assert!(
        root.join(r"archive\Minidump\120126-1-01.dmp").exists(),
        "copied under the folder Windows keeps it in"
    );
    assert!(
        !root
            .join(r"archive\Kernel_1a_abc_00000000_guid")
            .join("minidump.dmp")
            .exists(),
        "the duplicate's copy is removed"
    );
    assert!(
        root.join(r"Minidump\120126-1-01.dmp").exists(),
        "Windows' file stays"
    );
    let again = pass(&mut store, &root, ArchiveLimits::default());
    assert_eq!(again.unchanged, 3, "nothing is read twice: {again:?}");
    assert!(again.copied.is_empty(), "nothing copied again");
    drop(store);
    fs::remove_dir_all(&root).expect("the test directory should be removable");
}

#[test]
fn a_rewritten_report_that_moves_keeps_every_stored_copy() {
    let root = scratch("rewritten");
    let queued = root.join(r"ReportQueue\Kernel_141_abc\Report.wer");
    let moved = root.join(r"ReportArchive\Kernel_141_abc\Report.wer");
    let mut store = Store::open(&root.join("blackbox.db"), StoreAccess::Write).expect("opens");
    write(&queued, b"the first report");
    pass(&mut store, &root, ArchiveLimits::default());
    write(&queued, b"the report rewritten");
    let rewritten = pass(&mut store, &root, ArchiveLimits::default());
    assert_eq!(rewritten.copied.len(), 1, "new contents: {rewritten:?}");
    fs::create_dir_all(moved.parent().expect("a parent")).expect("the folder");
    fs::rename(&queued, &moved).expect("moves");
    fs::remove_dir(queued.parent().expect("a parent")).expect("the old folder empties");
    let file = File::options().write(true).open(&moved).expect("opens");
    file.set_modified(UNIX_EPOCH + Duration::from_secs(1_900_000_000))
        .expect("sets the time");
    drop(file);
    let after = pass(&mut store, &root, ArchiveLimits::default());
    assert_eq!(
        after.duplicates, 1,
        "the moved report's contents are held: {after:?}"
    );
    let stored = store.copies_over_budget(0).expect("lists every copy");
    assert_eq!(stored.len(), 2, "both contents keep a copy: {stored:?}");
    for copy in &stored {
        assert!(
            root.join("archive").join(&copy.stored).exists(),
            "{} has its file",
            copy.stored
        );
    }
    drop(store);
    fs::remove_dir_all(&root).expect("the test directory should be removable");
}

#[test]
fn the_oldest_copies_go_past_the_budget_and_keep_their_records() {
    let root = scratch("budget");
    let limits = ArchiveLimits {
        budget: 26,
        largest_copy: 1 << 20,
    };
    let mut store = Store::open(&root.join("blackbox.db"), StoreAccess::Write).expect("opens");
    for (index, name) in ["a.dmp", "b.dmp", "c.dmp"].iter().enumerate() {
        let path = root.join("Minidump").join(name);
        write(&path, format!("dump number {index}").as_bytes());
        let file = File::options().write(true).open(&path).expect("opens");
        let written =
            UNIX_EPOCH + Duration::from_secs(1_800_000_000 + u64::try_from(index).expect("small"));
        file.set_modified(written).expect("sets the time");
    }
    let done = pass(&mut store, &root, limits);
    assert_eq!(done.copied.len(), 3, "all three copied first: {done:?}");
    let evicted: Vec<&str> = done
        .evicted
        .iter()
        .map(|copy| copy.stored.as_str())
        .collect();
    assert_eq!(
        evicted,
        vec![r"Minidump\a.dmp"],
        "the newest two take 26 bytes, the third is over: the oldest goes"
    );
    assert!(
        !root.join(r"archive\Minidump\a.dmp").exists(),
        "its copy is deleted"
    );
    assert!(
        root.join(r"archive\Minidump\c.dmp").exists(),
        "the newest stays"
    );
    assert!(root.join(r"Minidump\a.dmp").exists(), "Windows' file stays");
    let again = pass(&mut store, &root, limits);
    assert!(
        again.copied.is_empty(),
        "an evicted file isn't copied again: {again:?}"
    );
    assert!(again.evicted.is_empty(), "within the budget now");
    drop(store);
    fs::remove_dir_all(&root).expect("the test directory should be removable");
}

#[test]
fn memory_dump_and_large_files_are_recorded_by_the_hash_of_their_start() {
    let root = scratch("large");
    let large = vec![7_u8; usize::try_from(HASHED_START).expect("fits") + 10];
    write(&root.join("MEMORY.DMP"), &large);
    write(
        &root.join(r"LiveKernelReports\WATCHDOG-full.dmp"),
        &[1_u8; 64],
    );
    let limits = ArchiveLimits {
        budget: 1 << 30,
        largest_copy: 32,
    };
    let mut store = Store::open(&root.join("blackbox.db"), StoreAccess::Write).expect("opens");
    let done = pass(&mut store, &root, limits);
    assert_eq!(done.recorded.len(), 2, "both recorded: {done:?}");
    assert!(done.copied.is_empty(), "neither copied");
    assert!(!root.join("archive").join("blackbox").exists(), "no copies");
    drop(store);
    fs::remove_dir_all(&root).expect("the test directory should be removable");
}

#[test]
fn a_report_event_links_its_dump_and_report_folder_to_the_incident() {
    let root = scratch("link");
    let dump = root.join(r"LiveKernelReports\WATCHDOG\WATCHDOG-20261201-1259.dmp");
    let queued = root.join(r"ReportQueue\Kernel_141_abc_00000000_0c36d1cd");
    write(&dump, b"a live dump");
    write(&queued.join("Report.wer"), b"a report");
    let mut store = Store::open(&root.join("blackbox.db"), StoreAccess::Write).expect("opens");
    let archived_folder = root.join(r"ReportArchive\Kernel_141_abc_00000000_0c36d1cd");
    let started = store
        .insert_events(
            "Application",
            &[live_kernel_event(&dump, &archived_folder)],
            None,
            now(),
        )
        .expect("stores");
    let incident = started[0];
    let done = pass(&mut store, &root, ArchiveLimits::default());
    assert_eq!(done.copied.len(), 2, "{done:?}");
    assert!(
        root.join(r"archive\WATCHDOG\WATCHDOG-20261201-1259.dmp")
            .exists(),
        "the dump's copy is in the folder Windows keeps it in"
    );
    let files = store.incident_files(incident).expect("reads");
    let kinds: Vec<ArchiveKind> = files.iter().map(|file| file.kind).collect();
    assert_eq!(
        kinds,
        vec![ArchiveKind::LiveKernelDump, ArchiveKind::WerReport],
        "the dump by its path, the report by its folder's name though it moved"
    );
    let pending = store.pending_analyses().expect("lists");
    assert_eq!(pending.len(), 1, "the dump waits for the debugger");
    let analysis = DumpAnalysis {
        bug_check_code: Some("141".to_owned()),
        failure_bucket: Some("LKD_0x141_Tdr:6_IMAGE_nvlddmkm.sys".to_owned()),
        module: Some("nvlddmkm".to_owned()),
        image_version: Some("32.0.15.6094".to_owned()),
        ..DumpAnalysis::default()
    };
    store
        .save_analysis(
            pending[0].file,
            "cdb.exe",
            &AnalysisResult::Analyzed(analysis.clone()),
            now(),
        )
        .expect("stores");
    assert!(
        store.pending_analyses().expect("lists").is_empty(),
        "analyzed"
    );
    let detail = store.detail(incident).expect("reads").expect("exists");
    assert_eq!(
        detail.files[0].analysis,
        Some(AnalysisResult::Analyzed(analysis)),
        "the analysis reads back"
    );
    assert!(
        detail.incident.fingerprint.search.ends_with(
            "LiveKernelEvent 0x141 LKD_0x141_Tdr:6_IMAGE_nvlddmkm.sys nvlddmkm 32.0.15.6094"
        ),
        "{}",
        detail.incident.fingerprint.search
    );
    assert!(
        !detail.incident.fingerprint.grouping_key.contains("module="),
        "the grouping key is the stored one: {}",
        detail.incident.fingerprint.grouping_key
    );
    let shown = IncidentReport {
        detail: &detail,
        zone: &UtcOffset::UTC,
        sample_options: &TailOptions::default(),
    }
    .to_string();
    assert!(
        shown.contains(&format!(
            "Grouping key: {}\nFrom the dump: \
             bucket=LKD_0x141_Tdr:6_IMAGE_nvlddmkm.sys|module=nvlddmkm|image_version=32.0.15.6094\n",
            detail.incident.fingerprint.grouping_key
        )),
        "{shown}"
    );
    drop(store);
    fs::remove_dir_all(&root).expect("the test directory should be removable");
}

#[test]
fn untrusted_report_folders_links_and_unreadable_folders_are_left_out() {
    let root = scratch("untrusted");
    write(
        &root.join(r"ReportQueue\Kernel_planted\big.dmp"),
        b"planted by a user",
    );
    write(
        &root.join(r"ReportQueue\Kernel_real\Report.wer"),
        b"written by Windows",
    );
    let refuse_planted = |path: &Path| -> Result<bool, String> {
        Ok(!path.display().to_string().contains("planted"))
    };
    let scan = ArchiveScan::of(&sources(&root), &refuse_planted);
    let found: Vec<&Path> = scan
        .candidates
        .iter()
        .map(|candidate| candidate.path.as_path())
        .collect();
    assert_eq!(
        found,
        vec![root.join(r"ReportQueue\Kernel_real\Report.wer").as_path()],
        "only the trusted folder's file"
    );
    assert_eq!(
        scan.untrusted,
        vec![root.join(r"ReportQueue\Kernel_planted")],
        "the planted folder is named"
    );
    let unreadable = |_: &Path| -> Result<bool, String> { Err("access is denied".to_owned()) };
    let denied = ArchiveScan::of(&sources(&root), &unreadable);
    assert!(denied.candidates.is_empty(), "nothing taken");
    assert_eq!(
        denied.problems.len(),
        2,
        "each report folder reported: {denied:?}"
    );
    fs::remove_dir_all(&root).expect("the test directory should be removable");
}

#[test]
fn a_file_that_changes_while_it_is_copied_waits_for_the_next_pass() {
    let root = scratch("growing");
    let dump = root.join(r"Minidump\120126-1-01.dmp");
    write(&dump, b"the first half");
    let scan = ArchiveScan::of(&sources(&root), &|_| Ok(true));
    write(&dump, b"the first half and the rest");
    let mut store = Store::open(&root.join("blackbox.db"), StoreAccess::Write).expect("opens");
    let cut = ArchivePass::run(
        &mut store,
        &root.join("archive"),
        &scan.candidates,
        ArchiveLimits::default(),
        now(),
        &|| false,
    )
    .expect("the pass runs");
    assert!(cut.copied.is_empty(), "{cut:?}");
    assert_eq!(cut.failures.len(), 1, "{cut:?}");
    assert!(
        cut.failures[0]
            .error
            .contains("changed while it was copied"),
        "{cut:?}"
    );
    let left: Vec<PathBuf> = fs::read_dir(root.join(r"archive\Minidump"))
        .expect("the folder")
        .map(|entry| entry.expect("an entry").path())
        .collect();
    assert!(left.is_empty(), "no copy stays: {left:?}");
    let finished = pass(&mut store, &root, ArchiveLimits::default());
    assert_eq!(finished.copied.len(), 1, "the finished file: {finished:?}");
    assert_eq!(
        fs::read(root.join(r"archive\Minidump\120126-1-01.dmp")).expect("the copy"),
        b"the first half and the rest",
        "all of it"
    );
    drop(store);
    fs::remove_dir_all(&root).expect("the test directory should be removable");
}

#[test]
fn an_unreadable_file_leaves_no_folder() {
    let root = scratch("unreadable");
    let scan = ArchiveScan {
        candidates: vec![ArchiveCandidate {
            kind: ArchiveKind::Minidump,
            path: root.join(r"Minidump\gone.dmp"),
            size: 4,
            modified: now(),
            folder: "Minidump".to_owned(),
        }],
        ..ArchiveScan::default()
    };
    let mut store = Store::open(&root.join("blackbox.db"), StoreAccess::Write).expect("opens");
    let done = ArchivePass::run(
        &mut store,
        &root.join("archive"),
        &scan.candidates,
        ArchiveLimits::default(),
        now(),
        &|| false,
    )
    .expect("the pass runs");
    assert_eq!(done.failures.len(), 1, "{done:?}");
    assert!(
        !root.join(r"archive\Minidump").exists(),
        "no empty folder for a file that didn't open"
    );
    drop(store);
    fs::remove_dir_all(&root).expect("the test directory should be removable");
}

#[test]
fn a_dump_in_an_error_report_folder_is_analyzed_too() {
    let root = scratch("report-dump");
    write(
        &root.join(r"ReportArchive\Kernel_1a_abc\memory.dmp"),
        b"the only copy of a dump",
    );
    write(
        &root.join(r"ReportArchive\Kernel_1a_abc\Report.wer"),
        b"a report",
    );
    let mut store = Store::open(&root.join("blackbox.db"), StoreAccess::Write).expect("opens");
    pass(&mut store, &root, ArchiveLimits::default());
    let pending: Vec<String> = store
        .pending_analyses()
        .expect("lists")
        .into_iter()
        .map(|dump| dump.stored)
        .collect();
    assert_eq!(
        pending,
        vec![r"Kernel_1a_abc\memory.dmp"],
        "the dump, not the report"
    );
    drop(store);
    fs::remove_dir_all(&root).expect("the test directory should be removable");
}

#[test]
fn a_partial_copy_a_crash_left_is_removed() {
    let root = scratch("partial");
    write(
        &root.join(r"archive\Minidump\a.dmp.partial"),
        b"half a dump",
    );
    let mut store = Store::open(&root.join("blackbox.db"), StoreAccess::Write).expect("opens");
    let done = pass(&mut store, &root, ArchiveLimits::default());
    assert_eq!(done, ArchivePass::default(), "nothing to archive");
    assert!(
        !root.join(r"archive\Minidump\a.dmp.partial").exists(),
        "the partial copy is gone"
    );
    drop(store);
    fs::remove_dir_all(&root).expect("the test directory should be removable");
}
