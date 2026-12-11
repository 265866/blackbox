/// One `ctl_oc_telemetry_item_t` from Intel's `igcl_api.h`: a value with its type and unit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IgclItem {
    /// `bSupported`: whether the adapter reports this item.
    pub supported: bool,
    /// `units`, a `ctl_units_t`.
    pub units: u32,
    /// `type`, a `ctl_data_type_t`.
    pub data_type: u32,
    /// The 8 bytes of the `ctl_data_value_t` union, read as a little-endian `u64`.
    pub value: u64,
}

/// What a channel needs an [`IgclItem`] to measure, and in which unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgclQuantity {
    /// Time in seconds, as the timestamp and the activity counters are.
    Seconds,
    /// Energy in joules, as the energy counters are.
    Joules,
    /// Temperature in degrees Celsius.
    Celsius,
    /// Frequency in megahertz.
    Megahertz,
    /// A percentage.
    Percent,
    /// Revolutions per minute.
    Rpm,
}

/// `ctl_units_t` values from `igcl_api.h`.
const UNITS_FREQUENCY_MHZ: u32 = 0;
const UNITS_TEMPERATURE_CELSIUS: u32 = 5;
const UNITS_ENERGY_JOULES: u32 = 6;
const UNITS_TIME_SECONDS: u32 = 7;
const UNITS_ANGULAR_SPEED_RPM: u32 = 9;
const UNITS_PERCENT: u32 = 11;

/// `ctl_data_type_t` values from `igcl_api.h`.
const TYPE_INT8: u32 = 0;
const TYPE_UINT8: u32 = 1;
const TYPE_INT16: u32 = 2;
const TYPE_UINT16: u32 = 3;
const TYPE_INT32: u32 = 4;
const TYPE_UINT32: u32 = 5;
const TYPE_INT64: u32 = 6;
const TYPE_UINT64: u32 = 7;
const TYPE_FLOAT: u32 = 8;
const TYPE_DOUBLE: u32 = 9;

impl IgclItem {
    /// The value as `quantity`, or `None` when the item isn't supported, is in another unit, or
    /// holds a type that isn't a number, such as a string. A unit or type this code doesn't
    /// know is never guessed at.
    #[must_use]
    pub fn value_in(&self, quantity: IgclQuantity) -> Option<f64> {
        if !self.supported {
            return None;
        }
        let unit = match quantity {
            IgclQuantity::Seconds => UNITS_TIME_SECONDS,
            IgclQuantity::Joules => UNITS_ENERGY_JOULES,
            IgclQuantity::Celsius => UNITS_TEMPERATURE_CELSIUS,
            IgclQuantity::Megahertz => UNITS_FREQUENCY_MHZ,
            IgclQuantity::Percent => UNITS_PERCENT,
            IgclQuantity::Rpm => UNITS_ANGULAR_SPEED_RPM,
        };
        if self.units != unit {
            return None;
        }
        self.number().filter(|number| number.is_finite())
    }

    /// The union's value as the type `data_type` names.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a 64-bit counter past 2^53 loses its last digits as a float, which a reading \
                  shown to a few digits doesn't notice"
    )]
    fn number(&self) -> Option<f64> {
        let bytes = self.value.to_le_bytes();
        let number = match self.data_type {
            TYPE_INT8 => f64::from(i8::from_le_bytes([bytes[0]])),
            TYPE_UINT8 => f64::from(bytes[0]),
            TYPE_INT16 => f64::from(i16::from_le_bytes([bytes[0], bytes[1]])),
            TYPE_UINT16 => f64::from(u16::from_le_bytes([bytes[0], bytes[1]])),
            TYPE_INT32 => f64::from(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            TYPE_UINT32 => f64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            TYPE_INT64 => i64::from_le_bytes(bytes) as f64,
            TYPE_UINT64 => self.value as f64,
            TYPE_FLOAT => f64::from(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            TYPE_DOUBLE => f64::from_le_bytes(bytes),
            _ => return None,
        };
        Some(number)
    }
}

#[cfg(test)]
mod tests {
    use super::{IgclItem, IgclQuantity};

    fn item(units: u32, data_type: u32, value: u64) -> IgclItem {
        IgclItem {
            supported: true,
            units,
            data_type,
            value,
        }
    }

    #[test]
    fn each_number_type_is_read_from_the_low_bytes() {
        let cases = [
            (0, u64::from(0xfb_u8), -5.0),
            (1, 0xff_ff_ff_00_u64 | 0xc8, 200.0),
            (2, u64::from(0xff_38_u16), -200.0),
            (3, 0xff_ff_00_00_u64 | 0xea_60, 60_000.0),
            (4, u64::from((-70_000_i32).cast_unsigned()), -70_000.0),
            (5, u64::from(4_000_000_000_u32), 4_000_000_000.0),
            (6, (-3_i64).cast_unsigned(), -3.0),
            (7, 1_u64 << 40, 1_099_511_627_776.0),
            (8, u64::from(1.5_f32.to_bits()), 1.5),
            (9, 72.25_f64.to_bits(), 72.25),
        ];
        for (data_type, value, expected) in cases {
            assert_eq!(
                item(5, data_type, value).value_in(IgclQuantity::Celsius),
                Some(expected),
                "type {data_type}"
            );
        }
    }

    #[test]
    fn each_quantity_needs_its_own_unit() {
        let cases = [
            (IgclQuantity::Megahertz, 0),
            (IgclQuantity::Celsius, 5),
            (IgclQuantity::Joules, 6),
            (IgclQuantity::Seconds, 7),
            (IgclQuantity::Rpm, 9),
            (IgclQuantity::Percent, 11),
        ];
        for (quantity, units) in cases {
            let reading = item(units, 9, 2.0_f64.to_bits());
            assert_eq!(reading.value_in(quantity), Some(2.0), "{quantity:?}");
            let other = item(units + 1, 9, 2.0_f64.to_bits());
            assert_eq!(
                other.value_in(quantity),
                None,
                "{quantity:?} in another unit"
            );
        }
    }

    #[test]
    fn unsupported_unknown_and_non_numbers_give_nothing() {
        let mut unsupported = item(5, 9, 50.0_f64.to_bits());
        unsupported.supported = false;
        assert_eq!(
            unsupported.value_in(IgclQuantity::Celsius),
            None,
            "not supported"
        );
        assert_eq!(
            item(5, 10, 0).value_in(IgclQuantity::Celsius),
            None,
            "an ASCII string"
        );
        assert_eq!(
            item(5, 0x48_00_ff_ff, 0).value_in(IgclQuantity::Celsius),
            None,
            "an unknown type"
        );
        assert_eq!(
            item(0x48_00_ff_ff, 9, 0).value_in(IgclQuantity::Celsius),
            None,
            "an unknown unit"
        );
        assert_eq!(
            item(5, 9, f64::NAN.to_bits()).value_in(IgclQuantity::Celsius),
            None,
            "not a number"
        );
    }
}
