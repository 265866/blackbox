use std::ffi::OsString;
use std::fmt::Display;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::{env, io};

use clap::error::ErrorKind;

/// Layout and color for a console, or a terminal capture requested with --color always.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Terminal {
    pub(crate) width: usize,
    color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Color {
    Plain,
    Automatic,
    Forced,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Tone {
    Accent,
    Strong,
    Muted,
    Good,
    Warning,
    Error,
}

pub(crate) fn print_usage(terminal: Option<Terminal>, error: &clap::Error) -> ExitCode {
    let kind = error.kind();
    let start = kind == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        || kind == ErrorKind::MissingSubcommand;
    let Some(terminal) = terminal.filter(|_| start || kind == ErrorKind::DisplayHelp) else {
        return if error.print().is_ok() {
            ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2))
        } else {
            ExitCode::FAILURE
        };
    };
    let mut out = io::stdout().lock();
    let printed = if start {
        terminal.start(&mut out)
    } else {
        terminal.help(&mut out, &error.to_string())
    };
    if printed.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

impl Terminal {
    /// Help exits clap before it returns matches. Read the color preference here as well so
    /// a captured help page follows the same choice as a report.
    pub(crate) fn detect(arguments: &[OsString]) -> Option<Self> {
        use std::io::IsTerminal as _;

        let mut args = arguments.iter().skip(1);
        let mut choice = None;
        while let Some(arg) = args.next() {
            if arg == "--" {
                break;
            }
            if arg == "--color" {
                choice = args.next().and_then(|value| value.to_str());
            } else if let Some(value) = arg.to_str().and_then(|arg| arg.strip_prefix("--color=")) {
                choice = Some(value);
            }
        }
        if choice != Some("always") && !io::stdout().is_terminal() {
            return None;
        }
        let width = blackbox_win::terminal_width();
        let color = match choice {
            Some("always") => Color::Forced,
            Some("never") => Color::Plain,
            _ if blackbox_win::terminal_color()
                && env::var_os("NO_COLOR").is_none_or(|value| value.is_empty()) =>
            {
                Color::Automatic
            }
            _ => Color::Plain,
        };
        Some(Self {
            width: width.unwrap_or(80).max(24),
            color,
        })
    }

    pub(crate) fn paint(self, tone: Tone, text: impl Display) -> String {
        if self.color == Color::Plain {
            return text.to_string();
        }
        let code = match tone {
            Tone::Accent => "1;38;5;75",
            Tone::Strong => "1",
            Tone::Muted => "38;5;109",
            Tone::Good => "38;5;79",
            Tone::Warning => "38;5;222",
            Tone::Error => "1;38;5;210",
        };
        format!("\x1b[{code}m{text}\x1b[0m")
    }

    pub(crate) fn title(self, out: &mut impl Write, name: &str) -> io::Result<()> {
        if 17 + name.chars().count() >= self.width {
            return writeln!(
                out,
                "\n  {}\n",
                self.paint(Tone::Accent, self.wrap(name, 2))
            );
        }
        writeln!(
            out,
            "\n  {}  {}  {}\n",
            self.paint(Tone::Accent, "▌ blackbox"),
            self.paint(Tone::Muted, "/"),
            self.paint(Tone::Strong, name)
        )
    }

    pub(crate) fn forced(self) -> bool {
        self.color == Color::Forced
    }

    pub(crate) fn hint(
        self,
        out: &mut impl Write,
        command: &str,
        hint: &str,
        data_dir: Option<&Path>,
    ) -> io::Result<()> {
        let command = if let Some(dir) = data_dir {
            let path = dir
                .to_string_lossy()
                .replace('\'', "''")
                .replace(char::is_control, " ");
            let line = format!("{command} --data-dir '{path}'");
            if line.chars().count() + 2 >= self.width {
                format!("{command} --data-dir `\n    '{path}'")
            } else {
                line
            }
        } else {
            command.to_owned()
        };
        let fits = command.chars().count() + hint.chars().count() + 4 < self.width;
        let command = self.paint(Tone::Accent, command);
        if fits {
            writeln!(out, "  {command}  {hint}")
        } else {
            writeln!(out, "  {command}\n    {}", self.wrap(hint, 4))
        }
    }

