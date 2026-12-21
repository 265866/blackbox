use std::error::Error;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;
use std::{env, io};

use blackbox_core::doctor::{CrashCombination, CrashKeyFix};
use blackbox_core::{AgeDisplay, TailColumns};
use clap::builder::{PathBufValueParser, RangedI64ValueParser, RangedU64ValueParser};
use clap::error::ErrorKind;
use clap::parser::ValueSource;
use clap::{Arg, ArgAction, ArgMatches, Command};

use crate::status_view::StatusView;
use crate::tray_action::TrayAction;
use crate::tui::Tab;
use crate::updates::{self, Policy};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpdateAction {
    Check,
    Install,
    Policy(Option<Policy>),
}

/// How `blackbox decode` prints what it decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DecodeOutput {
    /// A summary and fingerprint per event, then the distinct fingerprints.
    Text,
    /// The decoded evidence of each event as a JSON array, without the raw records.
    Json,
}

/// What `blackbox doctor` does after its checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DoctorAction {
    /// Take one live sample of the motherboard sources.
    Probe,
    /// Only check and print.
    Check,
    /// Include full explanations and manual fixes for every check.
    Explain,
    /// Apply the registry changes the checks recommend.
    Fix {
        /// Whether to turn on the default crash key when none is configured, or set a named one.
        crash_key: CrashKeyFix,
        /// Whether to ask before changing anything.
        confirm: Confirm,
    },
    /// Put back the values an earlier `--fix` replaced.
    Undo,
}

/// Whether `doctor --fix` asks on the console before it changes anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Confirm {
    /// Ask, and change nothing unless the answer is yes.
    Ask,
    /// Don't ask: `--yes`.
    Assume,
}

impl UpdateAction {
    pub(crate) fn run(self) -> Result<(), Box<dyn Error>> {
        use std::io::Write as _;

        let message = match self {
            Self::Check => updates::check()?.to_string(),
            Self::Install => updates::install()?.to_string(),
            Self::Policy(mode) => {
                if let Some(mode) = mode {
                    updates::set_policy(mode)?;
                }
                format!("Startup updates: {}", updates::policy()?)
            }
        };
        writeln!(io::stdout().lock(), "{message}")?;
        Ok(())
    }
}
/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Invocation {
    Dashboard {
        data_dir: Option<PathBuf>,
        tab: Tab,
        color: bool,
    },
    Sensors {
        data_dir: Option<PathBuf>,
        filter: String,
    },
    Update(UpdateAction),
    Tray(TrayAction),
    /// Record in the foreground until Ctrl+C or the duration ends.
    Run {
        data_dir: Option<PathBuf>,
        duration: Option<Duration>,
    },
    /// Run as the Windows service.
    Service,
    /// Read CPU registers through `PawnIO` for the recorder that started this process.
    PawnioWorker,
    /// Read motherboard sensors for the recorder that started this process.
    BoardWorker,
    /// Register and start the service.
    Install,
    /// Stop and remove the service.
    Uninstall,
    /// Show the ring's state.
    Status {
        data_dir: Option<PathBuf>,
        view: StatusView,
    },
    /// Decode the crash evidence in the event log.
    Decode {
        since: Option<Duration>,
        output: DecodeOutput,
    },
    /// List the incidents.
    Incidents {
        data_dir: Option<PathBuf>,
        since: Option<Duration>,
        filter: Option<String>,
    },
    /// Show one incident in full.
    Show {
        data_dir: Option<PathBuf>,
        id: i64,
        samples: bool,
        columns: TailColumns,
    },
    /// Check whether a crash will leave evidence, and fix the dump settings.
    Doctor {
        data_dir: Option<PathBuf>,
        action: DoctorAction,
    },
    /// Run the debugger's analysis on a dump.
    Analyze {
        data_dir: Option<PathBuf>,
        dump: PathBuf,
    },
    /// Show recent samples.
    Tail {
        data_dir: Option<PathBuf>,
        seconds: u64,
        columns: TailColumns,
        ages: AgeDisplay,
    },
}

