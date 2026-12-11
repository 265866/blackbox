use std::fmt::{self, Display, Formatter};

/// How many frames from the top of the faulting stack are kept.
pub const TOP_FRAMES: usize = 10;

/// The shortest run of hexadecimal digits that marks a value as holding an address, which
/// changes from one crash to the next and so stays out of a fingerprint. An x64 address has 12
/// or more, user and kernel alike; an exception or status code, such as `80000003`, has 8.
const ADDRESS_DIGITS: usize = 12;

/// The fields of the debugger's `!analyze -v` that name a failure, read from its text without
/// knowing what any code means. A field `!analyze` didn't print is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DumpAnalysis {
    /// `BUGCHECK_CODE`, in hexadecimal as `!analyze` prints it, such as `1a`, for a kernel dump.
    pub bug_check_code: Option<String>,
    /// `BUGCHECK_P1` to `BUGCHECK_P4`, in hexadecimal.
    pub parameters: Vec<String>,
    /// `EXCEPTION_CODE_STR`, the exception of a user-mode dump.
    pub exception_code: Option<String>,
    /// `FAILURE_BUCKET_ID`, Microsoft's name for the failure, such as
    /// `0x1a_9696_nt!MiDeletePteRun`.
    pub failure_bucket: Option<String>,
    /// `MODULE_NAME`, the module `!analyze` blames.
    pub module: Option<String>,
    /// `IMAGE_NAME`, that module's file.
    pub image: Option<String>,
    /// `IMAGE_VERSION`, its version.
    pub image_version: Option<String>,
    /// `PROCESS_NAME`, the process that was running.
    pub process: Option<String>,
    /// `SYMBOL_NAME`, the function `!analyze` blames.
    pub symbol: Option<String>,
    /// The top [`TOP_FRAMES`] frames of `STACK_TEXT`, each as its symbol, such as
    /// `nt!KeBugCheckEx` or `nvlddmkm+0x1a2b3c`, without the stack and return addresses.
    pub stack: Vec<String>,
}

/// Why the debugger's output holds no analysis.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the debugger printed no analysis: {reason}")]
pub struct NoAnalysis {
    /// The line that says why, or a description when no line does.
    pub reason: String,
    /// Whether the debugger couldn't load the right symbols, as without the symbol server, so a
    /// later run may give an analysis.
    pub wrong_symbols: bool,
}

impl DumpAnalysis {
    /// The analysis in `output`, the text of `cdb -z <dump> -c "!analyze -v; lmv; q"`. A field
    /// `!analyze` leaves out is taken from `lmv`'s entry for the module where it can be: the
    /// module's file version for `IMAGE_VERSION`.
    ///
    /// # Errors
    ///
    /// Returns the debugger's error line, such as `Could not open dump file`, when the output
    /// holds neither a failure bucket nor a bug check or exception code, and the failure bucket
    /// when it starts with `WRONG_SYMBOLS`, the debugger's mark of an analysis on the wrong
    /// symbols.
    pub fn parse(output: &str) -> Result<Self, NoAnalysis> {
        let mut analysis = Self::default();
        let mut parameters: [Option<String>; 4] = Default::default();
        let mut lines = output.lines().peekable();
        while let Some(line) = lines.next() {
            if line.trim_end() == "STACK_TEXT:" {
                while let Some(frame) = lines.next_if(|frame| !frame.trim().is_empty()) {
                    if analysis.stack.len() < TOP_FRAMES
                        && let Some(symbol) = frame_symbol(frame)
                    {
                        analysis.stack.push(symbol);
                    }
                }
                continue;
            }
            let Some(Field { key, value }) = field(line) else {
                continue;
            };
            let slot = match key {
                "BUGCHECK_CODE" => &mut analysis.bug_check_code,
                "BUGCHECK_P1" => &mut parameters[0],
                "BUGCHECK_P2" => &mut parameters[1],
                "BUGCHECK_P3" => &mut parameters[2],
                "BUGCHECK_P4" => &mut parameters[3],
                "EXCEPTION_CODE_STR" => &mut analysis.exception_code,
                "FAILURE_BUCKET_ID" => &mut analysis.failure_bucket,
                "MODULE_NAME" => &mut analysis.module,
                "IMAGE_NAME" => &mut analysis.image,
                "IMAGE_VERSION" => &mut analysis.image_version,
                "PROCESS_NAME" => &mut analysis.process,
                "SYMBOL_NAME" => &mut analysis.symbol,
                _ => continue,
            };
            if slot.is_none() {
                *slot = Some(value.to_owned());
            }
        }
        analysis.parameters = parameters.into_iter().map_while(|value| value).collect();
        if analysis.image_version.is_none()
            && let Some(module) = &analysis.module
        {
            analysis.image_version = module_file_version(output, module);
        }
        if let Some(bucket) = analysis
            .failure_bucket
            .as_deref()
            .filter(|bucket| bucket.starts_with("WRONG_SYMBOLS"))
        {
            return Err(NoAnalysis {
                reason: format!("the right symbols didn't load ({bucket})"),
                wrong_symbols: true,
            });
        }
        if analysis.failure_bucket.is_none()
            && analysis.bug_check_code.is_none()
            && analysis.exception_code.is_none()
        {
            return Err(NoAnalysis {
                reason: error_line(output),
                wrong_symbols: false,
            });
        }
        Ok(analysis)
    }

