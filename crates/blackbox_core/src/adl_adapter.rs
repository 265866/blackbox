use crate::pci_location::PciLocation;

/// One entry of ADL's `AdapterInfo` list: ADL lists a logical adapter per display output, so
/// one GPU usually appears several times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdlAdapter {
    /// `iAdapterIndex`, which every other ADL call takes.
    pub index: i32,
    /// `iBusNumber`, negative for an entry with no PCI device behind it.
    pub bus: i32,
    /// `iDeviceNumber`.
    pub device: i32,
    /// `iFunctionNumber`.
    pub function: i32,
    /// `iVendorID`.
    pub vendor_id: i32,
    /// `strAdapterName`, such as `AMD Radeon RX 7800 XT`.
    pub name: String,
}

/// An AMD GPU that ADL lists: the first of its entries, and where it sits on the bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdlGpu {
    /// The adapter index to read it through.
    pub index: i32,
    /// Where it sits on the PCI bus.
    pub location: PciLocation,
    /// Its product name.
    pub name: String,
}

/// AMD's PCI vendor ID.
const AMD_VENDOR_ID: i32 = 0x1002;

impl AdlAdapter {
    /// One [`AdlGpu`] per AMD GPU among `adapters`, in bus order, so the same GPU in the same
    /// slot gets the same number on every boot.
    ///
    /// An entry with a negative bus number, which isn't a PCI device, or with another vendor ID
    /// is left out. AMD's Overdrive sample compares `iVendorID` with the decimal number 1002,
    /// while the PCI vendor ID is `0x1002`; Libre Hardware Monitor notes that ADL writes it wrong
    /// on Windows. Either counts as AMD.
    #[must_use]
    pub fn distinct_gpus(adapters: &[Self]) -> Vec<AdlGpu> {
        let mut gpus: Vec<AdlGpu> = Vec::new();
        for adapter in adapters {
            if adapter.vendor_id != AMD_VENDOR_ID && adapter.vendor_id != 1002 {
                continue;
            }
            let Some(location) = adapter.location() else {
                continue;
            };
            if gpus.iter().any(|gpu| gpu.location == location) {
                continue;
            }
            gpus.push(AdlGpu {
                index: adapter.index,
                location,
                name: adapter.name.clone(),
            });
        }
        gpus.sort_by_key(|gpu| gpu.location);
        gpus
    }

    fn location(&self) -> Option<PciLocation> {
        Some(PciLocation {
            bus: u32::try_from(self.bus).ok()?,
            device: u32::try_from(self.device).ok()?,
            function: u32::try_from(self.function).ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::AdlAdapter;
    use crate::pci_location::PciLocation;

    fn adapter(index: i32, bus: i32, vendor_id: i32, name: &str) -> AdlAdapter {
        AdlAdapter {
            index,
            bus,
            device: 0,
            function: 0,
            vendor_id,
            name: name.to_owned(),
        }
    }

    #[test]
    fn entries_of_one_gpu_collapse_into_its_first() {
        let adapters = [
            adapter(0, 3, 0x1002, "Radeon A"),
            adapter(1, 3, 0x1002, "Radeon A"),
            adapter(2, 3, 0x1002, "Radeon A"),
        ];
        let gpus = AdlAdapter::distinct_gpus(&adapters);
        assert_eq!(gpus.len(), 1, "{gpus:?}");
        assert_eq!(gpus[0].index, 0, "the first entry's index");
        assert_eq!(
            gpus[0].location,
            PciLocation {
                bus: 3,
                device: 0,
                function: 0
            },
            "location"
        );
        assert_eq!(gpus[0].name, "Radeon A", "name");
    }

    #[test]
    fn gpus_are_numbered_in_bus_order() {
        let adapters = [
            adapter(0, 10, 0x1002, "Second"),
            adapter(1, 10, 0x1002, "Second"),
            adapter(2, 4, 0x1002, "First"),
        ];
        let names: Vec<String> = AdlAdapter::distinct_gpus(&adapters)
            .into_iter()
            .map(|gpu| gpu.name)
            .collect();
        assert_eq!(names, ["First", "Second"], "bus 4 before bus 10");
    }

    #[test]
    fn entries_without_a_bus_or_from_another_vendor_are_left_out() {
        let adapters = [
            adapter(0, -1, 0x1002, "No device"),
            adapter(1, 0, 0x10de, "NVIDIA"),
            adapter(2, 0, 0x8086, "Intel"),
            adapter(3, 7, 1002, "Decimal vendor"),
        ];
        let names: Vec<String> = AdlAdapter::distinct_gpus(&adapters)
            .into_iter()
            .map(|gpu| gpu.name)
            .collect();
        assert_eq!(names, ["Decimal vendor"], "only the AMD entry with a bus");
    }

    #[test]
    fn an_empty_list_has_no_gpus() {
        assert!(AdlAdapter::distinct_gpus(&[]).is_empty(), "nothing listed");
    }
}
