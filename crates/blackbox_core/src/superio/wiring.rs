use super::chip::Chip;

/// Only exact chip and baseboard matches carry board-specific names or dividers.
///
/// The wiring observations come from `LibreHardwareMonitor` at `3d331e33`,
/// `Motherboard/SuperIOHardware.cs` and `Motherboard/Identification.cs`. The Z390
/// group also follows Gigabyte SIV 4008090Bh in `frankcrawford/it87` at `894c4107`,
/// `Sensors configs/Gigabyte/configs/gigabyte-it87-intel.conf`. Those sources disagree
/// on the order of the secondary pump headers, so the IT8792E keeps numbered fans.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Wiring {
    rails: &'static [Rail],
    temperatures: &'static [Label],
    headers: &'static [Label],
}

#[derive(Debug, Clone, Copy)]
struct Label {
    number: u8,
    name: &'static str,
}

const fn label(number: u8, name: &'static str) -> Label {
    Label { number, name }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Rail {
    pin: u8,
    pub(super) key: &'static str,
    pub(super) multiplier: f64,
}

const fn rail(pin: u8, key: &'static str, multiplier: f64) -> Rail {
    Rail {
        pin,
        key,
        multiplier,
    }
}

const Z390: Wiring = Wiring {
    rails: &[
        rail(0, "vcore", 1.0),
        rail(1, "rail.3v3", 1.649),
        rail(2, "rail.12v", 6.0),
        rail(3, "rail.5v", 2.5),
        rail(4, "vccgt", 1.0),
        rail(5, "vccsa", 1.0),
        rail(6, "dram", 1.0),
    ],
    temperatures: &[
        label(1, "system.1"),
        label(2, "chipset"),
        label(3, "cpu"),
        label(4, "pcie.x16"),
        label(5, "vrm"),
        label(6, "external.1"),
    ],
    headers: &[
        label(1, "cpu"),
        label(2, "system.1"),
        label(3, "system.2"),
        label(4, "system.3"),
        label(5, "cpu.optional"),
    ],
};

const Z390_GAMING: Wiring = Wiring {
    rails: Z390.rails,
    temperatures: &[
        label(1, "system.1"),
        label(2, "chipset"),
        label(3, "cpu"),
        label(4, "pcie.x16"),
        label(5, "vrm"),
        label(6, "system.2"),
    ],
    headers: &[
        label(1, "cpu"),
        label(2, "system.1"),
        label(3, "system.2"),
        label(4, "system.3"),
    ],
};

const Z390_SECONDARY: Wiring = Wiring {
    rails: &[
        rail(1, "ddr.vtt", 1.0),
        rail(2, "pch", 1.0),
        rail(4, "vccio", 1.0),
    ],
    temperatures: &[
        label(1, "pcie.x8"),
        label(2, "external.2"),
        label(3, "system.2"),
    ],
    headers: &[],
};

const Z690_AORUS: Wiring = Wiring {
    rails: &[
        rail(0, "vcore", 1.0),
        rail(1, "rail.3v3", 1.649),
        rail(2, "rail.12v", 6.0),
        rail(3, "rail.5v", 2.5),
        rail(4, "vccgt", 1.0),
        rail(5, "cpu.aux", 1.0),
        rail(6, "ddr5.5v", 2.5),
    ],
    temperatures: Z390.temperatures,
    headers: Z390.headers,
};

const B650_GIGABYTE: Wiring = Wiring {
    rails: &[
        rail(0, "vcore", 1.0),
        rail(1, "rail.3v3", 1.0 + 29.4 / 45.3),
        rail(2, "rail.12v", 6.0),
        rail(3, "rail.5v", 2.5),
        rail(4, "soc", 1.0),
        rail(5, "cpu.misc", 1.0),
        rail(6, "ddr5.5v", 2.5),
    ],
    temperatures: &[
        label(1, "system"),
        label(2, "chipset"),
        label(3, "cpu"),
        label(4, "pcie.x16"),
        label(5, "vrm"),
        label(6, "soc"),
    ],
    headers: &[
        label(1, "cpu"),
        label(2, "system.1"),
        label(3, "system.2"),
        label(4, "system.3"),
        label(5, "system.4"),
        label(6, "cpu.optional"),
    ],
};

const X570_AORUS: Wiring = Wiring {
    rails: &[
        rail(0, "vcore", 1.0),
        rail(1, "rail.3v3", 1.0 + 29.4 / 45.3),
        rail(2, "rail.12v", 6.0),
        rail(3, "rail.5v", 2.5),
        rail(4, "soc", 1.0),
        rail(5, "vddp", 1.0),
        rail(6, "dram", 1.0),
    ],
    temperatures: &[
        label(1, "system.1"),
        label(2, "external.1"),
        label(3, "cpu"),
        label(4, "pcie.x16"),
        label(5, "vrm"),
        label(6, "chipset"),
    ],
    headers: &[
        label(1, "cpu"),
        label(2, "system.1"),
        label(3, "system.2"),
        label(4, "chipset"),
        label(5, "cpu.optional"),
    ],
};

const B450M_GIGABYTE: Wiring = Wiring {
    rails: &[
        rail(0, "vcore", 1.0),
        rail(1, "rail.3v3", 1.65),
        rail(2, "rail.12v", 6.0),
        rail(3, "rail.5v", 2.5),
        rail(4, "soc", 1.0),
        rail(5, "vddp", 1.0),
        rail(6, "dram", 1.0),
    ],
    temperatures: &[
        label(1, "system"),
        label(2, "chipset"),
        label(3, "cpu"),
        label(5, "vrm"),
        label(6, "soc"),
    ],
    headers: &[label(1, "cpu"), label(2, "system.1")],
};

const ASUS_MSI_RAILS: &[Rail] = &[
    rail(0, "vcore", 1.0),
    rail(1, "rail.5v", 5.0),
    rail(3, "rail.3v3", 2.0),
    rail(4, "rail.12v", 12.0),
];

const MSI: Wiring = Wiring {
    rails: ASUS_MSI_RAILS,
    temperatures: &[
        label(1, "system"),
        label(2, "cpu"),
        label(3, "vrm"),
        label(5, "chipset"),
    ],
    headers: &[
        label(1, "pump"),
        label(2, "cpu"),
        label(3, "system.1"),
        label(4, "system.2"),
        label(5, "system.3"),
        label(6, "system.4"),
    ],
};

const STRIX_B760: Wiring = Wiring {
    rails: ASUS_MSI_RAILS,
    temperatures: &[label(1, "system"), label(2, "cpu"), label(3, "vrm")],
    headers: &[label(1, "chassis.1"), label(2, "cpu"), label(6, "pump")],
};

/// The reference marks Vcore scaling on these boards as incorrect.
const STRIX_X670E: Wiring = Wiring {
    rails: &[
        rail(1, "rail.5v", 5.0),
        rail(3, "rail.3v3", 2.0),
        rail(4, "rail.12v", 12.0),
    ],
    temperatures: &[label(1, "system"), label(2, "vrm")],
    headers: &[],
};

const TUF_X570: Wiring = Wiring {
    rails: ASUS_MSI_RAILS,
    temperatures: &[label(1, "system")],
    headers: &[
        label(1, "chassis.1"),
        label(2, "cpu"),
        label(3, "chassis.2"),
        label(4, "chassis.3"),
        label(5, "chipset"),
        label(6, "pump"),
        label(7, "cpu.optional"),
    ],
};

const ASROCK_AM4: Wiring = Wiring {
    rails: &[
        rail(0, "vcore", 2.0),
        rail(3, "rail.3v3", 2.0),
        rail(4, "rail.12v", 6.6),
        rail(12, "rail.5v", 3.0),
    ],
    temperatures: &[label(1, "system"), label(2, "cpu"), label(4, "vrm")],
    headers: &[],
};

const ASROCK_B650: Wiring = Wiring {
    rails: &[
        rail(0, "vcore", 1.0),
        rail(1, "rail.12v", 6.6),
        rail(3, "rail.3v3", 2.0),
        rail(4, "rail.5v", 3.0),
        rail(14, "dram", 1.0),
    ],
    temperatures: &[label(1, "system")],
    headers: &[
        label(1, "cpu.optional"),
        label(2, "cpu"),
        label(4, "chassis.1"),
        label(5, "chassis.2"),
        label(7, "chassis.3"),
    ],
};

impl Wiring {
    pub(super) fn identify(chip: Chip, manufacturer: &str, product: &str) -> Self {
        let vendor = manufacturer.trim().to_ascii_uppercase();
        let product = product.trim().to_ascii_uppercase();
        match vendor.as_str() {
            "GIGABYTE" | "GIGABYTE TECHNOLOGY CO., LTD." => {
                let model = product.strip_suffix("-CF").unwrap_or(&product);
                match (chip.id, model) {
                    (
                        0x8688,
                        "Z390 AORUS PRO"
                        | "Z390 AORUS PRO WIFI"
                        | "Z390 AORUS MASTER"
                        | "Z390 AORUS MASTER G2 EDITION"
                        | "Z390 AORUS ULTRA"
                        | "Z390 AORUS XTREME",
                    ) => Z390,
                    (0x8688, "Z390 M GAMING" | "Z390 UD") => Z390_GAMING,
                    (0x8733, "Z390 AORUS PRO" | "Z390 AORUS PRO WIFI") => Z390_SECONDARY,
                    (0x8688, "X570 AORUS MASTER" | "X570 AORUS PRO" | "X570 AORUS ULTRA") => {
                        X570_AORUS
                    }
                    (
                        0x8686,
                        "B450M DS3H" | "B450M DS3H WIFI" | "B450M DS3H V2" | "B450M S2H"
                        | "B450M S2H V2" | "B450M H" | "B450M K",
                    ) => B450M_GIGABYTE,
                    (
                        0x8689,
                        "Z690 AORUS MASTER"
                        | "Z690 AORUS PRO"
                        | "Z690 AORUS ULTRA"
                        | "Z790 AORUS PRO X"
                        | "Z790 AORUS PRO X WIFI7",
                    ) => Z690_AORUS,
                    (
                        0x8689,
                        "B650 AORUS ELITE"
                        | "B650 AORUS ELITE AX"
                        | "B650 AORUS ELITE V2"
                        | "B650 AORUS ELITE AX V2"
                        | "B650 AORUS ELITE AX ICE"
                        | "B650 GAMING X AX"
                        | "B650E AORUS ELITE AX ICE"
                        | "B650M AORUS PRO"
                        | "B650M AORUS PRO AX"
                        | "B650M AORUS ELITE"
                        | "B650M AORUS ELITE AX",
                    ) => B650_GIGABYTE,
                    (0x8689, "B650 EAGLE AX") => Self {
                        headers: Z390.headers,
                        ..B650_GIGABYTE
                    },
                    _ => Self::default(),
                }
            }
            "ASUS" | "ASUSTEK COMPUTER INC." => match (chip.id & 0xfff8, product.as_str()) {
                (0xd428, "ROG STRIX B760-I GAMING WIFI") => STRIX_B760,
                (
                    0xd800,
                    "ROG STRIX X670E-A GAMING WIFI"
                    | "ROG STRIX X670E-E GAMING WIFI"
                    | "ROG STRIX X670E-F GAMING WIFI",
                ) => STRIX_X670E,
                (0xd428, "TUF GAMING X570-PLUS (WI-FI)") => TUF_X570,
                _ => Self::default(),
            },
            "MSI" | "MICRO-STAR INTERNATIONAL CO., LTD." if chip.id & 0xfff8 == 0xd450 => {
                match product.as_str() {
                    "B450-A PRO (MS-7B86)"
                    | "B450-A PRO"
                    | "MEG X570 ACE"
                    | "MEG X570 ACE (MS-7C35)"
                    | "MEG X570 UNIFY"
                    | "MEG X570 UNIFY (MS-7C35)" => MSI,
                    _ => Self::default(),
                }
            }
            "ASROCK" => match (chip.id & 0xfff8, product.as_str()) {
                (
                    0xc560,
                    "AB350 PRO4"
                    | "AB350M PRO4"
                    | "AB350M"
                    | "AB350M-HDV"
                    | "FATAL1TY AB350 GAMING K4"
                    | "B450 STEEL LEGEND"
                    | "B450M STEEL LEGEND"
                    | "B450 PRO4"
                    | "B450M PRO4",
                ) => ASROCK_AM4,
                (0xd800, "B650M-C" | "B650M-CW" | "B650M-CX" | "B650M-CWX") => ASROCK_B650,
                _ => Self::default(),
            },
            _ => Self::default(),
        }
    }

    pub(super) fn rail(self, pin: u8) -> Option<Rail> {
        self.rails.iter().find(|rail| rail.pin == pin).copied()
    }

    pub(super) fn temperature(self, number: u8) -> Option<&'static str> {
        self.temperatures
            .iter()
            .find(|pin| pin.number == number)
            .map(|pin| pin.name)
    }

    pub(super) fn header(self, number: u8) -> Option<&'static str> {
        self.headers
            .iter()
            .find(|pin| pin.number == number)
            .map(|pin| pin.name)
    }
}
