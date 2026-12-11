use std::fmt::{self, Display, Formatter};

/// A JSON value, built by hand so the decoded structures need no serialization framework.
///
/// Registers and other 64-bit values that a reader would read as bits go in as hexadecimal
/// text through [`Json::hex`], since a JSON number past 2^53 loses digits in most readers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Json {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A whole number.
    Number(i128),
    /// A string.
    Text(String),
    /// An array.
    Array(Vec<Json>),
    /// An object, its members in the order they were added.
    Object(Vec<JsonMember>),
}

/// One member of a JSON object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonMember {
    /// The member's name.
    pub key: String,
    /// The member's value.
    pub value: Json,
}

impl Json {
    /// A string holding `text`.
    #[must_use]
    pub fn text(text: &str) -> Self {
        Self::Text(text.to_owned())
    }

    /// A whole number.
    #[must_use]
    pub fn number(value: u64) -> Self {
        Self::Number(i128::from(value))
    }

    /// A whole number that may be negative.
    #[must_use]
    pub fn signed(value: i64) -> Self {
        Self::Number(i128::from(value))
    }

    /// `value` as hexadecimal text, such as `"0x9696"`.
    #[must_use]
    pub fn hex(value: u64) -> Self {
        Self::Text(format!("{value:#x}"))
    }

    /// `value`, or `null` when there is none.
    #[must_use]
    pub fn optional<T>(value: Option<T>, convert: impl FnOnce(T) -> Self) -> Self {
        value.map_or(Self::Null, convert)
    }

    /// An array of `values` converted by `convert`.
    #[must_use]
    pub fn array<T>(values: impl IntoIterator<Item = T>, convert: impl FnMut(T) -> Self) -> Self {
        Self::Array(values.into_iter().map(convert).collect())
    }

    fn write(&self, f: &mut Formatter<'_>, indent: usize) -> fmt::Result {
        match self {
            Self::Null => f.write_str("null"),
            Self::Bool(value) => write!(f, "{value}"),
            Self::Number(value) => write!(f, "{value}"),
            Self::Text(text) => write_string(f, text),
            Self::Array(values) if values.is_empty() => f.write_str("[]"),
            Self::Array(values) => {
                f.write_str("[\n")?;
                for (index, value) in values.iter().enumerate() {
                    write!(f, "{:width$}", "", width = indent + 2)?;
                    value.write(f, indent + 2)?;
                    f.write_str(if index + 1 < values.len() {
                        ",\n"
                    } else {
                        "\n"
                    })?;
                }
                write!(f, "{:indent$}]", "")
            }
            Self::Object(members) if members.is_empty() => f.write_str("{}"),
            Self::Object(members) => {
                f.write_str("{\n")?;
                for (index, member) in members.iter().enumerate() {
                    write!(f, "{:width$}", "", width = indent + 2)?;
                    write_string(f, &member.key)?;
                    f.write_str(": ")?;
                    member.value.write(f, indent + 2)?;
                    f.write_str(if index + 1 < members.len() {
                        ",\n"
                    } else {
                        "\n"
                    })?;
                }
                write!(f, "{:indent$}}}", "")
            }
        }
    }
}

impl Display for Json {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.write(f, 0)
    }
}

/// Builds a [`Json::Object`] one member at a time.
#[derive(Debug, Default)]
pub struct JsonObject {
    members: Vec<JsonMember>,
}

impl JsonObject {
    /// An object with no members.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The object with `key` set to `value` added at its end.
    #[must_use]
    pub fn with(mut self, key: &str, value: Json) -> Self {
        self.members.push(JsonMember {
            key: key.to_owned(),
            value,
        });
        self
    }

    /// The finished object.
    #[must_use]
    pub fn build(self) -> Json {
        Json::Object(self.members)
    }
}

/// Writes `text` as a JSON string, escaping quotes, backslashes and control characters.
fn write_string(f: &mut Formatter<'_>, text: &str) -> fmt::Result {
    use std::fmt::Write as _;

    f.write_char('"')?;
    for character in text.chars() {
        match character {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            '\t' => f.write_str("\\t")?,
            control if u32::from(control) < 0x20 => write!(f, "\\u{:04x}", u32::from(control))?,
            other => f.write_char(other)?,
        }
    }
    f.write_char('"')
}

#[cfg(test)]
mod tests {
    use super::{Json, JsonObject};

    #[test]
    fn nested_values_print_indented() {
        let json = JsonObject::new()
            .with("name", Json::text("bank \"0\"\n"))
            .with("status", Json::hex(0x9000_0040_0001_0005))
            .with("count", Json::number(1))
            .with("valid", Json::Bool(true))
            .with("missing", Json::Null)
            .with("list", Json::array([1, 2], Json::number))
            .with("empty", Json::Array(Vec::new()))
            .with("object", JsonObject::new().build())
            .build();
        assert_eq!(
            json.to_string(),
            "{\n  \"name\": \"bank \\\"0\\\"\\n\",\n  \"status\": \"0x9000004000010005\",\n  \
             \"count\": 1,\n  \"valid\": true,\n  \"missing\": null,\n  \"list\": [\n    1,\n    \
             2\n  ],\n  \"empty\": [],\n  \"object\": {}\n}",
            "pretty-printed with escapes"
        );
    }

    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(
            Json::text("a\u{1}b\\").to_string(),
            "\"a\\u0001b\\\\\"",
            "U+0001 and a backslash"
        );
    }
}
