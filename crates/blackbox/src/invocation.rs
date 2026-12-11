use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use blackbox_core::doctor::CrashKeyFix;
use blackbox_core::{AgeDisplay, TailColumns};
use clap::builder::{PathBufValueParser, RangedI64ValueParser, RangedU64ValueParser};
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches, Command};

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
    /// Only check and print.
    Check,
    /// Apply the registry changes the checks recommend.
    Fix {
        /// Whether to turn on the default crash key when none is configured.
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

/// How long `analyze` gives the debugger when nothing else is asked: 5 minutes, enough for a
/// first run that downloads the kernel's symbols.
pub(crate) const ANALYSIS_TIMEOUT: Duration = Duration::from_mins(5);

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Invocation {
    /// Record in the foreground until Ctrl+C or the duration ends.
    Run {
        data_dir: Option<PathBuf>,
        duration: Option<Duration>,
    },
    /// Run as the Windows service.
    Service,
    /// Register and start the service.
    Install,
    /// Stop and remove the service.
    Uninstall,
    /// Show the ring's state.
    Status { data_dir: Option<PathBuf> },
    /// Decode the crash evidence in the event log.
    Decode {
        since: Option<Duration>,
        output: DecodeOutput,
    },
    /// List the incidents.
    Incidents {
        data_dir: Option<PathBuf>,
        since: Option<Duration>,
    },
    /// Show one incident in full.
    Show { data_dir: Option<PathBuf>, id: i64 },
    /// Check whether a crash will leave evidence, and fix the dump settings.
    Doctor {
        data_dir: Option<PathBuf>,
        action: DoctorAction,
    },
    /// Run the debugger's analysis on a dump.
    Analyze {
        data_dir: Option<PathBuf>,
        dump: PathBuf,
        timeout: Duration,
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
            Some(("run", run)) => Self::Run {
                data_dir,
                duration: run
                    .get_one::<u64>("duration")
                    .map(|&seconds| Duration::from_secs(seconds)),
            },
            Some(("service", _)) => Self::Service,
            Some(("install", _)) => Self::Install,
            Some(("uninstall", _)) => Self::Uninstall,
            Some(("status", _)) => Self::Status { data_dir },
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
                since: incidents
                    .get_one::<u64>("since")
                    .map(|&days| Duration::from_hours(days * 24)),
            },
            Some(("show", show)) => Self::Show {
                data_dir,
                id: show.get_one::<i64>("id").copied().unwrap_or(0),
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
                timeout: analyze
                    .get_one::<u64>("timeout")
                    .map_or(ANALYSIS_TIMEOUT, |&seconds| Duration::from_secs(seconds)),
            },
            Some(("tail", tail)) => Self::Tail {
                data_dir,
                seconds: tail.get_one::<u64>("seconds").copied().unwrap_or(5),
                columns: tail_columns(tail),
                ages: if tail.get_flag("ages") {
                    AgeDisplay::Show
                } else {
                    AgeDisplay::Hide
                },
            },
            _ => {
                return Err(command().error(ErrorKind::MissingSubcommand, "a command is required"));
            }
        })
    }
}

fn doctor_action(doctor: &ArgMatches) -> DoctorAction {
    if doctor.get_flag("undo") {
        return DoctorAction::Undo;
    }
    if !doctor.get_flag("fix") {
        return DoctorAction::Check;
    }
    DoctorAction::Fix {
        crash_key: if doctor.get_flag("crash-key") {
            CrashKeyFix::EnableDefault
        } else {
            CrashKeyFix::Leave
        },
        confirm: if doctor.get_flag("yes") {
            Confirm::Assume
        } else {
            Confirm::Ask
        },
    }
}

fn tail_columns(tail: &ArgMatches) -> TailColumns {
    if tail.get_flag("all") {
        return TailColumns::All;
    }
    match tail.get_many::<String>("channel") {
        Some(patterns) => TailColumns::Matching(patterns.cloned().collect()),
        None => TailColumns::Summary,
    }
}

