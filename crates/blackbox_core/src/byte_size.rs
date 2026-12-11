use std::fmt::{self, Display, Formatter};

/// A size in bytes as people read it, in binary units to one decimal: `512 B`, `4.6 MiB`,
/// `9.5 GiB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ByteSize(pub u64);

impl Display for ByteSize {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
        if self.0 < 1024 {
            return write!(f, "{} B", self.0);
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "a size shown to one decimal needs no more than f64's 52 bits"
        )]
        let mut value = self.0 as f64 / 1024.0;
        let mut unit = UNITS[0];
        for next in &UNITS[1..] {
            if value < 1024.0 {
                break;
            }
            value /= 1024.0;
            unit = next;
        }
        write!(f, "{value:.1} {unit}")
    }
}

#[cfg(test)]
mod tests {
    use super::ByteSize;

    #[test]
    fn sizes_read_in_binary_units() {
        let cases = [
            (512, "512 B"),
            (4_675_676, "4.5 MiB"),
            (9_728 << 20, "9.5 GiB"),
            (2 << 40, "2.0 TiB"),
        ];
        for (bytes, text) in cases {
            assert_eq!(ByteSize(bytes).to_string(), text, "{bytes}");
        }
    }
}
