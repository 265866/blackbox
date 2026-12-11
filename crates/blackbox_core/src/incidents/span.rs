use std::fmt::{self, Display, Formatter};
use std::time::Duration;

/// A length of time as people say it, to the second: `58 s`, `5 min 10 s`, `3 h 4 min`,
/// `2 d 5 h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span(pub Duration);

impl Display for Span {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let seconds = self.0.as_secs();
        let days = seconds / 86_400;
        let hours = seconds / 3600 % 24;
        let minutes = seconds / 60 % 60;
        if days > 0 {
            write!(f, "{days} d {hours} h")
        } else if hours > 0 {
            write!(f, "{hours} h {minutes} min")
        } else if minutes > 0 {
            write!(f, "{minutes} min {} s", seconds % 60)
        } else if seconds > 0 {
            write!(f, "{seconds} s")
        } else {
            write!(f, "{} ms", self.0.as_millis())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::Span;

    #[test]
    fn spans_read_as_people_say_them() {
        let cases = [
            (Duration::from_millis(250), "250 ms"),
            (Duration::from_secs(58), "58 s"),
            (Duration::from_secs(310), "5 min 10 s"),
            (Duration::from_secs(3 * 3600 + 4 * 60 + 5), "3 h 4 min"),
            (Duration::from_hours(53), "2 d 5 h"),
        ];
        for (span, text) in cases {
            assert_eq!(Span(span).to_string(), text, "{span:?}");
        }
    }
}