impl Invocation {
    /// The invocation `arguments` ask for, the program name first.
    ///
    /// # Errors
    ///
    /// Returns clap's error for a usage mistake, `--help` or `--version`, which the caller
    /// prints and exits with.
    pub(crate) fn parse(arguments: Vec<OsString>) -> Result<Self, clap::Error> {
        let matches = command().try_get_matches_from(arguments)?;
        let data_dir = matches.get_one::<PathBuf>("data-dir").cloned();
        Ok(match matches.subcommand() {
            Some(("tui", options)) => Self::Dashboard {
                data_dir,
                color: match options.get_one::<String>("color").map(String::as_str) {
                    Some("never") => false,
                    Some("always") => true,
                    _ => env::var_os("NO_COLOR").is_none_or(|s| s.is_empty()),
                },
                tab: match options.get_one::<String>("tab").map(String::as_str) {
                    Some("sensors") => Tab::Sensors,
                    Some("incidents") => Tab::Incidents,
                    Some("doctor") => Tab::Doctor,
                    Some("settings") => Tab::Settings,
                    _ => Tab::Overview,
                },
            },
            Some(("sensors", options)) => Self::Sensors {
                data_dir,
                filter: options
                    .get_one::<String>("channel")
                    .cloned()
                    .unwrap_or_default(),
            },
            Some((name @ ("tray" | "update"), options)) => preferences(name, options),
            Some(("run", run)) => Self::Run {
                data_dir,
                duration: run
                    .get_one::<u64>("duration")
                    .map(|&seconds| Duration::from_secs(seconds)),
            },
            Some(("service", _)) => Self::Service,
            Some(("pawnio-worker", _)) => Self::PawnioWorker,
            Some(("board-worker", _)) => Self::BoardWorker,
            Some(("install", _)) => Self::Install,
            Some(("uninstall", _)) => Self::Uninstall,
            Some(("status", status)) => Self::Status {
                data_dir,
                view: if status.get_flag("all") {
                    StatusView::All
                } else {
                    StatusView::Summary
                },
            },
            Some(("decode", decode)) => Self::Decode {
                since: decode
                    .get_one::<u64>("since")
                    .map(|&days| Duration::from_hours(days * 24)),
                output: if decode.get_flag("json") {
                    DecodeOutput::Json
                } else {
                    DecodeOutput::Text
                },
            },
            Some(("incidents", incidents)) => Self::Incidents {
                data_dir,
                filter: incidents.get_one::<String>("filter").cloned(),
                since: incidents
                    .get_one::<u64>("since")
                    .map(|&days| Duration::from_hours(days * 24)),
            },
            Some(("show", show)) => Self::Show {
                data_dir,
                samples: show.get_flag("samples"),
                id: show.get_one::<i64>("id").copied().unwrap_or(0),
                columns: sample_columns(show),
            },
            Some(("doctor", doctor)) => Self::Doctor {
                data_dir,
                action: doctor_action(doctor),
            },
            Some(("analyze", analyze)) => Self::Analyze {
                data_dir,
                dump: analyze
                    .get_one::<PathBuf>("dump")
                    .cloned()
                    .unwrap_or_default(),
            },
            Some(("tail", tail)) => Self::Tail {
                data_dir,
                seconds: tail.get_one::<u64>("seconds").copied().unwrap_or(5),
                columns: sample_columns(tail),
                ages: if tail.get_flag("ages") {
                    AgeDisplay::Show
                } else {
                    AgeDisplay::Hide
                },
            },
            _ => {
                let kind = if matches.value_source("data-dir") == Some(ValueSource::CommandLine) {
                    ErrorKind::MissingRequiredArgument
                } else {
                    ErrorKind::MissingSubcommand
                };
                return Err(command().error(kind, "a command is required"));
            }
        })
    }
}