    /// The words this analysis adds to an incident's search string: the values of its
    /// [`key_parts`](Self::key_parts).
    #[must_use]
    pub fn search_terms(&self) -> Vec<String> {
        self.key_parts()
            .iter()
            .filter_map(|part| part.split_once('=').map(|(_, value)| value.to_owned()))
            .collect()
    }

    /// The `name=value` parts that name the failure this analysis found, which `show` prints
    /// beside the incident's grouping key: the failure bucket, then the module and its version,
    /// each only when it holds no address.
    #[must_use]
    pub fn key_parts(&self) -> Vec<String> {
        let stable = |value: Option<&String>| value.filter(|value| is_stable(value)).cloned();
        let mut parts = Vec::new();
        if let Some(bucket) = stable(self.failure_bucket.as_ref()) {
            parts.push(format!("bucket={bucket}"));
        }
        if let Some(module) = stable(self.module.as_ref()) {
            parts.push(format!("module={module}"));
            if let Some(version) = stable(self.image_version.as_ref()) {
                parts.push(format!("image_version={version}"));
            }
        }
        parts
    }
}

impl Display for DumpAnalysis {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if let Some(code) = &self.bug_check_code {
            write!(f, "Bug check:      0x{}", code.to_ascii_uppercase())?;
            if !self.parameters.is_empty() {
                let parameters: Vec<String> = self
                    .parameters
                    .iter()
                    .map(|parameter| format!("0x{parameter}"))
                    .collect();
                write!(f, " ({})", parameters.join(", "))?;
            }
            writeln!(f)?;
        }
        if let Some(code) = &self.exception_code {
            writeln!(f, "Exception:      0x{code}")?;
        }
        let fields = [
            ("Failure bucket", &self.failure_bucket),
            ("Module", &self.module),
            ("Image", &self.image),
            ("Image version", &self.image_version),
            ("Process", &self.process),
            ("Symbol", &self.symbol),
        ];
        for (name, value) in fields {
            if let Some(value) = value {
                writeln!(f, "{:<16}{value}", format!("{name}:"))?;
            }
        }
        if !self.stack.is_empty() {
            writeln!(f, "Stack, top first:")?;
            for frame in &self.stack {
                writeln!(f, "  {frame}")?;
            }
        }
        Ok(())
    }
}

/// A line of `!analyze`'s output that names a field.
#[derive(Debug, Clone, Copy)]
struct Field<'line> {
    key: &'line str,
    value: &'line str,
}

/// The key and value of a line `!analyze` writes as `KEY:  value`, with an upper-case key of
/// letters, digits and underscores, and a value.
fn field(line: &str) -> Option<Field<'_>> {
    let (key, value) = line.split_once(':')?;
    let value = value.trim();
    let is_key = !key.is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        && key
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_uppercase());
    (is_key && !value.is_empty()).then_some(Field { key, value })
}

/// The symbol of a `STACK_TEXT` frame, the text after its last ` : `, such as
/// `nt!KeBugCheckEx` in `ffffd30b'6c1f7a08 fffff802'1a8a1b2e : <arguments> : nt!KeBugCheckEx`,
/// or `None` for a line without one, such as a warning the debugger prints among the frames.
fn frame_symbol(frame: &str) -> Option<String> {
    frame
        .rsplit_once(" : ")
        .map(|(_, symbol)| symbol.trim().to_owned())
}