    /// Wrap at a word boundary if possible, with each new line under the start of the text.
    pub(crate) fn wrap(self, text: &str, indent: usize) -> String {
        let width = self.width.saturating_sub(indent + 1).max(1);
        let text = text.replace(char::is_control, " ");
        let mut remaining = text.as_str();
        let mut result = String::new();
        while let Some((limit, _)) = remaining.char_indices().nth(width) {
            let prefix = &remaining[..limit];
            let at = prefix
                .rfind(' ')
                .filter(|&at| at > 0)
                .or_else(|| prefix.rfind(['\\', '/']).map(|at| at + 1))
                .unwrap_or(limit);
            result.push_str(&remaining[..at]);
            result.push('\n');
            result.push_str(&" ".repeat(indent));
            remaining = remaining[at..].trim_start();
        }
        result.push_str(remaining);
        result
    }

    /// Keep the core report's hierarchy and align wrapped lines with the original indentation.
    pub(crate) fn report(
        terminal: Option<Self>,
        out: &mut impl Write,
        report: impl Display,
    ) -> io::Result<()> {
        let Some(terminal) = terminal else {
            return write!(out, "{report}");
        };
        for line in report.to_string().lines() {
            if line.is_empty() {
                writeln!(out)?;
                continue;
            }
            let body = line.trim_start();
            let indent = (2 + line.len() - body.len()).min(terminal.width / 2);
            let wrapped = terminal.wrap(body, indent);
            let text = if indent == 2 && body.ends_with(':') {
                terminal.paint(Tone::Accent, wrapped)
            } else {
                wrapped
            };
            writeln!(out, "{:indent$}{text}", "")?;
        }
        Ok(())
    }

    fn start(self, out: &mut impl Write) -> io::Result<()> {
        self.help(
            out,
            concat!(
                "  blackbox  ",
                env!("CARGO_PKG_VERSION"),
                r"    Windows crash recorder
  See the last seconds before a crash, freeze or power loss.

  Check this PC
    blackbox tui              Explore the interactive dashboard
    blackbox status           Recorder health and recent sensor trends
    blackbox doctor           Check if a crash will leave evidence
    blackbox incidents        Find a crash to investigate

  Try a 10-second recording in a writable folder
    blackbox run --data-dir .\capture --duration 10
    blackbox status --data-dir .\capture

  Keep recording
    blackbox install          Record at startup (administrator)
    blackbox --help           See all commands and options
"
            ),
        )
    }

    fn help(self, out: &mut impl Write, help: &str) -> io::Result<()> {
        writeln!(out)?;
        for line in help.lines() {
            if let Some(version) = line.strip_prefix("  blackbox  ") {
                writeln!(
                    out,
                    "  {}  {}",
                    self.paint(Tone::Accent, "▌ blackbox"),
                    self.wrap(version, 14)
                )?;
            } else if line.starts_with("    blackbox ") || line.starts_with("    -") {
                let (command, hint) = line.trim().split_once("  ").unwrap_or((line.trim(), ""));
                let command = self.paint(Tone::Accent, self.wrap(command, 4));
                if hint.is_empty() {
                    writeln!(out, "    {command}")?;
                } else if self.width > line.chars().count() {
                    writeln!(out, "    {command}  {hint}")?;
                } else {
                    writeln!(out, "    {command}\n      {}", self.wrap(hint.trim(), 6))?;
                }
            } else if line.trim_start().starts_with('-') || line.starts_with("  blackbox ") {
                let indent = line.len() - line.trim_start().len();
                let command = self.wrap(line.trim_start(), indent);
                writeln!(out, "{:indent$}{}", "", self.paint(Tone::Accent, command))?;
            } else if line.chars().count() >= self.width {
                let indent = line.len() - line.trim_start().len();
                writeln!(out, "{:indent$}{}", "", self.wrap(line.trim(), indent))?;
            } else if line.starts_with("  ") && !line.starts_with("   ") || line.ends_with(':') {
                writeln!(out, "{}", self.paint(Tone::Strong, line))?;
            } else {
                writeln!(out, "{line}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Color, Terminal};

    impl Terminal {
        pub(crate) fn plain(width: usize) -> Self {
            Self {
                width,
                color: Color::Plain,
            }
        }
    }
}
