use std::fmt::{self, Display, Formatter};

use crate::decode::event_record::EventRecord;

/// A bug check, the stop that Windows shows as a blue screen: its code and four parameters.
///
/// What each parameter means depends on the code; this holds them as numbers, and names the
/// code through [`WindowsMessages`](crate::decode::WindowsMessages) rather than a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BugCheck {
    /// The bug check code, such as `0x1A`.
    pub code: u32,
    /// Parameters 1 to 4.
    pub parameters: [u64; 4],
}

impl BugCheck {
    /// The bug check in the `param1` of a `BugCheck` event 1001, which WER writes as
    /// `0x0000001a (0x0000000000009696, 0xffffa500301857f0, 0x0000000000000000,
    /// 0x0000000000000000)`.
    #[must_use]
    pub fn from_wer_text(text: &str) -> Option<Self> {
        let (code, rest) = text.trim().split_once(" (")?;
        let inside = rest.strip_suffix(')')?;
        let mut parameters = [0; 4];
        let mut values = inside.split(", ");
        for parameter in &mut parameters {
            *parameter = hex_value(values.next()?)?;
        }
        if values.next().is_some() {
            return None;
        }
        Some(Self {
            code: u32::try_from(hex_value(code)?).ok()?,
            parameters,
        })
    }

    /// The bug check a Kernel-Power event 41 records, from its `BugcheckCode`, which is
    /// decimal, and its `BugcheckParameter1` to `4`, which are hexadecimal. `None` when the code
    /// is 0, which means no bug check, or a field is missing or malformed.
    #[must_use]
    pub fn from_kernel_power(event: &EventRecord) -> Option<Self> {
        let code: u32 = event.field("BugcheckCode")?.trim().parse().ok()?;
        if code == 0 {
            return None;
        }
        let mut parameters = [0; 4];
        let names = [
            "BugcheckParameter1",
            "BugcheckParameter2",
            "BugcheckParameter3",
            "BugcheckParameter4",
        ];
        for (parameter, name) in parameters.iter_mut().zip(names) {
            *parameter = hex_value(event.field(name)?)?;
        }
        Some(Self { code, parameters })
    }

    /// Parameter 1 when it is a value worth searching for, which is when it fits in 32 bits.
    ///
    /// Many codes use parameter 1 as a subtype, such as `0x9696` for `0x1A` or the exception
    /// code for `0x7E`, and the fingerprint wants it; other codes put an address there, which
    /// changes from crash to crash. A kernel address on x64 always has its top 17 bits set, so
    /// the 32-bit test keeps every kernel pointer out without a table of which code means
    /// what. A small user-mode address in parameter 1 would still pass.
    #[must_use]
    pub fn search_parameter(&self) -> Option<u64> {
        let first = self.parameters[0];
        u32::try_from(first).is_ok().then_some(first)
    }

    /// The parameters that look like an NTSTATUS error code: a 32-bit value with both severity
    /// bits set, `0xC0000000` and above. Their indices count from 1.
    #[must_use]
    pub fn status_parameters(&self) -> Vec<StatusParameter> {
        let mut found = Vec::new();
        for (index, &value) in (1..).zip(&self.parameters) {
            if let Ok(status) = u32::try_from(value)
                && status >> 30 == 0b11
            {
                found.push(StatusParameter { index, status });
            }
        }
        found
    }
}

/// A bug check parameter that holds an NTSTATUS code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusParameter {
    /// The parameter's number, 1 to 4.
    pub index: u8,
    /// The code.
    pub status: u32,
}

impl Display for BugCheck {
    /// The code and parameters as the debugger and WER write them, such as
    /// `0x1A (0x9696, 0xffffa500301857f0, 0x0, 0x0)`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let [first, second, third, fourth] = self.parameters;
        write!(
            f,
            "0x{:X} ({first:#x}, {second:#x}, {third:#x}, {fourth:#x})",
            self.code
        )
    }
}

