//! Tests for the command line of `blackbox`.

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;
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

/// The visible text of a forced terminal capture on the default 80-column screen.
fn screen(output: &Output) -> String {
    assert!(
        output.status.success(),
        "the command should succeed: {output:?}"
    );
    let ansi = stdout(output);
    assert!(ansi.contains("\x1b["), "expected color: {ansi}");
    let mut parts = ansi.split("\x1b[");
    let mut visible = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (_, text) = part.split_once('m').expect("a complete style sequence");
        visible.push_str(text);
    }
    for line in visible.lines() {
        assert!(
            line.chars().count() < 80,
            "line wraps at 80 columns: {line}"
        );
    }
    visible
}

#[test]
fn the_start_page_offers_a_short_recording_and_help_lists_real_commands() {
    let start = screen(&run(&["--color", "always"]));
    assert!(
        start.contains(r"blackbox run --data-dir .\capture --duration 10"),
        "{start}"
    );
    assert!(start.contains("blackbox --help"), "{start}");
    assert!(!start.contains("error:"), "{start}");
    let help = screen(&run(&["--color=always", "--help"]));
    for command in [
        "blackbox status",
        "blackbox show <ID>",
        "blackbox doctor",
        "blackbox install",
    ] {
        assert!(help.contains(command), "{help}");
    }
    assert!(!help.contains("-worker"), "{help}");
    let incidents = screen(&run(&["incidents", "--color=always", "--help"]));
    assert!(incidents.contains("--filter <TEXT>"), "{incidents}");
    assert!(
        incidents.contains("blackbox incidents --since 7 --filter WHEA"),
        "{incidents}"
    );
    let plain = run(&["--color", "never", "--help"]);
    assert!(plain.status.success(), "{plain:?}");
    assert!(!stdout(&plain).contains('\x1b'), "plain help: {plain:?}");
    assert_eq!(
        run(&["--color", "sometimes", "status"]).status.code(),
        Some(2)
    );
    assert_eq!(run(&[]).status.code(), Some(2), "a pipe still gets usage");
    let missing = run(&["--color=always", "--data-dir", "."]);
    assert_eq!(
        missing.status.code(),
        Some(2),
        "an explicit directory needs a command"
    );
    assert!(!String::from_utf8_lossy(&missing.stderr).contains("-worker"));
}

#[test]
fn dashboard_and_preferences_are_discoverable_and_safe_in_pipes() {
    let help = stdout(&run(&["--help"]));
    for name in ["tui", "sensors", "show <ID> --samples", "tray", "update"] {
        assert!(help.contains(&format!("blackbox {name}")), "{help}");
    }
    let dashboard = run(&["tui"]);
    assert_eq!(dashboard.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&dashboard.stderr).contains("interactive terminal"));
    assert_eq!(dashboard.stdout, b"");
    for args in [
        &["tray", "unknown"][..],
        &["update", "policy", "yes"],
        &["tui", "--tab", "unknown"],
    ] {
        assert_eq!(run(args).status.code(), Some(2), "{args:?}");
    }
    let tray = stdout(&run(&["tray", "--help"]));
    assert!(tray.contains("enable") && !tray.contains("host"), "{tray}");
    let policy = stdout(&run(&["update", "policy", "--help"]));
    assert!(policy.contains("off, notify, auto"), "{policy}");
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
    let crash_key: Vec<&str> = report
        .lines()
        .filter(|line| line.starts_with("Crash key:      "))
        .collect();
    assert_eq!(crash_key.len(), 1, "one crash key line: {report}");
    let sensors = run_in(&scratch.0, &["sensors", "--channel", "SAMPLER.INTERVAL"]);
    assert!(sensors.status.success(), "{sensors:?}");
    let ranges = stdout(&sensors);
    assert!(
        ranges.contains("Minimum") && ranges.contains("Maximum"),
        "{ranges}"
    );
    assert!(
        ranges.contains("sampler.interval") && !ranges.contains("ring.commit"),
        "{ranges}"
    );
    assert!(!report.contains('\x1b'), "{report}");
    assert!(!ranges.contains('\x1b'), "{ranges}");
    let sensor_screen = screen(&run_in(
        &scratch.0,
        &["sensors", "--channel", "SAMPLER.INTERVAL", "--color=always"],
    ));
    for name in ["Latest", "Minimum", "Maximum", "sampler.interval"] {
        assert!(sensor_screen.contains(name), "{sensor_screen}");
    }
    assert!(!sensor_screen.contains("ring.commit"), "{sensor_screen}");

    let summary = screen(&run_in(&scratch.0, &["status", "--color", "always"]));
    assert!(summary.contains("Stopped cleanly"), "{summary}");
    assert!(summary.contains("\n  Crash key  "), "{summary}");
    assert!(summary.contains("sampler interval"), "{summary}");
    assert!(summary.contains("blackbox status --all"), "{summary}");
    assert!(summary.contains("--data-dir"), "{summary}");
    let all = screen(&run_in(&scratch.0, &["--color=always", "status", "--all"]));
    assert!(
        all.contains("sampler.interval") && all.contains("ring.commit"),
        "{all}"
    );
    let missing = screen(&run_in(
        &scratch.0,
        &["tail", "--channel", "no.such.sensor", "--color=always"],
    ));
    assert!(missing.contains("No channels match"), "{missing}");
    assert!(missing.contains("blackbox status --all"), "{missing}");
    assert!(missing.contains("--data-dir"), "{missing}");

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
    check_damaged_catalog(&scratch.0);
}