fn preferences(name: &str, options: &ArgMatches) -> Invocation {
    if name == "tray" {
        Invocation::Tray(match options.subcommand_name() {
            Some("enable") => TrayAction::Enable,
            Some("disable") => TrayAction::Disable,
            Some("status") => TrayAction::Status,
            Some("stop") => TrayAction::Stop,
            Some("host") => TrayAction::Host,
            _ => TrayAction::Start,
        })
    } else {
        Invocation::Update(match options.subcommand() {
            Some(("install", _)) => UpdateAction::Install,
            Some(("policy", args)) => {
                UpdateAction::Policy(match args.get_one::<String>("mode").map(String::as_str) {
                    Some("off") => Some(Policy::Off),
                    Some("notify") => Some(Policy::Notify),
                    Some("auto") => Some(Policy::Auto),
                    _ => None,
                })
            }
            _ => UpdateAction::Check,
        })
    }
}
fn doctor_action(doctor: &ArgMatches) -> DoctorAction {
    if doctor.get_flag("probe") {
        return DoctorAction::Probe;
    }
    if doctor.get_flag("all") {
        return DoctorAction::Explain;
    }
    if doctor.get_flag("undo") {
        return DoctorAction::Undo;
    }
    if !doctor.get_flag("fix") {
        return DoctorAction::Check;
    }
    DoctorAction::Fix {
        crash_key: match doctor.get_one::<CrashCombination>("crash-key") {
            Some(&combination) => CrashKeyFix::Set(combination),
            None if doctor.value_source("crash-key") == Some(ValueSource::CommandLine) => {
                CrashKeyFix::EnableDefault
            }
            None => CrashKeyFix::Leave,
        },
        confirm: if doctor.get_flag("yes") {
            Confirm::Assume
        } else {
            Confirm::Ask
        },
    }
}

fn sample_columns(matches: &ArgMatches) -> TailColumns {
    if matches.get_flag("all") {
        return TailColumns::All;
    }
    match matches.get_many::<String>("channel") {
        Some(patterns) => TailColumns::Matching(patterns.cloned().collect()),
        None => TailColumns::Summary,
    }
}

fn channel_args() -> [Arg; 2] {
    [
        Arg::new("channel")
            .long("channel")
            .value_name("TEXT")
            .action(ArgAction::Append)
            .conflicts_with("all")
            .help("Show channels whose key contains TEXT. Repeat for more matches"),
        Arg::new("all")
            .long("all")
            .action(ArgAction::SetTrue)
            .help("Show every channel"),
    ]
}

fn tail_command() -> Command {
    Command::new("tail")
        .about("Print the newest samples in the ring as a table")
        .after_help(
            "Examples:
  blackbox tail --seconds 10
  blackbox tail --channel cpu.package --channel gpu --ages",
        )
        .arg(
            Arg::new("seconds")
                .long("seconds")
                .value_name("N")
                .value_parser(RangedU64ValueParser::<u64>::new().range(1..=3600))
                .default_value("5")
                .help("How far back from the newest sample to print"),
        )
        .args(channel_args())
        .arg(
            Arg::new("ages")
                .long("ages")
                .action(ArgAction::SetTrue)
                .help("Show how long ago each value last changed"),
        )
}