/// The `File version` of `module` in `lmv`'s output, whose entry starts with a line that names
/// the module after its start and end addresses.
fn module_file_version(output: &str, module: &str) -> Option<String> {
    let mut in_module = false;
    for line in output.lines() {
        if !line.starts_with(' ') {
            let mut words = line.split_whitespace();
            in_module = words
                .nth(2)
                .is_some_and(|name| name.eq_ignore_ascii_case(module));
            continue;
        }
        if in_module && let Some(version) = line.trim().strip_prefix("File version:") {
            return Some(version.trim().to_owned());
        }
    }
    None
}

/// The first line of `output` that reports an error, or a note that none does.
fn error_line(output: &str) -> String {
    output
        .lines()
        .map(str::trim)
        .find(|line| {
            line.contains("Could not")
                || line.contains("ERROR")
                || line.contains("Error")
                || line.contains("failed")
        })
        .map_or_else(
            || "no failure bucket, bug check or exception code in its output".to_owned(),
            str::to_owned,
        )
}

/// Whether `value` holds no run of [`ADDRESS_DIGITS`] or more hexadecimal digits, which would be
/// an address that differs between crashes; the backtick the debugger writes in the middle of
/// one doesn't end the run. Versions and codes pass.
fn is_stable(value: &str) -> bool {
    let mut run = 0;
    for byte in value.bytes() {
        if byte == b'`' {
            continue;
        }
        if byte.is_ascii_hexdigit() {
            run += 1;
            if run >= ADDRESS_DIGITS {
                return false;
            }
        } else {
            run = 0;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{DumpAnalysis, NoAnalysis};

    /// `cdb -z <dump> -c "!analyze -v; lmv; q"` on a user-mode dump of `rundll32.exe` running
    /// `kernel32.dll,DebugBreak`, recorded with `WinDbg` 1.2606 on Windows 11 build 26200, up to
    /// the first module of `lmv`. The temporary directory's path is replaced with
    /// `C:\blackbox-test`; the rest is as the debugger printed it.
    const USER_MODE: &str = include_str!("user_mode_analysis.txt");

    /// A kernel minidump's analysis for bug check `0x1A` with parameter `0x9696`, written for
    /// these tests in the layout of the recorded output above and of `!analyze -v` on kernel
    /// dumps: the addresses, hashes, process and stack are made up.
    const KERNEL: &str = include_str!("kernel_analysis.txt");

    #[test]
    fn a_recorded_user_mode_analysis_reads() {
        let analysis = DumpAnalysis::parse(USER_MODE).expect("an analysis");
        assert_eq!(analysis.bug_check_code, None, "no bug check in a user dump");
        assert_eq!(
            analysis.exception_code.as_deref(),
            Some("80000003"),
            "breakpoint"
        );
        assert_eq!(
            analysis.failure_bucket.as_deref(),
            Some("BREAKPOINT_80000003_rundll32.exe!CallRunDllFunction"),
            "bucket"
        );
        assert_eq!(analysis.module.as_deref(), Some("rundll32"), "module");
        assert_eq!(analysis.image.as_deref(), Some("rundll32.exe"), "image");
        assert_eq!(
            analysis.image_version.as_deref(),
            Some("10.0.26100.9818"),
            "version"
        );
        assert_eq!(analysis.process.as_deref(), Some("rundll32.exe"), "process");
        assert_eq!(
            analysis.symbol.as_deref(),
            Some("rundll32!CallRunDllFunction+21"),
            "symbol"
        );
        assert_eq!(
            analysis.stack.len(),
            6,
            "the whole stack: {:?}",
            analysis.stack
        );
        assert!(
            analysis.stack[0].starts_with("KERNELBASE!")
                && analysis.stack[0].ends_with("::DebugBreak+0x2"),
            "the top frame, its symbol only: {}",
            analysis.stack[0]
        );
        assert_eq!(
            analysis.stack[1..3],
            [
                "rundll32!CallRunDllFunction+0x21",
                "rundll32!wWinMain+0x273"
            ],
            "the frames below it"
        );
        assert_eq!(
            analysis.stack[4..],
            [
                "kernel32!BaseThreadInitThunk+0x17",
                "ntdll!RtlUserThreadStart+0x2c"
            ],
            "the bottom frames"
        );
        assert_eq!(
            analysis.search_terms(),
            vec![
                "BREAKPOINT_80000003_rundll32.exe!CallRunDllFunction",
                "rundll32",
                "10.0.26100.9818"
            ],
            "an 8-digit exception code is no address"
        );
    }

    #[test]
    fn a_kernel_analysis_reads_its_bug_check_and_keeps_ten_frames() {
        let analysis = DumpAnalysis::parse(KERNEL).expect("an analysis");
        assert_eq!(analysis.bug_check_code.as_deref(), Some("1a"), "code");
        assert_eq!(
            analysis.parameters,
            vec!["9696", "ffffa500301857f0", "0", "0"],
            "parameters"
        );
        assert_eq!(
            analysis.failure_bucket.as_deref(),
            Some("0x1a_9696_nt!MiDeletePteRun"),
            "bucket"
        );
        assert_eq!(analysis.image.as_deref(), Some("ntkrnlmp.exe"), "image");
        assert_eq!(analysis.stack.len(), 10, "the top ten of fourteen frames");
        assert_eq!(analysis.stack[0], "nt!KeBugCheckEx", "the top frame");
        assert_eq!(
            analysis.search_terms(),
            vec!["0x1a_9696_nt!MiDeletePteRun", "nt", "10.0.26100.7171"],
            "search terms"
        );
        assert_eq!(
            analysis.key_parts(),
            vec![
                "bucket=0x1a_9696_nt!MiDeletePteRun",
                "module=nt",
                "image_version=10.0.26100.7171"
            ],
            "key parts"
        );
        let shown = analysis.to_string();
        assert!(
            shown.contains("Bug check:      0x1A (0x9696, 0xffffa500301857f0, 0x0, 0x0)"),
            "{shown}"
        );
    }

    #[test]
    fn a_warning_among_the_frames_is_no_frame() {
        let warned = USER_MODE.replacen(
            "STACK_TEXT:  \n",
            "STACK_TEXT:  \nWARNING: Stack unwind information not available. Following frames may be wrong.\n",
            1,
        );
        assert_ne!(warned, USER_MODE, "the warning went in");
        let analysis = DumpAnalysis::parse(&warned).expect("an analysis");
        assert_eq!(analysis.stack.len(), 6, "{:?}", analysis.stack);
        assert!(
            analysis.stack[0].starts_with("KERNELBASE!"),
            "the top frame: {}",
            analysis.stack[0]
        );
    }

    #[test]
    fn a_missing_image_version_comes_from_lmv() {
        let without = KERNEL.replace("IMAGE_VERSION:  10.0.26100.7171\n", "");
        let analysis = DumpAnalysis::parse(&without).expect("an analysis");
        assert_eq!(
            analysis.image_version.as_deref(),
            Some("10.0.26100.7171"),
            "lmv's File version for nt"
        );
    }

    #[test]
    fn a_value_with_an_address_stays_out_of_the_fingerprint() {
        let analysis = DumpAnalysis {
            failure_bucket: Some("AV_nvlddmkm!unknown_function_fffff8021a8a1b2e".to_owned()),
            module: Some("nvlddmkm".to_owned()),
            image_version: Some("32.0.15.6094".to_owned()),
            ..DumpAnalysis::default()
        };
        assert_eq!(
            analysis.search_terms(),
            vec!["nvlddmkm", "32.0.15.6094"],
            "the bucket holds an address"
        );
    }

    /// The bucket is the one `cdb` printed for a dump like [`USER_MODE`]'s with its symbol
    /// server unreachable, without the Windows build string after `X64_`.
    #[test]
    fn an_analysis_on_the_wrong_symbols_is_no_analysis() {
        let bucket = "WRONG_SYMBOLS_X64_TIMESTAMP_560705-010214_A2B84216_ntdll.wrong.symbols.dll!A2B8421626C000";
        let offline = USER_MODE
            .replace(
                "BREAKPOINT_80000003_rundll32.exe!CallRunDllFunction",
                bucket,
            )
            .replace("MODULE_NAME: rundll32", "MODULE_NAME: ntdll_wrong_symbols");
        let error = DumpAnalysis::parse(&offline).expect_err("no analysis");
        assert!(error.wrong_symbols, "a later run may load them: {error}");
        assert!(error.reason.contains(bucket), "{error}");
    }

    #[test]
    fn output_without_an_analysis_says_why() {
        let output = "Microsoft (R) Windows Debugger Version 10.0.29617.1000 AMD64\n\
                      Could not open dump file [C:\\missing.dmp], Win32 error 0n2\n";
        assert_eq!(
            DumpAnalysis::parse(output),
            Err(NoAnalysis {
                reason: "Could not open dump file [C:\\missing.dmp], Win32 error 0n2".to_owned(),
                wrong_symbols: false,
            }),
            "the error line"
        );
    }
}
