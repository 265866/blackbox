use std::fmt::{self, Display, Formatter};

/// Where a device sits on the PCI bus. It stays the same across boots while the card stays in
/// its slot, so GPUs numbered in this order keep their channel keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PciLocation {
    /// The bus number.
    pub bus: u32,
    /// The device number on the bus.
    pub device: u32,
    /// The function number of the device.
    pub function: u32,
}

impl Display for PciLocation {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:02x}:{:02x}.{:x}",
            self.bus, self.device, self.function
        )
    }
}

#[cfg(test)]
mod tests {
    use super::PciLocation;

    #[test]
    fn locations_print_and_sort_as_bus_device_function() {
        let first = PciLocation {
            bus: 0,
            device: 2,
            function: 0,
        };
        let second = PciLocation {
            bus: 3,
            device: 0,
            function: 1,
        };
        assert_eq!(
            first.to_string(),
            "00:02.0",
            "the integrated GPU's usual place"
        );
        assert_eq!(second.to_string(), "03:00.1", "a card's second function");
        assert!(first < second, "the bus number sorts first");
    }
}