/// The number in `text`, hexadecimal after an optional `0x`.
fn hex_value(text: &str) -> Option<u64> {
    let digits = text.trim();
    let digits = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
        .unwrap_or(digits);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(digits, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::{BugCheck, StatusParameter};
    use crate::decode::event_record::{EventField, EventMessage, EventRecord};
    use crate::utc_micros::UtcMicros;

    /// A Kernel-Power 41 event with the given fields.
    fn kernel_power(fields: &[[&str; 2]]) -> EventRecord {
        EventRecord {
            provider: "Microsoft-Windows-Kernel-Power".to_owned(),
            event_id: 41,
            version: 10,
            level: 1,
            time: UtcMicros::from_micros(0),
            channel: "System".to_owned(),
            record_id: 1,
            fields: fields
                .iter()
                .map(|&[name, value]| EventField {
                    name: Some(name.to_owned()),
                    value: value.to_owned(),
                })
                .collect(),
            binary: None,
            message: EventMessage::Unavailable(String::new()),
        }
    }

    #[test]
    fn wer_text_reads_as_code_and_parameters() {
        let bug_check = BugCheck::from_wer_text(
            "0x0000001a (0x0000000000009696, 0xffffa50012345670, 0x0000000000000000, \
             0x0000000000000000)",
        )
        .expect("valid");
        assert_eq!(bug_check.code, 0x1a, "code");
        assert_eq!(
            bug_check.parameters,
            [0x9696, 0xffff_a500_1234_5670, 0, 0],
            "parameters"
        );
        assert_eq!(bug_check.search_parameter(), Some(0x9696), "the subtype");
        assert_eq!(
            bug_check.to_string(),
            "0x1A (0x9696, 0xffffa50012345670, 0x0, 0x0)",
            "display"
        );
    }

    #[test]
    fn malformed_wer_text_is_refused() {
        for text in [
            "",
            "0x1a",
            "0x1a (0x1, 0x2, 0x3)",
            "0x1a (0x1, 0x2, 0x3, 0x4, 0x5)",
            "0x1a (0x1, 0x2, 0x3, 0xg)",
            "0x100000000 (0x1, 0x2, 0x3, 0x4)",
            "0x1a (0x1, 0x2, 0x3, 0x4",
        ] {
            assert_eq!(BugCheck::from_wer_text(text), None, "{text:?}");
        }
    }

    #[test]
    fn kernel_power_codes_are_decimal() {
        let event = kernel_power(&[
            ["BugcheckCode", "26"],
            ["BugcheckParameter1", "0x9696"],
            ["BugcheckParameter2", "0xffffa50012345670"],
            ["BugcheckParameter3", "0x0"],
            ["BugcheckParameter4", "0x0"],
        ]);
        let bug_check = BugCheck::from_kernel_power(&event).expect("a bug check");
        assert_eq!(bug_check.code, 0x1a, "26 is 0x1A");
        assert_eq!(bug_check.parameters[0], 0x9696, "P1");
        let zero = kernel_power(&[
            ["BugcheckCode", "0"],
            ["BugcheckParameter1", "0x0"],
            ["BugcheckParameter2", "0x0"],
            ["BugcheckParameter3", "0x0"],
            ["BugcheckParameter4", "0x0"],
        ]);
        assert_eq!(BugCheck::from_kernel_power(&zero), None, "code 0");
        assert_eq!(
            BugCheck::from_kernel_power(&kernel_power(&[["BugcheckCode", "26"]])),
            None,
            "parameters missing"
        );
    }

    #[test]
    fn pointers_stay_out_of_the_search_and_statuses_are_found() {
        let pointer = BugCheck {
            code: 0x50,
            parameters: [0xffff_f800_1234_0000, 0, 0xc000_0005, 0],
        };
        assert_eq!(pointer.search_parameter(), None, "a kernel pointer");
        assert_eq!(
            pointer.status_parameters(),
            [StatusParameter {
                index: 3,
                status: 0xc000_0005
            }],
            "parameter 3 looks like an NTSTATUS"
        );
        let exception = BugCheck {
            code: 0x7e,
            parameters: [0xc000_001d, 0xffff_f800_0000_0000, 0, 0],
        };
        assert_eq!(
            exception.search_parameter(),
            Some(0xc000_001d),
            "an exception code"
        );
    }
}