/// The catalog starts after the two header blocks. Corrupt it only in the test ring.
fn check_damaged_catalog(dir: &Path) {
    use std::fs::OpenOptions;
    use std::io::{Read as _, Seek as _, SeekFrom, Write as _};

    use blackbox_core::BLOCK_SIZE;

    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("ring.bin"))
        .expect("open the finished test ring");
    let offset = u64::try_from(2 * BLOCK_SIZE).expect("block offset fits in a u64");
    file.seek(SeekFrom::Start(offset))
        .expect("seek to the catalog");
    let mut byte = [0];
    file.read_exact(&mut byte).expect("read the catalog byte");
    file.seek(SeekFrom::Start(offset))
        .expect("return to the catalog");
    file.write_all(&[!byte[0]])
        .expect("alter the catalog checksum");
    drop(file);
    let recovery = screen(&run_in(dir, &["status", "--color=always"]));
    assert!(
        recovery.contains("blackbox tail --all --data-dir"),
        "{recovery}"
    );
    assert!(
        recovery.contains(&dir.to_string_lossy().replace('\'', "''")),
        "{recovery}"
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

const ARCHIVED_VRM: &str = "board.hwinfo.asus_nuvoton_nct6798d.vrm_mos.42.2.3.temperature";

fn save_incident_with_board_sensors(dir: &Path) -> String {
    use blackbox_core::incidents::{BootPass, Store, StoreAccess};
    use blackbox_core::{
        Catalog, Channel, MonoNanos, Prominence, Sample, SampleFrame, SampleReading, SessionEnd,
        Unit, UtcMicros,
    };

    let mut store = Store::open(&dir.join("blackbox.db"), StoreAccess::Write).expect("open");
    let last = UtcMicros::from_micros(1_000_000);
    let incidents = store
        .classify_boots(&BootPass {
            recording: Some(SessionEnd::Unclean {
                last_alive: Some(last),
            }),
            current_boot: Some(UtcMicros::from_micros(0)),
            now: UtcMicros::from_micros(2_000_000),
        })
        .expect("a recorder stopped");
    let mut catalog = Catalog {
        channels: (0..5)
            .map(|pin| {
                Channel::new(
                    &format!("board.0.voltage.{pin}"),
                    Unit::Volts,
                    "board",
                    Prominence::Summary,
                )
            })
            .collect(),
        sources: Vec::new(),
    };
    catalog.channels.extend([
        Channel::new(ARCHIVED_VRM, Unit::Celsius, "hwinfo", Prominence::Detail),
        Channel::new("board.0.fan.1", Unit::Rpm, "board", Prominence::Detail),
    ]);
    let frame = SampleFrame {
        seq: 1,
        session: 1,
        sample: Sample {
            mono: MonoNanos::ZERO,
            utc: last,
            readings: catalog
                .channels
                .iter()
                .map(|channel| SampleReading {
                    channel: channel.id,
                    value: match channel.key.as_str() {
                        ARCHIVED_VRM => 64.5,
                        "board.0.fan.1" => 1450.0,
                        _ => 1.234,
                    },
                    age_ms: 0,
                })
                .collect(),
        },
    };
    let id = incidents[0];
    let mut previous = frame.clone();
    previous.seq = 0;
    previous.sample.utc = last.minus(Duration::from_millis(100));
    store
        .attach_samples(id, Some(&catalog), &[previous, frame])
        .expect("attached");
    id.to_string()
}

#[test]
fn incident_filters_work_with_dates_and_keep_the_plain_list_format() {
    let scratch = ScratchDir::new("filter");
    let id = save_incident_with_board_sensors(&scratch.0);
    let all = run_in(&scratch.0, &["incidents"]);
    assert!(
        all.status.success() && stdout(&all).starts_with(&format!("#{id} ")),
        "{all:?}"
    );
    for query in [id.as_str(), "ORDER_STOP", "Windows KEPT"] {
        let matched = run_in(&scratch.0, &["incidents", "--filter", query]);
        assert!(matched.status.success(), "{matched:?}");
        assert_eq!(matched.stdout, all.stdout, "{query}");
    }
    let missing = screen(&run_in(
        &scratch.0,
        &["incidents", "--filter", "absent", "--color=always"],
    ));
    assert!(missing.contains("No incidents match"), "{missing}");
    assert!(!missing.contains("blackbox show"), "{missing}");
    let old = run_in(&scratch.0, &["incidents", "--filter", &id, "--since", "1"]);
    assert!(old.status.success(), "{old:?}");
    assert_eq!(
        stdout(&old),
        "No incidents match this filter in the last day.\n",
        "{old:?}"
    );
    assert_eq!(
        run(&["incidents", "--filter"]).status.code(),
        Some(2),
        "missing filter text"
    );
}

#[test]
fn samples_keep_frames_inside_one_second_without_the_incident_report() {
    let scratch = ScratchDir::new("timeline");
    let id = save_incident_with_board_sensors(&scratch.0);
    let timeline = run_in(
        &scratch.0,
        &["show", &id, "--samples", "--channel", ARCHIVED_VRM],
    );
    assert!(timeline.status.success(), "{timeline:?}");
    let text = stdout(&timeline);
    assert!(
        text.starts_with("time") && text.contains(ARCHIVED_VRM),
        "{text}"
    );
    assert_eq!(text.matches("64.5").count(), 2, "{text}");
    assert!(!text.contains("board.0.voltage"), "{text}");
}

#[test]
fn an_incident_with_many_sensors_repeats_the_times_for_each_group() {
    let scratch = ScratchDir::new("user's files");
    let id = save_incident_with_board_sensors(&scratch.0);
    let overview = screen(&run_in(&scratch.0, &["incidents", "--color=always"]));
    let quoted = scratch.0.to_string_lossy().replace('\'', "''");
    assert!(
        overview.contains("--data-dir") && overview.contains(&format!("'{quoted}'")),
        "{overview}"
    );
    assert!(
        overview.contains(&format!("blackbox show {id}")),
        "{overview}"
    );
    let shown = screen(&run_in(&scratch.0, &["show", &id, "--color=always"]));
    assert_eq!(shown.matches("time  ").count(), 2, "{shown}");
    assert_eq!(shown.matches("1.234").count(), 5, "{shown}");
    assert!(!shown.contains(ARCHIVED_VRM), "{shown}");
    assert!(!shown.contains("board.0.fan.1"), "{shown}");
}

#[test]
fn show_selects_archived_board_channels_without_a_ring() {
    let scratch = ScratchDir::new("archived-board");
    let id = save_incident_with_board_sensors(&scratch.0);
    let selected = screen(&run_in(
        &scratch.0,
        &[
            "show",
            &id,
            "--channel",
            "vrm",
            "--channel",
            "fan",
            "--color=always",
        ],
    ));
    assert!(
        selected.contains(ARCHIVED_VRM) && selected.contains("64.5"),
        "{selected}"
    );
    assert!(
        selected.contains("board.0.fan.1") && selected.contains("1450"),
        "{selected}"
    );
    assert!(!selected.contains("board.0.voltage"), "{selected}");
    assert_eq!(selected.matches("time  ").count(), 2, "{selected}");

    let all = run_in(&scratch.0, &["show", &id, "--all"]);
    assert!(all.status.success(), "{all:?}");
    let all = stdout(&all);
    assert!(
        all.contains(ARCHIVED_VRM) && all.contains("board.0.fan.1"),
        "{all}"
    );
    assert_eq!(all.matches("1.234").count(), 5, "{all}");

    let missing = run_in(&scratch.0, &["show", &id, "--channel", "no.such.sensor"]);
    assert!(missing.status.success(), "{missing:?}");
    let missing = stdout(&missing);
    assert!(missing.contains("No channels match"), "{missing}");
    assert!(!missing.contains("\ntime "), "{missing}");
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
    let capture = run(&["decode", "--json", "--since", "1", "--color", "always"]);
    assert!(capture.status.success(), "{capture:?}");
    let json = stdout(&capture);
    assert!(
        json.starts_with('[') && json.trim_end().ends_with(']'),
        "{json}"
    );
    assert!(!json.contains('\x1b'), "JSON must have no color: {json}");
}

#[test]
fn motherboard_probe_honors_settings_without_recording() {
    let scratch = ScratchDir::new("probe");
    let settings = scratch.0.join("blackbox.conf");
    fs::write(&settings, "board = off\n").expect("a settings file");
    let probe = run_in(&scratch.0, &["doctor", "--probe"]);
    assert!(probe.status.success(), "{probe:?}");
    assert!(stdout(&probe).contains("board = off"));
    assert!(stdout(&probe).contains("No live motherboard readings"));
    assert!(!stdout(&probe).contains('\u{1b}'));
    for action in ["--fix", "--undo", "--all"] {
        assert_eq!(
            run_in(&scratch.0, &["doctor", "--probe", action])
                .status
                .code(),
            Some(2)
        );
    }
    fs::write(&settings, "board = unknown").expect("a bad setting");
    let invalid = run_in(&scratch.0, &["doctor", "--probe"]);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("invalid `board`"));
    assert_eq!(fs::read_dir(&scratch.0).expect("test folder").count(), 1);
}

#[test]
fn doctor_prints_every_check_and_changes_nothing() {
    let scratch = ScratchDir::new("doctor");
    let output = run_in(&scratch.0, &["doctor"]);
    assert!(output.status.success(), "doctor should exit 0: {output:?}");
    let text = stdout(&output);
    for name in [
        "Crash dump type:",
        "Keep MEMORY.DMP when space is low:",
        "Small dumps kept:",
        "Room for the dump:",
        "Last crash dump: no bug check recorded yet",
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
    let summary = screen(&run_in(&scratch.0, &["doctor", "--color=always"]));
    assert!(summary.contains("Recorder: no ring at"), "{summary}");
    assert!(summary.contains("Nothing was changed."), "{summary}");
    assert!(summary.contains("blackbox doctor --all"), "{summary}");
    let full = screen(&run_in(&scratch.0, &["doctor", "--color=always", "--all"]));
    assert!(
        full.contains("Nothing has recorded into this data directory."),
        "{full}"
    );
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