fn dashboard_commands() -> [Command; 4] {
    [
        Command::new("tui")
            .about("Open the interactive dashboard (default in a terminal)")
            .arg(
                Arg::new("tab")
                    .long("tab")
                    .value_parser(["overview", "sensors", "incidents", "doctor", "settings"])
                    .help("Open this view"),
            ),
        Command::new("sensors")
            .about("Show latest, minimum and maximum sensor readings over the last 30 seconds")
            .arg(
                Arg::new("channel")
                    .long("channel")
                    .value_name("TEXT")
                    .help("Filter channel keys, ignoring case"),
            ),
        Command::new("tray")
            .about("Manage the notification area icon for this user (default: start)")
            .subcommand(Command::new("start").about("Show the icon now"))
            .subcommand(Command::new("stop").about("Hide the icon until started again"))
            .subcommand(Command::new("enable").about("Show the icon now and at sign-in"))
            .subcommand(Command::new("disable").about("Hide the icon and turn off sign-in startup"))
            .subcommand(Command::new("status").about("Show icon and sign-in settings"))
            .subcommand(Command::new("host").hide(true)),
        Command::new("update")
            .about("Check for a stable release or manage updates for this user (default: check)")
            .subcommand(Command::new("check").about("Ask GitHub for the latest stable release"))
            .subcommand(Command::new("install").about("Verify and run the latest setup if newer"))
            .subcommand(
                Command::new("policy")
                    .about("Show or set startup updates")
                    .arg(
                        Arg::new("mode")
                            .value_parser(["off", "notify", "auto"])
                            .help(
                                "Skip checks, notify only, or install verified updates at startup",
                            ),
                    ),
            ),
    ]
}
/// The command-line parser.
fn command() -> Command {
    let data_dir = Arg::new("data-dir")
        .long("data-dir")
        .global(true)
        .env("BLACKBOX_DATA_DIR")
        .value_name("PATH")
        .value_parser(PathBufValueParser::new())
        .hide_env_values(true)
        .help(r"Recording directory [default: %ProgramData%\blackbox]");
    let run = Command::new("run")
        .about("Record in the foreground until Ctrl+C")
        .after_help(
            r"Writing to the service directory requires an administrator prompt.
Try a short recording in a folder you can write to:
  blackbox run --data-dir .\capture --duration 10
  blackbox status --data-dir .\capture",
        )
        .arg(
            Arg::new("duration")
                .long("duration")
                .value_name("SECONDS")
                .value_parser(RangedU64ValueParser::<u64>::new().range(1..))
                .help("Stop cleanly after this many seconds"),
        );
    let decode = Command::new("decode")
        .about(
            "Decode the WHEA hardware errors, bug checks and unexpected restarts in the System \
             log, each with a fingerprint to search for",
        )
        .arg(
            Arg::new("since")
                .long("since")
                .value_name("DAYS")
                .value_parser(RangedU64ValueParser::<u64>::new().range(1..=36_500))
                .help("Read only the events of the last DAYS days [default: the whole log]"),
        )
        .arg(
            Arg::new("json")
                .long("json")
                .action(ArgAction::SetTrue)
                .help("Print the decoded evidence as JSON"),
        );
    Command::new("blackbox")
        .bin_name("blackbox")
        .version(env!("CARGO_PKG_VERSION"))
        .help_template(HELP_PAGE)
        .arg_required_else_help(true)
        .arg(data_dir)
        .arg(
            Arg::new("color")
                .global(true)
                .long("color")
                .value_name("WHEN")
                .value_parser(["auto", "always", "never"])
                .default_value("auto")
                .help("Use terminal colors"),
        )
        .subcommands(dashboard_commands())
        .subcommand(run)
        .subcommand(
            Command::new("service")
                .about("Run as the Windows service; the service control manager starts this"),
        )
        .subcommand(
            Command::new("install")
                .about("Register the recorder as a service that starts with Windows (elevated)"),
        )
        .subcommand(Command::new("uninstall").about("Stop and remove the service (elevated)"))
        .subcommand(
            Command::new("pawnio-worker")
                .hide(true)
                .about("Read CPU registers through PawnIO for the recorder that started it"),
        )
        .subcommand(Command::new("board-worker").hide(true))
        .subcommand(
            Command::new("status")
                .about("Show recorder health, recent sensor readings and sources")
                .arg(
                    Arg::new("all")
                        .long("all")
                        .action(ArgAction::SetTrue)
                        .help("Show every channel key, its source and source details"),
                )
                .after_help(
                    "Explore a channel:
  blackbox status --all
  blackbox tail --channel sampler.interval --ages",
                ),
        )
        .subcommand(tail_command())
        .subcommand(decode)
        .subcommand(incidents_command())
        .subcommand(show_command())
        .subcommand(doctor_command())
        .subcommand(analyze_command())
        .mut_subcommands(|command| command.next_line_help(true))
}

const HELP_PAGE: &str = r"  blackbox  {version}    Windows crash recorder
  See the last seconds before a crash, freeze or power loss.

  Usage: blackbox [OPTIONS] [COMMAND]

  Dashboard
    blackbox tui                  Live dashboard (default in a terminal)
    blackbox sensors              Latest readings and ranges over 30 seconds
    blackbox tray                 Show tray icon. Use tray enable for sign-in
    blackbox update               Check for updates. See update policy --help

  Check this PC
    blackbox status               Recorder health and latest sensor readings
    blackbox tail                 Recent samples, 100 ms apart
    blackbox doctor               Check dump settings, recording and drivers
    blackbox doctor --probe       Read motherboard sensors now

  Investigate a crash
    blackbox incidents            List oldest first. Search with --filter TEXT
    blackbox show <ID>            Inspect one incident and its evidence
    blackbox show <ID> --samples  Read every saved sample before an incident
    blackbox decode               Decode hardware errors and restarts
    blackbox analyze <DUMP>       Analyze a dump with WinDbg

  Record
    blackbox run                  Record until Ctrl+C
    blackbox install              Start at boot as a service (administrator)
    blackbox uninstall            Stop and remove the service (administrator)
    blackbox service              Entry point for Windows Service Control

  Try a 10-second recording
    blackbox run --data-dir .\capture --duration 10
    blackbox status --data-dir .\capture

  Options
    --data-dir <PATH>             Folder for recordings (env BLACKBOX_DATA_DIR)
    --color <WHEN>                auto (default), always or never
    -h, --help                    Help for a command, e.g. blackbox tail --help
    -V, --version                 Print version