/// The command-line parser.
fn command() -> Command {
    let data_dir = Arg::new("data-dir")
        .long("data-dir")
        .global(true)
        .env("BLACKBOX_DATA_DIR")
        .value_name("PATH")
        .value_parser(PathBufValueParser::new())
        .help(
            r"The directory that holds the ring [default: %ProgramData%\blackbox, which only an elevated prompt can record into]",
        );
    let run = Command::new("run")
        .about("Record in the foreground until Ctrl+C")
        .arg(
            Arg::new("duration")
                .long("duration")
                .value_name("SECONDS")
                .value_parser(RangedU64ValueParser::<u64>::new().range(1..))
                .help("Stop cleanly after this many seconds"),
        );
    let tail = Command::new("tail")
        .about("Print the newest samples in the ring as a table")
        .arg(
            Arg::new("seconds")
                .long("seconds")
                .value_name("N")
                .value_parser(RangedU64ValueParser::<u64>::new().range(1..=3600))
                .default_value("5")
                .help("How far back from the newest sample to print"),
        )
        .arg(
            Arg::new("channel")
                .long("channel")
                .value_name("TEXT")
                .action(ArgAction::Append)
                .conflicts_with("all")
                .help("Show the channels whose name contains TEXT; repeat for more"),
        )
        .arg(
            Arg::new("all")
                .long("all")
                .action(ArgAction::SetTrue)
                .help("Show every channel"),
        )
        .arg(
            Arg::new("ages")
                .long("ages")
                .action(ArgAction::SetTrue)
                .help("Show how long ago each value last changed"),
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
        .version(env!("CARGO_PKG_VERSION"))
        .about(
            "Records hardware sensors every 100 ms into a ring on disk, so the seconds before a \
             crash, freeze or power loss can be read afterwards",
        )
        .subcommand_required(true)
        .arg_required_else_help(true)
        .arg(data_dir)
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
            Command::new("status")
                .about("Show where the ring is, how fresh it is and what each source found"),
        )
        .subcommand(tail)
        .subcommand(decode)
        .subcommand(incidents_command())
        .subcommand(show_command())
        .subcommand(doctor_command())
        .subcommand(analyze_command())
}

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
                .help("List only the incidents of the last DAYS days [default: all of them]"),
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
}

/// The `doctor` command.
fn doctor_command() -> Command {
    Command::new("doctor")
        .about(
            "Check whether a crash or freeze will leave evidence: the dump settings, page file, \
             crash key, service, recorder and debugger",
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
                .action(ArgAction::SetTrue)
                .requires("fix")
                .help(
                    "With --fix, turn on right Ctrl + Scroll Lock as the crash key when none is \
                     configured",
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
        .arg(
            Arg::new("timeout")
                .long("timeout")
                .value_name("SECONDS")
                .value_parser(RangedU64ValueParser::<u64>::new().range(10..=3600))
                .help("Stop the debugger after this many seconds [default: 300]"),
        )
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::time::Duration;

    use blackbox_core::{AgeDisplay, TailColumns};

    use blackbox_core::doctor::CrashKeyFix;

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
            },
            "60 days"
        );
        assert_eq!(
            parse(&["show", "12"]).expect("valid"),
            Invocation::Show {
                data_dir: None,
                id: 12,
            },
            "incident 12"
        );
        assert!(parse(&["show"]).is_err(), "show needs a number");
        assert!(parse(&["show", "0"]).is_err(), "incidents count from 1");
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
        assert!(parse(&["doctor", "--yes"]).is_err(), "--yes needs --fix");
        assert!(
            parse(&["doctor", "--fix", "--undo"]).is_err(),
            "fix or undo"
        );
    }

    #[test]
    fn analyze_takes_a_dump_and_a_timeout() {
        assert_eq!(
            parse(&["analyze", r"C:\dumps\a.dmp"]).expect("valid"),
            Invocation::Analyze {
                data_dir: None,
                dump: PathBuf::from(r"C:\dumps\a.dmp"),
                timeout: Duration::from_mins(5),
            },
            "the default 5 minutes"
        );
        assert_eq!(
            parse(&["analyze", "a.dmp", "--timeout", "60"]).expect("valid"),
            Invocation::Analyze {
                data_dir: None,
                dump: PathBuf::from("a.dmp"),
                timeout: Duration::from_secs(60),
            },
            "a minute"
        );
        assert!(parse(&["analyze"]).is_err(), "a dump is needed");
        assert!(
            parse(&["analyze", "a.dmp", "--timeout", "1"]).is_err(),
            "too short"
        );
    }
}
