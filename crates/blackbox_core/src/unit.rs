/// What a channel's values measure, which sets how they are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// Watts.
    Watts,
    /// Percent. Some counters go above 100, such as processor performance while boosting.
    Percent,
    /// Megahertz.
    Megahertz,
    /// Degrees Celsius.
    Celsius,
    /// Gibibytes, 2^30 bytes.
    Gibibytes,
    /// Milliseconds.
    Milliseconds,
    /// A plain number, such as a count of events, a queue length or a performance state.
    Count,
    /// A bit field, shown in hexadecimal, such as throttle reasons.
    Flags,
    /// Revolutions per minute.
    Rpm,
    /// Volts.
    Volts,
}

impl Unit {
    /// The symbol shown after a value, such as `W`.
    #[must_use]
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Watts => "W",
            Self::Percent => "%",
            Self::Megahertz => "MHz",
            Self::Celsius => "C",
            Self::Gibibytes => "GiB",
            Self::Milliseconds => "ms",
            Self::Count => "",
            Self::Flags => "bits",
            Self::Rpm => "rpm",
            Self::Volts => "V",
        }
    }

    /// The byte that stands for this unit in the ring's catalog.
    pub(crate) fn code(self) -> u8 {
        match self {
            Self::Watts => 1,
            Self::Percent => 2,
            Self::Megahertz => 3,
            Self::Celsius => 4,
            Self::Gibibytes => 5,
            Self::Milliseconds => 6,
            Self::Count => 7,
            Self::Flags => 8,
            Self::Rpm => 9,
            Self::Volts => 10,
        }
    }

    /// The unit a catalog byte stands for, or `None` for a byte no version wrote.
    pub(crate) fn from_code(code: u8) -> Option<Self> {
        let unit = match code {
            1 => Self::Watts,
            2 => Self::Percent,
            3 => Self::Megahertz,
            4 => Self::Celsius,
            5 => Self::Gibibytes,
            6 => Self::Milliseconds,
            7 => Self::Count,
            8 => Self::Flags,
            9 => Self::Rpm,
            10 => Self::Volts,
            _ => return None,
        };
        Some(unit)
    }
}

#[cfg(test)]
mod tests {
    use super::Unit;

    #[test]
    fn every_unit_survives_its_catalog_code() {
        let units = [
            Unit::Watts,
            Unit::Percent,
            Unit::Megahertz,
            Unit::Celsius,
            Unit::Gibibytes,
            Unit::Milliseconds,
            Unit::Count,
            Unit::Flags,
            Unit::Rpm,
            Unit::Volts,
        ];
        for unit in units {
            assert_eq!(Unit::from_code(unit.code()), Some(unit), "{unit:?}");
        }
        assert_eq!(Unit::from_code(0), None, "0 is no unit");
        assert_eq!(Unit::from_code(200), None, "200 is no unit");
    }
}