";

/// The `incidents` command.
fn incidents_command() -> Command {
    Command::new("incidents")
        .about(
            "List the crashes, freezes, sudden resets and other failures the recorder found, \
             oldest first",
        )
        .arg(
            Arg::new("since")
                .long("since")
                .value_name("DAYS")
                .value_parser(RangedU64ValueParser::<u64>::new().range(1..=36_500))
                .help("How many days to search [default: all incidents]"),
        )
        .arg(
            Arg::new("filter")
                .long("filter")
                .value_name("TEXT")
                .help("Match part of the ID, class, summary or fingerprint, ignoring case"),
        )
        .after_help(
            "Examples:
  blackbox incidents --since 7 --filter WHEA
  blackbox incidents --filter \"bug check\"
  blackbox show 12",
        )
}

/// The `show` command.
fn show_command() -> Command {
    Command::new("show")
        .about(
            "Show one incident in full: why it got its class, its events, what changed since \
             the one before, and the samples before it",
        )
        .arg(
            Arg::new("id")
                .value_name("ID")
                .required(true)
                .value_parser(RangedI64ValueParser::<i64>::new().range(1..))
                .help("The incident's number, as `blackbox incidents` lists it"),
        )
        .arg(
            Arg::new("samples")
                .long("samples")
                .action(ArgAction::SetTrue)
                .help("Print just the complete saved timeline at its original resolution"),
        )
        .args(channel_args())
        .after_help(
            "The sample table shows summary channels by default.
  blackbox show 12 --channel board.
  blackbox show 12 --all",
        )
}

/// The `doctor` command.
fn doctor_command() -> Command {
    Command::new("doctor")
        .about(
            "Check whether a crash or freeze will leave evidence: the dump settings, page file, \
             crash key, service, recorder and debugger",
        )
        .arg(
            Arg::new("probe")
                .long("probe")
                .action(ArgAction::SetTrue)
                .conflicts_with_all(["all", "fix", "undo"])
                .help(
                    "Read motherboard voltages, temperatures and fan speeds once without recording",
                ),
        )
        .arg(
            Arg::new("all")
                .long("all")
                .action(ArgAction::SetTrue)
                .conflicts_with_all(["fix", "undo"])
                .help("Include every explanation and manual fix"),
        )
        .arg(
            Arg::new("fix")
                .long("fix")
                .action(ArgAction::SetTrue)
                .conflicts_with("undo")
                .help(
                    "Apply the dump settings the checks recommend, after showing each change \
                     (elevated)",
                ),
        )
        .arg(
            Arg::new("crash-key")
                .long("crash-key")
                .value_name("COMBO")
                .num_args(0..=1)
                .value_parser(|text: &str| text.parse::<CrashCombination>())
                .requires("fix")
                .help(
                    "With --fix, turn on right Ctrl + Scroll Lock as the crash key when none is \
                     configured, or set COMBO, such as right-ctrl+backspace, for USB and PS/2 \
                     keyboards: modifiers (right-shift, right-ctrl, right-alt, left-shift, \
                     left-ctrl, left-alt) and then one key, joined by +",
                ),
        )
        .arg(
            Arg::new("yes")
                .long("yes")
                .action(ArgAction::SetTrue)
                .requires("fix")
                .help("With --fix, don't ask before changing anything"),
        )
        .arg(
            Arg::new("undo")
                .long("undo")
                .action(ArgAction::SetTrue)
                .help("Put back the values the last --fix replaced (elevated)"),
        )
}

