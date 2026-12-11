//! Tests for the command line of `blackbox`.

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::{env, fs, process, thread};

/// Runs the built `blackbox` with `arguments`.
fn run(arguments: &[&str]) -> Output {
    let binary = env!("CARGO_BIN_EXE_blackbox");
    Command::new(binary)
        .args(arguments)
        .env_remove("BLACKBOX_DATA_DIR")
        .output()
        .expect("the binary should start")
}

/// Runs `blackbox --data-dir <dir>` with `arguments`.
fn run_in(dir: &Path, arguments: &[&str]) -> Output {
    let dir = dir.to_str().expect("the temporary directory is UTF-8");
    let mut all = vec!["--data-dir", dir];
    all.extend_from_slice(arguments);
    run(&all)
}

/// A directory of its own for one test under the system's temporary directory, removed when
/// the test passes.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(test: &str) -> Self {
        let dir = env::temp_dir().join(format!("blackbox-{test}-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("an old scratch directory should be removable");
        }
        fs::create_dir_all(&dir).expect("the scratch directory should be creatable");
        Self(dir)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        if !thread::panicking() {
            fs::remove_dir_all(&self.0).expect("the scratch directory should be removable");
        }
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn version_prints_the_version_line_and_succeeds() {
    let output = run(&["--version"]);
    assert!(
        output.status.success(),
        "`--version` should exit 0: {output:?}"
    );
    let name = "blackbox";
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{name} {}\n", env!("CARGO_PKG_VERSION")),
        "`--version` should print the name and the version"
    );
}

#[test]
fn an_unknown_argument_fails() {
    let output = run(&["--unknown"]);
    assert_eq!(
        output.status.code(),
        Some(2),
        "an argument the program doesn't know should fail: {output:?}"
    );
}

#[test]
fn a_timed_run_stops_cleanly_and_its_samples_read_back() {
    let scratch = ScratchDir::new("timed-run");
    let recorded = run_in(&scratch.0, &["run", "--duration", "2"]);
    assert!(
        recorded.status.success(),
        "the run should succeed: {recorded:?}"
    );

    let status = run_in(&scratch.0, &["status"]);
    assert!(status.status.success(), "status should succeed: {status:?}");
    let report = stdout(&status);
    assert!(
        report.contains("Recorder:       stopped cleanly at"),
        "{report}"
    );
    assert!(report.contains("  sampler.interval"), "{report}");

    let tail = run_in(
        &scratch.0,
        &["tail", "--seconds", "1", "--channel", "sampler.interval"],
    );
    assert!(tail.status.success(), "tail should succeed: {tail:?}");
    let table = stdout(&tail);
    let lines: Vec<&str> = table.lines().collect();
    assert!(lines[0].starts_with("time"), "{table}");
    assert!(lines[0].ends_with("sampler.interval"), "{table}");
    assert!(
        lines.len() > 2,
        "samples read back after two header lines; their 100 ms pace is the recorder's unit \
         tests' to prove, since a shared CI runner may start sampling late: {table}"
    );
}

/// Starts a recorder in `dir`, waits until it logs its start, and kills it.
fn record_and_kill(dir: &Path) {
    use std::io::BufRead as _;

    let dir = dir.to_str().expect("the temporary directory is UTF-8");
    let mut child = Command::new(env!("CARGO_BIN_EXE_blackbox"))
        .args(["--data-dir", dir, "run"])
        .env_remove("BLACKBOX_DATA_DIR")
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary should start");
    let stderr = child.stderr.take().expect("stderr is piped");
    let started = BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .any(|line| line.contains("recording started"));
    assert!(started, "the recorder should log its start");
    child.kill().expect("the recorder should be killable");
    child.wait().expect("the killed recorder should be reaped");
}

#[test]
fn a_killed_recorder_reads_as_an_unclean_stop() {
    let scratch = ScratchDir::new("killed-run");
    record_and_kill(&scratch.0);

    let status = run_in(&scratch.0, &["status"]);
    assert!(status.status.success(), "status should succeed: {status:?}");
    let report = stdout(&status);
    assert!(
        report.contains("Recorder:       stopped without a clean shutdown (session 1)"),
        "{report}"
    );
}

#[test]
fn the_next_session_keeps_how_the_one_before_it_ended() {
    let scratch = ScratchDir::new("restart");
    record_and_kill(&scratch.0);
    let recorded = run_in(&scratch.0, &["run", "--duration", "1"]);
    assert!(
        recorded.status.success(),
        "the second run should succeed: {recorded:?}"
    );

    let status = run_in(&scratch.0, &["status"]);
    assert!(status.status.success(), "status should succeed: {status:?}");
    let report = stdout(&status);
    assert!(
        report.contains("Recorder:       stopped cleanly at"),
        "the second session: {report}"
    );
    assert!(report.contains("(session 2)"), "{report}");
    assert!(
        report.contains("Before that:    session 1 stopped without a clean shutdown"),
        "the killed session's verdict survives the restart, with its last sample when the kill \
         came after the first commit: {report}"
    );
}

#[test]
fn status_without_a_ring_says_how_to_start_one() {
    let scratch = ScratchDir::new("no-ring");
    let status = run_in(&scratch.0, &["status"]);
    assert_eq!(
        status.status.code(),
        Some(1),
        "no ring is an error: {status:?}"
    );
    let message = String::from_utf8_lossy(&status.stderr);
    assert!(message.contains("there is no ring at"), "{message}");
    assert!(message.contains("blackbox run"), "{message}");
}

#[test]
fn decode_reads_the_system_log_as_text_and_json() {
    let text = run(&["decode", "--since", "36500"]);
    assert!(text.status.success(), "decode should exit 0: {text:?}");
    let printed = stdout(&text);
    assert!(
        printed.contains("distinct fingerprints:") || printed.starts_with("No WHEA-Logger"),
        "a report or the empty message: {printed}"
    );
    let json = run(&["decode", "--since", "36500", "--json"]);
    assert!(
        json.status.success(),
        "decode --json should exit 0: {json:?}"
    );
    let printed = stdout(&json);
    assert!(
        printed.starts_with('[') && printed.trim_end().ends_with(']'),
        "a JSON array: {printed}"
    );
}

#[test]
fn doctor_prints_every_check_and_changes_nothing() {
    let scratch = ScratchDir::new("doctor");
    let output = run_in(&scratch.0, &["doctor"]);
    assert!(output.status.success(), "doctor should exit 0: {output:?}");
    let text = stdout(&output);
    for name in [
        "Crash dump type:",
        "Restart after a bug check:",
        "Keep MEMORY.DMP when space is low:",
        "Small dumps kept:",
        "Dump files:",
        "Page file for the dump:",
        "Crash key:",
        "blackbox service:",
        "Recorder: no ring at",
        "Debugger for dump analysis:",
        "Free space for MEMORY.DMP:",
        "Nothing was changed.",
    ] {
        assert!(
            text.contains(name),
            "the report should hold {name:?}:\n{text}"
        );
    }
    assert!(
        fs::read_dir(&scratch.0)
            .expect("the scratch directory reads")
            .next()
            .is_none(),
        "doctor writes nothing into the data directory"
    );
}

#[test]
fn analyze_refuses_a_missing_dump() {
    let scratch = ScratchDir::new("analyze-missing");
    let missing = scratch.0.join("missing.dmp");
    let output = run_in(
        &scratch.0,
        &["analyze", missing.to_str().expect("the path is UTF-8")],
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "a missing dump fails: {output:?}"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("there is no dump file at"),
        "the error names the problem: {output:?}"
    );
}