/// The `analyze` command.
fn analyze_command() -> Command {
    Command::new("analyze")
        .about("Run the debugger's !analyze -v on a dump and print what names the failure")
        .arg(
            Arg::new("dump")
                .value_name("DUMP")
                .required(true)
                .value_parser(PathBufValueParser::new())
                .help("The dump file, such as a small dump from C:\\Windows\\Minidump"),
        )
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::time::Duration;

    use blackbox_core::{AgeDisplay, TailColumns};

    use blackbox_core::doctor::{CrashCombination, CrashKeyFix};
    use clap::error::ErrorKind;

    use super::{Confirm, DecodeOutput, DoctorAction, Invocation};

    fn parse(arguments: &[&str]) -> Result<Invocation, clap::Error> {
        let arguments: Vec<OsString> = ["blackbox"]
            .iter()
            .chain(arguments)
            .map(OsString::from)
            .collect();
        Invocation::parse(arguments)
    }

    #[test]
    fn the_data_directory_goes_before_or_after_the_command() {
        let expected = Invocation::Run {
            data_dir: Some(PathBuf::from(r"C:\data")),
            duration: Some(Duration::from_secs(60)),
        };
        assert_eq!(
            parse(&["--data-dir", r"C:\data", "run", "--duration", "60"]).expect("valid"),
            expected,
            "before"
        );
        assert_eq!(
            parse(&["run", "--duration", "60", "--data-dir", r"C:\data"]).expect("valid"),
            expected,
            "after"
        );
    }

    #[test]
    fn tail_defaults_to_five_seconds_of_summary_channels() {
        assert_eq!(
            parse(&["tail"]).expect("valid"),
            Invocation::Tail {
                data_dir: None,
                seconds: 5,
                columns: TailColumns::Summary,
                ages: AgeDisplay::Hide,
            },
            "defaults"
        );
        assert_eq!(
            parse(&["tail", "--channel", "gpu", "--channel", "nvme", "--ages"]).expect("valid"),
            Invocation::Tail {
                data_dir: None,
                seconds: 5,
                columns: TailColumns::Matching(vec!["gpu".to_owned(), "nvme".to_owned()]),
                ages: AgeDisplay::Show,
            },
            "two patterns and ages"
        );
    }

    #[test]
    fn decode_reads_days_and_the_output_form() {
        assert_eq!(
            parse(&["decode"]).expect("valid"),
            Invocation::Decode {
                since: None,
                output: DecodeOutput::Text,
            },
            "the whole log as text"
        );
        assert_eq!(
            parse(&["decode", "--since", "60", "--json"]).expect("valid"),
            Invocation::Decode {
                since: Some(Duration::from_hours(60 * 24)),
                output: DecodeOutput::Json,
            },
            "60 days as JSON"
        );
        assert!(parse(&["decode", "--since", "0"]).is_err(), "zero days");
    }

    #[test]
    fn incidents_reads_days_and_show_an_incident_number() {
        assert_eq!(
            parse(&["incidents", "--since", "60"]).expect("valid"),
            Invocation::Incidents {
                data_dir: None,
                since: Some(Duration::from_hours(60 * 24)),
                filter: None,
            },
            "60 days"
        );
        assert_eq!(
            parse(&["show", "12"]).expect("valid"),
            Invocation::Show {
                data_dir: None,
                id: 12,
                samples: false,
                columns: TailColumns::Summary,
            },
            "incident 12"
        );
        assert!(parse(&["show"]).is_err(), "show needs a number");
        assert!(parse(&["show", "0"]).is_err(), "incidents count from 1");
        assert!(
            parse(&["show", "12", "--all", "--channel", "board."]).is_err(),
            "show accepts either all channels or a selection"
        );
    }

    #[test]
    fn contradictions_and_zero_durations_are_refused() {
        assert!(
            parse(&["tail", "--all", "--channel", "gpu"]).is_err(),
            "--all and --channel"
        );
        assert!(
            parse(&["run", "--duration", "0"]).is_err(),
            "a zero duration"
        );
        assert!(
            parse(&["tail", "--seconds", "4000"]).is_err(),
            "more than an hour"
        );
        assert!(parse(&[]).is_err(), "no command");
    }
    #[test]
    fn doctor_checks_by_default_and_fix_takes_its_options() {
        assert_eq!(
            parse(&["doctor"]).expect("valid"),
            Invocation::Doctor {
                data_dir: None,
                action: DoctorAction::Check,
            },
            "a check"
        );
        assert_eq!(
            parse(&["doctor", "--fix", "--crash-key", "--yes"]).expect("valid"),
            Invocation::Doctor {
                data_dir: None,
                action: DoctorAction::Fix {
                    crash_key: CrashKeyFix::EnableDefault,
                    confirm: Confirm::Assume,
                },
            },
            "a fix with the crash key, without asking"
        );
        assert_eq!(
            parse(&["doctor", "--undo"]).expect("valid"),
            Invocation::Doctor {
                data_dir: None,
                action: DoctorAction::Undo,
            },
            "an undo"
        );
        assert!(
            parse(&["doctor", "--crash-key"]).is_err(),
            "--crash-key needs --fix"
        );
        assert!(
            parse(&["doctor", "--crash-key", "right-ctrl+f12"]).is_err(),
            "with a combination too"
        );
        assert!(parse(&["doctor", "--yes"]).is_err(), "--yes needs --fix");
        assert!(
            parse(&["doctor", "--fix", "--undo"]).is_err(),
            "fix or undo"
        );
        for change in ["--fix", "--undo"] {
            assert!(
                parse(&["doctor", "--all", change]).is_err(),
                "--all only reads"
            );
        }
    }

    #[test]
    fn crash_key_takes_an_optional_combination() {
        assert_eq!(
            parse(&["doctor", "--fix", "--crash-key"]).expect("valid"),
            Invocation::Doctor {
                data_dir: None,
                action: DoctorAction::Fix {
                    crash_key: CrashKeyFix::EnableDefault,
                    confirm: Confirm::Ask,
                },
            },
            "the default crash key, last on the line"
        );
        let backspace: CrashCombination = "right-ctrl+backspace".parse().expect("valid");
        for arguments in [
            ["doctor", "--fix", "--crash-key", "right-ctrl+backspace"],
            [
                "doctor",
                "--crash-key=Right-Ctrl+BackSpace",
                "--fix",
                "--yes",
            ],
        ] {
            let Ok(Invocation::Doctor {
                action: DoctorAction::Fix { crash_key, .. },
                ..
            }) = parse(&arguments)
            else {
                panic!("{arguments:?} should be a fix");
            };
            assert_eq!(crash_key, CrashKeyFix::Set(backspace), "{arguments:?}");
        }
        assert_eq!(
            parse(&["doctor", "--fix"]).expect("valid"),
            Invocation::Doctor {
                data_dir: None,
                action: DoctorAction::Fix {
                    crash_key: CrashKeyFix::Leave,
                    confirm: Confirm::Ask,
                },
            },
            "no crash key"
        );
        for combination in [
            "backspace",
            "right-ctrl",
            "super+f12",
            "right-ctrl+left-alt",
        ] {
            let error = parse(&["doctor", "--fix", "--crash-key", combination])
                .expect_err("not a combination");
            assert_eq!(error.kind(), ErrorKind::ValueValidation, "{combination}");
        }
    }

    #[test]
    fn analyze_takes_a_dump() {
        assert_eq!(
            parse(&["analyze", r"C:\dumps\a.dmp"]).expect("valid"),
            Invocation::Analyze {
                data_dir: None,
                dump: PathBuf::from(r"C:\dumps\a.dmp"),
            },
            "the dump"
        );
        assert!(parse(&["analyze"]).is_err(), "a dump is needed");
    }

    #[test]
    fn the_recorder_workers_are_hidden_commands() {
        assert_eq!(
            parse(&["board-worker"]).expect("valid"),
            Invocation::BoardWorker,
            "the recorder starts it"
        );
        assert_eq!(
            parse(&["pawnio-worker"]).expect("valid"),
            Invocation::PawnioWorker,
            "the recorder starts it"
        );
        let help = super::command().render_help().to_string();
        assert!(!help.contains("board-worker"), "{help}");
        assert!(
            !help.contains("pawnio-worker"),
            "not listed in --help: {help}"
        );
    }

    #[test]
    fn the_grouped_help_covers_each_public_command() {
        let help = super::command().render_help().to_string();
        for command in super::command().get_subcommands() {
            let name = command.get_name();
            assert_eq!(
                help.contains(&format!("blackbox {name}")),
                !command.is_hide_set(),
                "visibility of {name} in help"
            );
        }
    }
}
